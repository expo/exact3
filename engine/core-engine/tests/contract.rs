use exact_engine_api::{Acknowledgement, Engine, Verdict, Viewport};
use exact_plan::Plan;
use exact_scene::{Snapshot, Text};

const VIEWPORT: Viewport = Viewport {
    width: 320.,
    height: 640.,
    font: 16.,
};

/// A grid measurer: half the size per character, one size a line.
fn host(viewport: Viewport) -> exact_core_engine::HostInputs {
    struct Grid;
    impl exact_engine_api::StyledPlatform for Grid {
        fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> exact_engine_api::Metrics {
            let width = match r.width {
                exact_scene::text::AxisOffer::Definite(w) => w,
                exact_scene::text::AxisOffer::MinContent => 0.,
                exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
            };
            let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
            let size = r.runs[0].style.font_size;
            let advance = size / 2.;
            let wrap = ((width / advance).floor() as usize).max(1);
            let (mut widest, mut lines) = (0, 0);
            for line in text.split('\n') {
                let n = line.chars().count();
                widest = widest.max(n.min(wrap));
                lines += n.max(1).div_ceil(wrap);
            }
            exact_engine_api::Metrics::new(
                (advance * widest as f32).min(width),
                size * lines as f32,
                size - size / 4.,
            )
        }
    }
    exact_core_engine::HostInputs {
        viewport,
        platform: Box::new(Grid),
        column: exact_kernel::style::metrics::Column::Web,
    }
}

#[test]
fn a_host_presents_hello_and_can_refuse_its_frozen_revision() {
    let hello = include_str!("../../../apps/hello/app.contract");
    let plan = Plan::decode(&contract::compile(hello).unwrap().encode()).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    assert_eq!(engine.open("/").unwrap(), "/");
    let revision = engine.take_revision().unwrap().unwrap();
    let header = revision.header;
    let receipt = Acknowledgement::new(header.session, header.revision, header.generation);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.refuse(receipt), Verdict::Accepted);
    let whole = engine.take_revision().unwrap().unwrap();
    assert!(whole.header.revision > header.revision);
    assert_eq!(whole.header.whole, 1);
    assert_eq!(engine.acknowledge(receipt), Verdict::OutOfOrder);
    let mut scene = Snapshot::default();
    scene.apply(&whole).unwrap();
    let node = scene.tables().roots[0];
    assert_eq!(scene.row::<Text>(node).unwrap().1, "Hello world");
}

fn sample(width: f32) -> Viewport {
    Viewport { width, ..VIEWPORT }
}

fn hello() -> Plan {
    Plan::decode(include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"))).unwrap()
}

fn received(engine: &mut impl Engine, scene: &mut Snapshot) -> Acknowledgement {
    let revision = engine.take_revision().unwrap().unwrap();
    scene.apply(&revision).unwrap();
    receipt(revision.header)
}

fn receipt(h: exact_scene::Header) -> Acknowledgement {
    Acknowledgement::new(h.session, h.revision, h.generation)
}

#[test]
fn host_acknowledges_the_taken_image_and_gets_the_suffix_afterward() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    let mut scene = Snapshot::default();
    engine.open("/").unwrap();
    let first = received(&mut engine, &mut scene);
    assert_eq!(engine.resize(sample(20.)), Verdict::Accepted);
    assert_eq!(engine.resize(sample(40.)), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(2, first.revision, 1)),
        Verdict::WrongSession
    );
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            1,
            first.revision,
            first.generation + 1
        )),
        Verdict::StaleGeneration
    );
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    let next = engine.take_revision().unwrap().unwrap();
    assert_eq!(next.header.base, first.revision);
    assert_eq!(next.header.whole, 0);
    scene.apply(&next).unwrap();
    assert_eq!(engine.acknowledge(receipt(next.header)), Verdict::Accepted);
    assert_eq!(engine.acknowledge(first), Verdict::OutOfOrder);
    assert_eq!(engine.refuse(first), Verdict::OutOfOrder);
    assert!(engine.take_revision().unwrap().is_none());

    let mut cold = exact_core_engine::CoreEngine::new(&plan, 1, host(sample(40.))).unwrap();
    cold.open("/").unwrap();
    let mut fresh = Snapshot::default();
    received(&mut cold, &mut fresh);
    assert_eq!(scene.tables(), fresh.tables());
}

#[test]
fn host_refusal_after_a_later_turn_keeps_the_latest_committed_reader() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let first = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(sample(20.)), Verdict::Accepted);
    let refused = receipt(engine.take_revision().unwrap().unwrap().header);
    assert_eq!(engine.resize(sample(32.)), Verdict::Accepted);
    assert_eq!(engine.resize(sample(f32::NAN)), Verdict::AppRefused);
    assert_eq!(engine.refuse(refused), Verdict::Accepted);
    assert_eq!(engine.acknowledge(first), Verdict::OutOfOrder);
    assert_eq!(engine.refuse(refused), Verdict::OutOfOrder);
    assert_eq!(engine.resize(sample(40.)), Verdict::Accepted);
    let whole = engine.take_revision().unwrap().unwrap();
    assert_eq!(whole.header.whole, 1);
    assert!(whole.header.revision > refused.revision);
    assert_eq!(engine.acknowledge(refused), Verdict::OutOfOrder);
    scene.apply(&whole).unwrap();
    assert_eq!(engine.acknowledge(receipt(whole.header)), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_none());

    let mut cold = exact_core_engine::CoreEngine::new(&plan, 1, host(sample(40.))).unwrap();
    cold.open("/").unwrap();
    let mut fresh = Snapshot::default();
    received(&mut cold, &mut fresh);
    assert_eq!(scene.tables(), fresh.tables());
}

#[test]
fn host_cold_route_refusal_keeps_the_session_unopened() {
    let source = "routes nav\n  tab home \"/\"\n    post \"/p/:id\"\n\ncomponent App\n  view\n    text \"home\"\n";
    let plan = contract::compile(source).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    assert_eq!(
        engine.open("/missing").unwrap_err().reason,
        exact_location::Reason::UnknownRoute
    );
    assert_eq!(engine.url(), "");
    assert!(engine.take_revision().unwrap().is_none());
    assert!(engine.turns(0).is_empty());

    assert_eq!(engine.open("/p/7").unwrap(), "/p/7");
    let mut scene = Snapshot::default();
    let shown = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    assert_eq!(
        scene
            .entries()
            .iter()
            .map(|(_, url)| url.as_str())
            .collect::<Vec<_>>(),
        ["/", "/p/7"]
    );
    assert!(engine.open("/missing").is_err());
    assert_eq!(engine.url(), "/p/7");
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.open("/").unwrap(), "/");
    let update = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(update), Verdict::Accepted);
    assert_eq!(scene.entries().last().unwrap().1, "/");
    assert!(engine.take_revision().unwrap().is_none());
}

#[test]
fn host_bounded_input_drains_in_order_without_effects() {
    use exact_engine_api::{Answered, Deadlines, Event, Question};
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    for step in 0..16 {
        assert_eq!(
            engine.post(Event::Clock {
                by_ms: Some(f64::from(step))
            }),
            Verdict::Queued
        );
    }
    assert_eq!(engine.post(Event::Back), Verdict::QueueFull);
    assert_eq!(
        engine.sync(Question::Find {
            test_id: "missing".into()
        }),
        Ok(Answered::Node(None))
    );
    let turns = engine.turns(1);
    assert_eq!(turns.len(), 16);
    for (step, turn) in turns.into_iter().enumerate() {
        assert_eq!(turn.index, step as u64 + 1);
        assert_eq!(
            turn.cause,
            exact_engine_api::Cause::Event(Event::Clock {
                by_ms: Some(step as f64)
            })
        );
        assert_eq!(turn.verdict, Verdict::Accepted);
    }
    assert_eq!(engine.run(), Verdict::Idle);
    assert_eq!(engine.deadline(), None);
    assert_eq!(engine.armed_deadline(), None);
    assert!(engine.take_work().is_empty());
    assert!(engine.take_cancelled().is_empty());
}

#[test]
fn host_resize_aborts_layout_overflow_and_retries_from_the_committed_viewport() {
    let plan =
        contract::compile("component App\n  view\n    text \"ab\" font-size=20000000\n").unwrap();
    let wide = sample(25_000_000.);
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(wide)).unwrap();
    engine.open("/").unwrap();

    let mut held = Snapshot::default();
    let first = received(&mut engine, &mut held);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(sample(1.)), Verdict::CommitRefused);
    assert!(engine.take_revision().unwrap().is_none());
    assert_eq!(engine.resize(wide), Verdict::Accepted);
    assert!(engine.take_revision().unwrap().is_none());

    let next = sample(21_000_000.);
    assert_eq!(engine.resize(next), Verdict::Accepted);
    let shown = received(&mut engine, &mut held);
    assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    assert_eq!(engine.url(), "/");

    let mut cold = exact_core_engine::CoreEngine::new(&plan, 1, host(next)).unwrap();
    cold.open("/").unwrap();
    let mut expected = Snapshot::default();
    received(&mut cold, &mut expected);
    assert_eq!(held.tables(), expected.tables());
}

#[test]
fn host_selected_session_uses_its_generated_bodies_and_rejects_a_foreign_plan() {
    let plan = contract::compile(include_str!(
        "../../core-link/tests/fixtures/state.contract"
    ))
    .unwrap();
    let mut selected = exact_core_engine::CoreEngine::selected(
        &plan,
        1,
        host(VIEWPORT),
        include!("../../core-link/tests/fixtures/body.expr"),
    )
    .unwrap();
    let mut dynamic = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    selected.open("/").unwrap();
    dynamic.open("/").unwrap();
    let mut a = Snapshot::default();
    let mut b = Snapshot::default();
    received(&mut selected, &mut a);
    received(&mut dynamic, &mut b);
    assert_eq!(a.tables(), b.tables());
    assert_eq!(selected.turns(0), dynamic.turns(0));

    let plan =
        contract::compile("component App\n  state n = 7\n  view\n    text n.toString()\n").unwrap();
    let mut foreign = exact_core_engine::CoreEngine::selected(
        &plan,
        1,
        host(VIEWPORT),
        include!("../../core-link/tests/fixtures/body.expr"),
    )
    .unwrap();
    assert!(foreign
        .open("/")
        .unwrap_err()
        .detail
        .contains("unlinked Contract body"));
    assert_eq!(foreign.url(), "");
    assert!(foreign.take_revision().unwrap().is_none());
}

#[test]
fn a_receipt_another_construction_issued_is_refused() {
    let plan = hello();
    let mut first = exact_core_engine::CoreEngine::new(&plan, 7, host(VIEWPORT)).unwrap();
    let mut second = exact_core_engine::CoreEngine::new(&plan, 7, host(VIEWPORT)).unwrap();
    let (mut a, mut b) = (Snapshot::default(), Snapshot::default());
    first.open("/").unwrap();
    second.open("/").unwrap();
    let from_first = received(&mut first, &mut a);
    let from_second = received(&mut second, &mut b);
    assert_eq!(from_first.session, from_second.session);
    assert_eq!(from_first.revision, from_second.revision);
    assert_ne!(from_first.generation, from_second.generation);
    assert_eq!(second.acknowledge(from_first), Verdict::StaleGeneration);
    assert_eq!(second.refuse(from_first), Verdict::StaleGeneration);
    assert_eq!(second.acknowledge(from_second), Verdict::Accepted);
    assert_eq!(first.acknowledge(from_first), Verdict::Accepted);
}

#[test]
fn a_refused_resize_runs_the_input_queued_before_it() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let before = engine.turns(0).len();
    assert_eq!(
        engine.post(exact_engine_api::Event::Clock { by_ms: Some(5.) }),
        Verdict::Queued
    );
    assert_eq!(engine.resize(sample(f32::NAN)), Verdict::AppRefused);
    assert_eq!(engine.turns(0).len(), before + 1, "the queued clock ran");
    assert_eq!(engine.run(), Verdict::Idle);
}

#[test]
fn recovery_right_after_a_refusal_presents_the_turn_committed_during_the_flight() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let first = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(sample(20.)), Verdict::Accepted);
    let refused = receipt(engine.take_revision().unwrap().unwrap().header);
    assert_eq!(engine.resize(sample(32.)), Verdict::Accepted);
    assert_eq!(engine.refuse(refused), Verdict::Accepted);
    let whole = engine.take_revision().unwrap().unwrap();
    assert_eq!(whole.header.whole, 1);
    let mut recovered = Snapshot::default();
    recovered.apply(&whole).unwrap();
    let root = recovered.tables().roots[0];
    assert_eq!(recovered.item(root).unwrap().node.width, 32.);
}

/// The host's body font is the root's size; a change restyles what inherits it. A named
/// text style, whose ramp is generated at 16 points alone, is refused at any other body.
#[test]
fn the_hosts_body_font_sizes_hello_and_a_change_restyles_it() {
    let at = |font| Viewport { font, ..VIEWPORT };
    let height = |scene: &Snapshot| scene.item(scene.tables().roots[0]).unwrap().node.height;
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(at(17.))).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let first = received(&mut engine, &mut scene);
    assert_eq!(height(&scene), 17.);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(at(20.)), Verdict::Accepted);
    let second = received(&mut engine, &mut scene);
    assert_eq!(height(&scene), 20.);
    assert_eq!(engine.acknowledge(second), Verdict::Accepted);
    assert_eq!(engine.resize(at(f32::NAN)), Verdict::AppRefused);
    let source = "component App\n  view\n    text \"x\" font-size=\"-exact-headline\"\n";
    let named = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let mut refused = exact_core_engine::CoreEngine::new(&named, 1, host(at(17.))).unwrap();
    let refusal = refused.open("/").unwrap_err();
    assert_eq!(
        (refusal.detail.as_str(), refusal.fix),
        (NAMED_FONT_BODY, NAMED_FONT_FIX)
    );
    assert_eq!(refused.url(), "");
}

/// The refusal of a named style off its body, as a host reads it at open and at resize.
const NAMED_FONT_BODY: &str = "layout.named-font-body";
const NAMED_FONT_FIX: &str =
    "give the text an explicit font size, or lay it out at the supported 16-point body";

/// A named style is a dependent of the session's body wherever it is mounted: a resize that
/// would leave it on the 16-point ramp at another body is refused as a turn, under the
/// style's name and with its fix, and the revision in flight is kept and acknowledged as
/// it was, at the root and below a container that inherits nothing from it alike.
#[test]
fn a_named_style_refuses_a_resize_off_its_body_and_keeps_the_revision_in_flight() {
    let at = |font| Viewport { font, ..VIEWPORT };
    for source in [
        "component App\n  view\n    text \"x\" font-size=\"-exact-headline\"\n",
        "component App\n  view\n    column\n      text \"x\" font-size=\"-exact-headline\"\n",
        "component App\n  state n = 1\n  view\n    column\n      text n.toString() font-size=\"-exact-headline\"\n",
    ] {
        let named = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
        let mut engine = exact_core_engine::CoreEngine::new(&named, 1, host(at(16.))).unwrap();
        engine.open("/").unwrap();
        let mut scene = Snapshot::default();
        let in_flight = received(&mut engine, &mut scene);
        let shown = scene.tables();
        assert_eq!(engine.resize(at(17.)), Verdict::CommitRefused, "{source}");
        let refusal = engine.resize_refusal().expect("the resize's refusal");
        assert_eq!((refusal.detail.as_str(), refusal.fix), (NAMED_FONT_BODY, NAMED_FONT_FIX));
        assert_eq!(engine.acknowledge(in_flight), Verdict::Accepted, "{source}");
        assert!(engine.take_revision().unwrap().is_none(), "{source}");
        assert_eq!(scene.tables(), shown, "{source}");
        assert_eq!(engine.resize(sample(300.)), Verdict::Accepted, "{source}");
        assert_eq!(engine.resize_refusal(), None);
        let narrower = received(&mut engine, &mut scene);
        assert_eq!(engine.acknowledge(narrower), Verdict::Accepted, "{source}");
    }
}

/// A host that forgets the turns it read keeps the newest, the count unchanged, and later
/// turns numbered on from it.
#[test]
fn forgotten_turns_are_dropped_and_the_newest_is_kept() {
    let plan = hello();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(VIEWPORT)).unwrap();
    engine.open("/").unwrap();
    let clock = |e: &mut exact_core_engine::CoreEngine<'_>| {
        let tick = exact_engine_api::Event::Clock { by_ms: Some(5.) };
        assert_eq!(e.post(tick), Verdict::Queued);
        e.run();
    };
    clock(&mut engine);
    clock(&mut engine);
    let next = engine.next_turn_index();
    let indexes = |turns: Vec<exact_engine_api::Turn>| -> Vec<u64> {
        turns.iter().map(|t| t.index).collect()
    };
    assert!(next >= 2);
    engine.forget_turns(next);
    assert_eq!(engine.next_turn_index(), next);
    assert_eq!(indexes(engine.turns(0)), [next - 1]);
    clock(&mut engine);
    assert_eq!(indexes(engine.turns(next)), [next]);
    assert_eq!(engine.next_turn_index(), next + 1);
}

/// A named style that leaves the tree is no longer the body's dependent: once its region
/// hides it, the body changes.
#[test]
fn a_named_style_that_unmounts_no_longer_holds_the_body() {
    use exact_engine_api::Event;
    let at = |font| Viewport { font, ..VIEWPORT };
    let source = "component App\n  state shown = true\n  action hide\n    shown = false\n  view\n    column\n      button press=hide testId=\"hide\"\n        text \"Hide\"\n      if shown\n        text \"x\" font-size=\"-exact-headline\"\n";
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let mut engine = exact_core_engine::CoreEngine::new(&plan, 1, host(at(16.))).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    let first = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(first), Verdict::Accepted);
    assert_eq!(engine.resize(at(17.)), Verdict::CommitRefused);
    let root = scene.tables().roots[0];
    let button = scene.item(root).unwrap().children[0];
    let generation = scene.item(button).unwrap().node.generation;
    let press = Event::Shown {
        revision: first.revision,
        generation,
        input: Box::new(Event::Press { node: button }),
    };
    assert_eq!(engine.post(press), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let hidden = received(&mut engine, &mut scene);
    assert_eq!(engine.acknowledge(hidden), Verdict::Accepted);
    assert_eq!(engine.resize(at(17.)), Verdict::Accepted);
    assert_eq!(engine.resize_refusal(), None);
}
