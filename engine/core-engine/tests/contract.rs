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
