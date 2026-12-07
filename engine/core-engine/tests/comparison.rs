use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use exact_engine_interim::{Interim, Links};
use exact_plan::Plan;
use exact_scene::{Observed, Phase, Snapshot};
use std::{
    collections::BTreeMap,
    fmt::{Debug, Write},
    path::Path,
};

#[path = "comparison/classify.rs"]
mod classify;
#[path = "comparison/coordinate.rs"]
mod coordinate;
#[path = "../../core-difftest/tests/subject.rs"]
mod oracle;
#[path = "comparison/scene.rs"]
mod scene;

/// Every side table of the selected scene catalogue, as the build script lists them.
fn sides(scene: &mut scene::Scene, identities: &mut scene::Identities, sides: exact_scene::Sides) {
    use scene::add;
    include!(concat!(env!("OUT_DIR"), "/sides_visit.rs"));
}

#[path = "comparison/scrolled.rs"]
mod scrolled;
#[path = "comparison/timers.rs"]
mod timers;
#[path = "comparison/wave2a.rs"]
mod wave2a;
#[path = "comparison/wave2b.rs"]
mod wave2b;
#[path = "comparison/wave3a.rs"]
mod wave3a;
#[path = "comparison/wave3b.rs"]
mod wave3b;
#[path = "comparison/wave4a.rs"]
mod wave4a;
#[path = "comparison/wave4a2.rs"]
mod wave4a2;
#[path = "comparison/wave4b.rs"]
mod wave4b;
include!("comparison/host.rs");

fn hosts(plan: &Plan, selected: bool) -> Result<(Host<CoreEngine>, Host<Interim>), String> {
    let core = if selected {
        CoreEngine::selected(
            plan,
            7,
            measured(),
            include!(concat!(env!("OUT_DIR"), "/hello.links.rs")),
        )
    } else {
        CoreEngine::new(plan, 7, measured())
    }
    .map_err(|e| format!("core constructor: {e}"))?;
    Ok((Host::new(core, plan), reference_host(plan)?))
}

/// Each published node by its path of child indices: its frame's bits.
fn frames_by_path(scene: &Snapshot) -> BTreeMap<Vec<usize>, [u32; 4]> {
    let mut out = BTreeMap::new();
    let mut pending: Vec<_> = scene
        .tables()
        .roots
        .iter()
        .enumerate()
        .map(|(i, &r)| (vec![i], r))
        .collect();
    while let Some((path, id)) = pending.pop() {
        let item = scene.item(id).expect("applied live node");
        let n = &item.node;
        out.insert(
            path.clone(),
            [n.x, n.y, n.width, n.height].map(f32::to_bits),
        );
        for (i, &c) in item.children.iter().enumerate() {
            let mut p = path.clone();
            p.push(i);
            pending.push((p, c));
        }
    }
    out
}

/// The core after edits setting `v` to "0" through `state`, against a cold core booted
/// with `v` at `state`; `None` where they publish the same frames or the plan is refused.
fn live_against_cold(source: &str, state: &str) -> Option<String> {
    let flips = state.parse::<usize>().unwrap() + 1;
    let cold_source = source
        .replacen("state v = \"0\"", &format!("state v = \"{state}\""), 1)
        .replacen(
            "state f = false",
            &format!("state f = {}", flips % 2 == 1),
            1,
        );
    let (plan, cold_plan) = (
        contract::compile(source).ok()?,
        contract::compile(&cold_source).ok()?,
    );
    if !exact_core_link::admit(&plan).is_ok_and(|a| a.missing.is_empty()) {
        return None;
    }
    let (mut live, _) = hosts(&plan, false).ok()?;
    let (mut cold, _) = hosts(&cold_plan, false).ok()?;
    for host in [&mut live, &mut cold] {
        host.engine.open("/").ok()?;
        host.receive().ok()?;
    }
    for i in 0..=state.parse::<usize>().unwrap() {
        let Ok(Answered::Node(Some(node))) = live.engine.sync(Question::Find {
            test_id: "label".into(),
        }) else {
            return Some("no edit target".into());
        };
        live.send(Event::Text {
            node,
            text: i.to_string(),
        });
        live.receive().ok()?;
    }
    let (a, b) = (frames_by_path(&live.scene), frames_by_path(&cold.scene));
    (a != b).then(|| {
        let first = a
            .iter()
            .find(|(k, v)| b.get(*k) != Some(*v))
            .map(|(k, v)| {
                format!(
                    "{k:?}: live {:?}, cold {:?}",
                    v.map(f32::from_bits),
                    b.get(k).map(|v| v.map(f32::from_bits))
                )
            })
            .unwrap_or_else(|| "node sets differ".into());
        first
    })
}

fn hello_input(
    i: usize,
    target: exact_scene::Target,
    document: u32,
) -> Option<(&'static str, Event)> {
    let exact_scene::Target {
        revision,
        node,
        generation,
    } = target;
    let press = || Event::Press { node };
    let text = || Event::Text {
        node,
        text: "edit".into(),
    };
    let scroll = |motion| Event::Scroll {
        node,
        motion,
        position: None,
    };
    let observe = |kind, phase| Event::Observed {
        record: Observation::new(
            7,
            revision,
            document,
            node,
            generation,
            0,
            kind as u32,
            phase as u32,
        ),
        value: Vec::new(),
    };
    Some(match i {
        0 => ("press", press()),
        1 => ("text", text()),
        2 => ("back", Event::Back),
        3 => ("scroll-by", scroll(ScrollMotion::By(20.))),
        4 => ("scroll-start", scroll(ScrollMotion::Start)),
        5 => ("scroll-end", scroll(ScrollMotion::End)),
        6 => ("scroll-offset", scroll(ScrollMotion::Offset(10.))),
        7 => ("clock-next", Event::Clock { by_ms: None }),
        8 => ("clock-by", Event::Clock { by_ms: Some(100.) }),
        9 => ("clock-negative", Event::Clock { by_ms: Some(-1.) }),
        10 => (
            "shown-press",
            Event::Shown {
                revision,
                generation,
                input: Box::new(press()),
            },
        ),
        11 => (
            "shown-text",
            Event::Shown {
                revision,
                generation,
                input: Box::new(text()),
            },
        ),
        12 => ("observed-focus", observe(Observed::Focus, Phase::Completed)),
        13 => (
            "observed-navigation",
            observe(Observed::Navigation, Phase::Completed),
        ),
        14 => ("observed-scroll", observe(Observed::Scroll, Phase::Changed)),
        15 => ("observed-value", observe(Observed::Value, Phase::Changed)),
        16 => (
            "observed-composition",
            observe(Observed::Composition, Phase::Began),
        ),
        #[cfg(exact_native)]
        17 => (
            "native-key",
            Event::Native {
                target,
                kind: exact_scene::NativeEvent::Key,
                request: 0,
                value: "Enter".into(),
            },
        ),
        #[cfg(exact_native)]
        18 => ("submit", Event::Submit { target }),
        _ => return None,
    })
}

fn hello() -> Run {
    let plan = Plan::decode(include_bytes!(concat!(env!("OUT_DIR"), "/hello.plan"))).unwrap();
    let (mut a, mut b) = pair(&plan, true).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut a, &mut b);
    for viewport in [
        Viewport {
            width: 60.,
            ..VIEWPORT
        },
        Viewport {
            width: 280.,
            height: 400.,
            ..VIEWPORT
        },
    ] {
        run.compare(
            "resize",
            "verdict",
            a.engine.resize(viewport),
            b.engine.resize(viewport),
        );
        run.checkpoint("resize", &mut a, &mut b);
    }
    run.compare("idle", "verdict", a.engine.run(), b.engine.run());
    run.checkpoint("idle", &mut a, &mut b);
    for i in 0.. {
        let (Some((step, first)), Some((_, second))) = (
            hello_input(i, a.target(), a.scene.header.generation),
            hello_input(i, b.target(), b.scene.header.generation),
        ) else {
            break;
        };
        run.compare(step, "post and run verdicts", a.send(first), b.send(second));
        run.checkpoint(step, &mut a, &mut b);
    }
    for question in [
        Question::Find {
            test_id: "absent".into(),
        },
        Question::Sources,
        Question::SetToken {
            name: "ink".into(),
            value: "red".into(),
        },
    ] {
        run.compare(
            "sync",
            &format!("{question:?}"),
            a.engine.sync(question.clone()),
            b.engine.sync(question),
        );
    }
    run.compare(
        "text query",
        "answer",
        a.engine.sync(Question::Text {
            node: a.target().node,
        }),
        b.engine.sync(Question::Text {
            node: b.target().node,
        }),
    );
    run.compare(
        "site query",
        "answer",
        a.engine.sync(Question::Site {
            node: a.target().node,
        }),
        b.engine.sync(Question::Site {
            node: b.target().node,
        }),
    );
    run.compare(
        "bad URL",
        "typed refusal",
        a.engine.open("/missing").map_err(|e| e.reason),
        b.engine.open("/missing").map_err(|e| e.reason),
    );
    let posted = Event::Back;
    let arrival = Some(Arrival::try_from(1.).unwrap());
    run.compare(
        "worker input",
        "return event",
        a.engine.post_worker(posted.clone(), arrival),
        b.engine.post_worker(posted, arrival),
    );
    run.compare(
        "recorded resize",
        "timed input verdict",
        a.engine.resize_recorded(VIEWPORT, arrival),
        b.engine.resize_recorded(VIEWPORT, arrival),
    );
    run.compare(
        "live clock",
        "verdict",
        a.engine.live_clock(Box::new(|| 1.)),
        b.engine.live_clock(Box::new(|| 1.)),
    );
    // An arm another construction issued.
    let foreign = ArmedDeadline {
        time: Deadline {
            at_ms: 1.,
            now_ms: 0.,
            tolerance_ms: 0.,
        },
        construction: exact_engine_api::reply_authority::ReplyEpoch::default().construction(7),
        owner: 1,
    };
    run.compare(
        "foreign deadline",
        "verdict",
        a.engine.post_deadline(foreign, 1.),
        b.engine.post_deadline(foreign, 1.),
    );
    run.checkpoint("final idle", &mut a, &mut b);
    run
}

fn case_input<E: Engine + Deadlines>(
    host: &mut Host<E>,
    event: &contract_difftest::script::Event,
) -> Result<(Verdict, Verdict), Verdict> {
    use contract_difftest::script::Event as Input;
    let event = match event {
        Input::Tap(id) | Input::Type(id, _) => {
            let found = host.engine.sync(Question::Find {
                test_id: id.clone(),
            })?;
            let Answered::Node(Some(node)) = found else {
                return Err(Verdict::Dropped);
            };
            match event {
                Input::Tap(_) => Event::Press { node },
                Input::Type(_, text) => Event::Text {
                    node,
                    text: text.clone(),
                },
                _ => unreachable!(),
            }
        }
        Input::Clock(ms) | Input::TestClock(ms) => Event::Clock { by_ms: Some(*ms) },
        Input::Land | Input::InputLand => return Ok((Verdict::Idle, host.engine.run())),
    };
    Ok(host.send(event))
}

fn program(plan: &Plan, case: &contract_difftest::script::Case) -> Run {
    if (!plan.resources.is_empty() || !plan.mutations.is_empty()) && plan.fetches.is_empty() {
        return replies::call_program(plan, case);
    }
    let mut run = Run::default();
    let (mut a, mut b) = match pair(plan, false) {
        Ok(pair) => pair,
        Err(error) => {
            run.difference("construct", error);
            return run;
        }
    };
    let launch = &case.launch;
    assert!(
        launch.time.is_none()
            && launch.place.is_none()
            && launch.shared.is_empty()
            && launch.claims.is_none()
            && launch.window_name.is_none()
            && !launch.rooted
            && !case.stored
            && !case.prerendered,
        "add an Engine input for {}'s launch facts",
        case.name
    );
    open(&mut run, &mut a, &mut b);
    let initial_clock = launch.clock.map(contract_difftest::script::Event::Clock);
    for event in initial_clock.iter().chain(&case.events) {
        let label = event.label();
        run.compare(
            &label,
            "input verdicts",
            case_input(&mut a, event),
            case_input(&mut b, event),
        );
        run.checkpoint(&label, &mut a, &mut b);
    }
    run
}

#[test]
fn host_publishes_authored_inherited_text_properties() {
    let plan = contract::compile(
        "component App\n  view\n    view color=\"#224466\" direction=\"rtl\" font-size=12\n      text \"label\" testId=\"label\"\n",
    ).unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
    let query = Question::Find {
        test_id: "label".into(),
    };
    for (name, answered) in [
        ("core", core.engine.sync(query.clone())),
        ("interim", interim.engine.sync(query)),
    ] {
        assert!(
            matches!(answered, Ok(Answered::Node(Some(_)))),
            "{name}: {answered:?}"
        );
    }
}

/// A container that writes a colour, a size, a weight and an alignment authors those rows
/// of its text and of the text in a button box. A field and a native button keep the
/// platform's, and a button box's implied alignment authors none.
#[test]
fn a_native_control_and_an_implied_declaration_author_no_text_row() {
    let plan = contract::compile(
        "component App\n  state v = \"x\"\n  action edit(t: string)\n    v = t\n  action go\n    v = \"y\"\n  view\n    column\n      view color=\"#224466\" font-size=12 font-weight=700 text-align=\"right\"\n        text \"label\" testId=\"label\"\n        input value=v input=edit aria-label=\"Field\" testId=\"field\"\n        button \"Go\" press=go testId=\"native\"\n        button press=go appearance=\"none\" testId=\"box\"\n          text \"inside\" testId=\"inside\"\n      button press=go appearance=\"none\" testId=\"bare\"\n        text \"bare\" testId=\"plain\"\n",
    )
    .unwrap();
    let (mut core, mut interim) = pair(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[path = "comparison/ledger.rs"]
mod ledger;

#[path = "comparison/replies.rs"]
mod replies;

#[path = "comparison/styled_routes.rs"]
mod styled_routes;

fn without_styles(plan: Plan) -> Plan {
    retain_bindings(plan, |b| b.kind == exact_plan::BindingKind::Prop)
}
fn retain_bindings(mut plan: Plan, keep: impl Fn(&exact_plan::BindingsRow) -> bool) -> Plan {
    let mut bindings = Vec::new();
    for node in plan.nodes.to_mut() {
        let start = bindings.len() as u32;
        bindings.extend(
            node.bindings
                .iter()
                .map(|id| plan.bindings.get(id.0 as usize).unwrap())
                .filter(|b| keep(b)),
        );
        node.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *plan.bindings.to_mut() = bindings;
    Plan::decode(&plan.encode()).unwrap()
}

#[path = "comparison/scenes.rs"]
mod scenes;

#[path = "comparison/navigation.rs"]
mod navigation;

#[path = "comparison/boundary.rs"]
mod boundary;
#[path = "comparison/order.rs"]
mod order;
#[path = "comparison/seeds.rs"]
mod seeds;

#[path = "comparison/app_styles.rs"]
mod app_styles;
#[path = "comparison/browser.rs"]
mod browser;
#[path = "comparison/calls.rs"]
mod calls;
#[path = "comparison/cleared.rs"]
mod cleared;
#[path = "comparison/generated.rs"]
mod generated;
#[path = "comparison/presented.rs"]
mod presented;
#[path = "comparison/properties.rs"]
mod properties;
#[path = "comparison/replay.rs"]
mod replay;
#[path = "comparison/routes.rs"]
mod routes;
#[path = "comparison/selection.rs"]
mod selection;
#[path = "comparison/styles.rs"]
mod styles;
#[path = "comparison/tables.rs"]
mod tables;
#[path = "comparison/tabs.rs"]
mod tabs;

#[path = "comparison/bodies.rs"]
mod bodies;
#[path = "comparison/limits.rs"]
mod limits;
#[path = "comparison/lists.rs"]
mod lists;
#[path = "comparison/text_fields.rs"]
mod text_fields;

#[test]
fn ordinary_less_than_matches_numeric_and_utf16_ordering() {
    for (left, right, expected) in [
        ("-2", "1", true),
        ("1", "1", false),
        ("2", "1", false),
        ("\"a\"", "\"ab\"", true),
        ("\"ab\"", "\"a\"", false),
        ("\"z\"", "\"z\"", false),
        ("\"😀\"", "\"\u{e000}\"", true),
    ] {
        let source = format!("component App\n  state a = {left}\n  state b = {right}\n  state yes = false\n  action compare\n    yes = a < b\n  view\n    column\n      button height=24 press=compare aria-label=\"Compare\" testId=\"go\"\n      text (yes ? \"yes\" : \"no\") height=24 testId=\"answer\"\n");
        let plan = contract::compile(&source).unwrap();
        let a = exact_core_link::admit(&plan).unwrap();
        assert!(a.missing.is_empty(), "{:?}", a.missing);
        assert_eq!(a.used.get("opcode.Lt"), Some(&1));
        let (mut core, mut current) = hosts(&plan, false).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut current);
        fn press(host: &mut Host<impl Engine + Deadlines>) {
            let node = generated::find(host, "go").unwrap();
            assert_eq!(host.send(Event::Press { node }).1, Verdict::Accepted);
        }
        press(&mut core);
        press(&mut current);
        run.checkpoint("compare", &mut core, &mut current);
        assert!(run.class() <= 1, "{:?}", run.every);
        let node = generated::find(&mut core, "answer").unwrap();
        let word = if expected { "yes" } else { "no" };
        assert_eq!(
            core.engine.sync(Question::Text { node }),
            Ok(Answered::Texts(vec![word.into()]))
        );
    }
}

#[test]
fn explicit_grid_tracks_match_the_current_engine() {
    let source = include_str!("fixtures/grid-columns.contract");
    let plan = contract::compile(source).unwrap();
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    const LINKS: exact_core_plan::Links =
        include!(concat!(env!("OUT_DIR"), "/grid-columns.links.rs"));
    let selected = CoreEngine::selected(&plan, 7, measured(), LINKS).unwrap();
    let mut selected = Host::new(selected, &plan);
    let mut run = Run::default();
    open(&mut run, &mut selected, &mut reference_host(&plan).unwrap());
    assert!(run.other.is_none(), "{:?}", run.other);
    let core = frames_by_path(&core.scene);
    assert_eq!(frames_by_path(&selected.scene), core);
    let current = frames_by_path(&current.scene);
    assert_eq!(core.len(), 4);
    assert_eq!(core, current);
    let at = |path: &[usize]| core[path].map(f32::from_bits);
    assert_eq!(at(&[0, 0]), [0., 0., 100., 20.]);
    assert_eq!(at(&[0, 1]), [112., 0., 100., 20.]);
    assert_eq!(at(&[0, 2]), [0., 20., 100., 20.]);

    // Seed a template reader that loses the second track after successful admission.
    let mut broken = LINKS;
    let mut styles = *broken.styles.unwrap();
    styles.grid.as_mut().unwrap().configure = |plan, factory| {
        use exact_core_layout::templates::{install, Breadth, Track};
        let columns = exact_core_plan::grid_literals(plan)
            .map(|(id, _)| (id, vec![Track::MinMax(Breadth::Px(0.), Breadth::Fr(1.))]))
            .collect();
        install(factory, columns)
    };
    broken.styles = Some(Box::leak(Box::new(styles)));
    let broken = CoreEngine::selected(&plan, 7, measured(), broken).unwrap();
    let mut broken = Host::new(broken, &plan);
    let mut run = Run::default();
    open(&mut run, &mut broken, &mut reference_host(&plan).unwrap());
    assert_eq!(broken.scene.header.revision, 1);
    let seeded = frames_by_path(&broken.scene);
    assert_eq!(
        seeded[&[0, 1][..]].map(f32::from_bits),
        [0., 20., 212., 20.]
    );
    assert_ne!(seeded, current);
}

#[test]
fn computed_styles_follow_their_keyed_rows_after_a_move() {
    let source = include_str!("fixtures/computed-row.contract");
    let plan = contract::compile(source).unwrap();
    const LINKS: exact_core_plan::Links =
        include!(concat!(env!("OUT_DIR"), "/computed-row.links.rs"));
    let selected = CoreEngine::selected(&plan, 7, measured(), LINKS).unwrap();
    let (mut core, mut current) = (Host::new(selected, &plan), reference_host(&plan).unwrap());
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    let rows = |scene: &Snapshot| {
        let tables = scene.tables();
        let mut rows = std::collections::BTreeMap::new();
        for item in &tables.items {
            let paint = tables.sides.paints.get(&u64::from(item.node.node));
            let text = item
                .children
                .first()
                .and_then(|id| tables.sides.texts.get(&u64::from(*id)));
            if let (Some((paint, _)), Some((_, text))) = (paint, text) {
                rows.insert(
                    text.clone(),
                    (item.node.node, paint.background_light, paint.top_light),
                );
            }
        }
        rows
    };
    let initial = rows(&core.scene);
    assert_eq!(initial["a"].1, 0x223344ff);
    assert_eq!(initial["b"].1, 0x556677ff);
    assert_eq!((initial["a"].2, initial["b"].2), (0xaa1100ff, 0xbb2200ff));
    fn press(host: &mut Host<impl Engine + Deadlines>) {
        let node = generated::find(host, "change").unwrap();
        assert_eq!(host.send(Event::Press { node }).1, Verdict::Accepted);
    }
    for reverse in [true, false] {
        press(&mut core);
        press(&mut current);
        run.checkpoint("computed styles", &mut core, &mut current);
        assert!(run.other.is_none(), "{:?}", run.other);
        let actual = rows(&core.scene);
        assert_eq!((actual["a"].0, actual["a"].1), (initial["a"].0, 0x556677ff));
        assert_eq!((actual["b"].0, actual["b"].1), (initial["b"].0, 0x223344ff));
        let cold = source.replace("state active = \"a\"", "state active = \"b\"");
        let cold = cold.replace(
            "state reverse = false",
            &format!("state reverse = {reverse}"),
        );
        let cold = contract::compile(&cold).unwrap();
        let (mut cold, _) = hosts(&cold, false).unwrap();
        cold.engine.open("/").unwrap();
        assert_eq!(cold.receive().unwrap(), Some(Verdict::Accepted));
        assert_eq!(frames_by_path(&cold.scene), frames_by_path(&core.scene));
        let settled = |scene: &Snapshot| {
            rows(scene)
                .into_iter()
                .map(|(key, (_, fill, border))| (key, (fill, border)))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(settled(&core.scene), settled(&cold.scene));
    }

    // Seed a settled predicate that retains its first input through a keyed move.
    assert_eq!(source.matches("word == active").count(), 1);
    let seed = contract::compile(&source.replace("word == active", "word == \"a\"")).unwrap();
    let (mut seeded, _) = hosts(&seed, false).unwrap();
    let mut reference = reference_host(&plan).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut seeded, &mut reference);
    assert!(run.other.is_none(), "{:?}", run.other);
    press(&mut seeded);
    press(&mut reference);
    run.checkpoint("seeded keyed paint", &mut seeded, &mut reference);
    assert!(
        run.other.as_deref().is_some_and(|s| s.contains("Paint")),
        "{:?}",
        run.other
    );
    assert_eq!(rows(&seeded.scene)["a"].1, 0x223344ff);
}

#[test]
fn nested_positioned_boxes_publish_the_current_engine_ranks() {
    let source = r#"component App
  view
    view width=120 height=120 position="relative"
      view width=100 height=100
        view position="absolute" width=30 height=30 z-index=2
      view position="absolute" width=30 height=30 z-index=1
      view position="absolute" width=30 height=30 z-index=-1
"#;
    let plan = contract::compile(source).unwrap();
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    use exact_scene::{PaintOrder, Side};
    let ranks = |scene: &Snapshot| {
        let tables = scene.tables();
        let rows = PaintOrder::of(&tables.sides);
        tables
            .items
            .iter()
            .map(|item| {
                rows.get(&u64::from(item.node.node))
                    .map(|(r, _)| (r.rank, r.isolated))
            })
            .collect::<Vec<_>>()
    };
    let expected = vec![
        None,
        Some((1, 1)),
        Some((4, 0)),
        Some((2, 0)),
        Some((-2, 0)),
    ];
    assert_eq!(ranks(&current.scene), expected);
    assert_eq!(ranks(&core.scene), expected);

    assert_eq!(source.matches("z-index=2").count(), 1);
    let seed = contract::compile(&source.replace("z-index=2", "z-index=0")).unwrap();
    let (mut seeded, _) = hosts(&seed, false).unwrap();
    let mut reference = reference_host(&plan).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut seeded, &mut reference);
    let seeded = ranks(&seeded.scene);
    assert_eq!(seeded[2], Some((1, 0)));
    assert_ne!(seeded, expected);
}

#[test]
fn safe_area_samples_match_cold_open_and_refuse_invalid_edges() {
    use exact_engine_api::{InsetViewport, SafeAreaInsets};
    let plan = contract::compile(include_str!("fixtures/safe-area.contract")).unwrap();
    let viewport = measured().viewport;
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    let sample = SafeAreaInsets {
        top: 19.,
        left: 7.,
        ..Default::default()
    };
    #[cfg(exact_native)]
    assert_eq!(
        current.engine.resize_with_insets(viewport, sample),
        Verdict::Accepted
    );
    assert_eq!(
        core.engine.resize_with_insets(viewport, sample),
        Verdict::Accepted
    );
    assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
    #[cfg(exact_native)]
    {
        assert_eq!(current.receive().unwrap(), Some(Verdict::Accepted));
        assert_eq!(frames_by_path(&core.scene), frames_by_path(&current.scene));
    }
    let frames = frames_by_path(&core.scene);
    assert_eq!(frames[&[0, 0][..]].map(f32::from_bits), [9., 19., 30., 10.]);
    assert_eq!(
        core.engine.resize_with_insets(viewport, sample),
        Verdict::Idle
    );
    let invalid = SafeAreaInsets {
        right: f32::NAN,
        ..sample
    };
    assert_eq!(
        core.engine.resize_with_insets(viewport, invalid),
        Verdict::AppRefused
    );
    assert!(core.take().unwrap().is_none());
    let out_of_layout_range = SafeAreaInsets {
        left: 33_554_430.,
        ..sample
    };
    assert_eq!(
        core.engine
            .resize_with_insets(viewport, out_of_layout_range),
        Verdict::CommitRefused
    );
    assert!(core.take().unwrap().is_none());
    assert_eq!(
        core.engine.resize_with_insets(viewport, sample),
        Verdict::Idle
    );

    const LINKS: exact_core_plan::Links = include!(concat!(env!("OUT_DIR"), "/safe-area.links.rs"));
    let selected = CoreEngine::selected(&plan, 7, measured(), LINKS).unwrap();
    let mut cold = Host::new(selected, &plan);
    assert_eq!(
        cold.engine.resize_with_insets(viewport, sample),
        Verdict::Accepted
    );
    assert_eq!(cold.engine.open("/").unwrap(), "/");
    assert_eq!(cold.receive().unwrap(), Some(Verdict::Accepted));
    assert_eq!(frames_by_path(&cold.scene), frames);
}

#[cfg(exact_native)]
#[test]
fn selected_native_traits_viewport_and_effect_match_the_current_engine() {
    let plan = contract::compile(include_str!("fixtures/native-rows.contract")).unwrap();
    const LINKS: exact_core_plan::Links =
        include!(concat!(env!("OUT_DIR"), "/native-rows.links.rs"));
    let selected = CoreEngine::selected(&plan, 7, measured(), LINKS).unwrap();
    let (mut core, mut current) = (Host::new(selected, &plan), reference_host(&plan).unwrap());
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    let sides = &core.scene.tables().sides;
    assert_eq!(sides.viewports.values().next().unwrap().0.cover, 1);
    let row = sides.effects.values().next().unwrap().0;
    assert_eq!(
        (row.opacity, row.interactive, row.disabled_styled),
        (0.5, 0, 1)
    );
    let hints = &sides.fields.values().next().unwrap().0;
    assert_eq!(hints.correction_off, 1);
    assert_eq!(
        hints.capitalization,
        exact_scene::field_capitalization("words").unwrap()
    );
    assert_eq!(
        hints.returnkey,
        exact_scene::field_returnkey("next").unwrap()
    );
    assert_eq!(
        hints.keyboard,
        exact_scene::field_keyboard("email").unwrap()
    );
    assert_eq!(hints.content, exact_scene::field_content("name").unwrap());
}

#[test]
fn a_plain_button_publishes_its_authored_colour_through_disabled_edits() {
    use contract_difftest::script::Event as Input;
    let source = r##"component App
  state disabled = true
  action toggle
    disabled = !disabled
  view
    column
      button press=toggle testId="toggle"
        text "Change"
      button appearance="none" disabled=disabled color=(disabled ? "#ff0000" : "#0000ff") width=300 height=44
        text "Authored" testId="ink"
"##;
    let plan = contract::compile(source).unwrap();
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    for (step, colour) in [0xff0000ff, 0x0000ffff, 0xff0000ff].into_iter().enumerate() {
        if step != 0 {
            let edit = Input::Tap("toggle".into());
            for result in [
                case_input(&mut core, &edit),
                case_input(&mut current, &edit),
            ] {
                assert_eq!(result, Ok((Verdict::Queued, Verdict::Accepted)));
            }
            run.checkpoint("toggle disabled", &mut core, &mut current);
        }
        assert!(run.other.is_none(), "{:?}", run.other);
        let node = generated::find(&mut core, "ink").unwrap();
        assert_eq!(
            core.scene
                .row::<exact_scene::TextColour>(node)
                .unwrap()
                .0
                .light,
            colour
        );
    }
    assert_eq!(source.matches("appearance=\"none\"").count(), 1);
    let seed =
        contract::compile(&source.replace("appearance=\"none\"", "appearance=\"auto\"")).unwrap();
    let admission = exact_core_link::admit(&seed).unwrap();
    assert_eq!(
        admission.missing.get("style-binding.control-inheritance"),
        Some(&1)
    );
}

#[cfg(exact_native)]
#[test]
fn native_viewport_rejects_an_invalid_alternative_before_open() {
    let make = |alternative: &str| {
        contract::compile(&format!(
            "component App\n  state covered = true\n  action clear\n    covered = false\n  view\n    main viewport-fit=(covered ? \"cover\" : \"{alternative}\")\n      button \"Clear\" width=50 height=20 press=clear\n"
        )).unwrap()
    };
    let good = exact_core_link::admit(&make("contain")).unwrap();
    assert!(good.missing.is_empty(), "{:?}", good.missing);
    let seed = exact_core_link::admit(&make("invalid")).unwrap();
    assert_eq!(
        seed.missing,
        BTreeMap::from([("value.prop.viewportFit".into(), 1)])
    );
}

#[cfg(exact_typography)]
#[test]
fn authored_typography_is_measured_and_published() {
    let source = r#"component App
  view
    view width=160 letter-spacing=2
      text "Several words wrap onto lines" width=90 line-clamp=2 text-overflow="ellipsis"
      text "A long unbroken line" width=100 white-space="nowrap" text-decoration-line="line-through"
"#;
    let plan = contract::compile(source).unwrap();
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    let tables = core.scene.tables();
    let text_style = |i: usize| tables.sides.typography[&u64::from(tables.items[i].node.node)].0;
    assert_eq!(
        (
            text_style(1).spacing,
            text_style(1).clamp,
            text_style(1).overflow
        ),
        (2., 2, 1)
    );
    assert_eq!(
        text_style(2).whitespace,
        exact_kernel::WhiteSpace::Nowrap as u32
    );
    assert_eq!(
        text_style(2).decoration,
        exact_kernel::TextDecorationLine::LineThrough as u32
    );
    // The core sends each text's typography to a styled host, whose frames depend on it.
    let spaced = "Spaced words wrap onto more lines";
    let marker = "      text \"A long unbroken line\"";
    assert_eq!(source.matches(marker).count(), 1);
    let third = format!("      text \"{spaced}\" width=90\n{marker}");
    let plan = contract::compile(&source.replace(marker, &third)).unwrap();
    let typeset = Typeset::default();
    let inputs = exact_core_engine::HostInputs {
        platform: Box::new(typeset.clone()),
        ..measured()
    };
    let mut core = Host::new(CoreEngine::new(&plan, 7, inputs).unwrap(), &plan);
    core.engine.open("/").unwrap();
    assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
    use exact_kernel::WhiteSpace::{Normal, Nowrap};
    let sent = typeset.0.borrow().clone();
    assert_eq!(
        sent,
        BTreeMap::from([
            ("Several words wrap onto lines".into(), (2., 2, Normal)),
            (spaced.into(), (2., 0, Normal)),
            ("A long unbroken line".into(), (2., 0, Nowrap)),
        ])
    );
    let tables = core.scene.tables();
    let heights: Vec<f32> = (1..4).map(|i| tables.items[i].node.height).collect();
    // Clamped to two of four lines; nine spaced characters a line make four; one line.
    assert_eq!(heights, [40., 80., 20.]);
}

#[cfg(exact_typography)]
#[test]
fn child_decoration_keeps_its_authored_value() {
    use exact_kernel::TextDecorationLine as Line;
    let source = r#"component App
  state underlined = true
  action clearAncestor
    underlined = false
  view
    column
      button press=clearAncestor testId="toggle"
        text "Clear underline"
      view text-decoration-line=(underlined ? "underline" : "none")
        view
          text "clear" text-decoration-line="none" testId="clear"
          text "struck" text-decoration-line="line-through" testId="struck"
"#;
    let plan = contract::compile(source).unwrap();
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    fn read(host: &mut Host<impl Engine + Deadlines>, expected: [Line; 2]) {
        for (name, decoration) in ["clear", "struck"].into_iter().zip(expected) {
            let node = u64::from(generated::find(host, name).unwrap());
            assert_eq!(
                host.scene.tables().sides.typography[&node].0.decoration,
                decoration as u32,
                "{name}"
            );
        }
    }
    fn check(host: &mut Host<impl Engine + Deadlines>) {
        host.engine.open("/").unwrap();
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        read(host, [Line::Underline, Line::UnderlineLineThrough]);
        let node = generated::find(host, "toggle").unwrap();
        assert_eq!(host.send(Event::Press { node }).1, Verdict::Accepted);
        assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
        read(host, [Line::None, Line::LineThrough]);
    }
    check(&mut current);
    check(&mut core);

    let initial = "state underlined = true";
    assert_eq!(source.matches(initial).count(), 1);
    let cold = contract::compile(&source.replace(initial, "state underlined = false")).unwrap();
    let (mut core, mut current) = hosts(&cold, false).unwrap();
    open(&mut Run::default(), &mut core, &mut current);
    read(&mut current, [Line::None, Line::LineThrough]);
    read(&mut core, [Line::None, Line::LineThrough]);
}

#[cfg(debug_assertions)]
#[test]
fn an_inset_change_restyles_only_its_edge_readers() {
    use exact_engine_api::{InsetViewport, SafeAreaInsets};
    // One top reader and any number of boxes that only read the bottom edge.
    // The sample changes the top edge alone, so the style pass visits one box.
    for retained in [8, 64] {
        let run = |seed| {
            let unrelated = if seed { "top" } else { "bottom" };
            let mut source = String::from(
                "component App\n  view\n    view width=150 position=\"relative\"\n      view position=\"absolute\" top=\"env(safe-area-inset-top)\" height=10 width=30\n",
            );
            source += &format!("      view width=30 height=\"env(safe-area-inset-{unrelated})\"\n");
            source += &"      view width=30 height=1\n".repeat(retained - 1);
            let plan = contract::compile(&source).unwrap();
            let measured = measured();
            let viewport = measured.viewport;
            let mut host = Host::new(CoreEngine::new(&plan, 7, measured).unwrap(), &plan);
            host.engine.open("/").unwrap();
            assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
            let started = std::time::Instant::now();
            let sample = SafeAreaInsets {
                top: 19.,
                bottom: 1.,
                ..Default::default()
            };
            // Hold the bottom before the measured transition so the application can
            // distinguish a bottom reader from a reader of the changed edge.
            assert_eq!(
                host.engine.resize_with_insets(
                    viewport,
                    SafeAreaInsets {
                        bottom: 1.,
                        ..Default::default()
                    }
                ),
                if seed {
                    Verdict::Idle
                } else {
                    Verdict::Accepted
                }
            );
            let _ = host.receive().unwrap();
            assert_eq!(
                host.engine.resize_with_insets(viewport, sample),
                Verdict::Accepted
            );
            assert_eq!(host.receive().unwrap(), Some(Verdict::Accepted));
            let counters = host.engine.work().unwrap().1;
            eprintln!(
                "{retained} retained, seed={seed}, restyles={}, {} ns",
                counters.restyle_visits,
                started.elapsed().as_nanos()
            );
            counters.restyle_visits
        };
        assert_eq!(run(false), 1);
        assert!(
            run(true) > 1,
            "the bound refuses a second reader on the changed edge"
        );
    }
}

#[cfg(all(exact_native, exact_scene_admission))]
#[test]
fn review_a_head_holds_no_child() {
    let source = "component App\n  view\n    column\n      head title=\"The document\"\n      view width=30 height=10\n      text \"after\"\n";
    let plan = contract::compile(source).unwrap();
    assert!(exact_core_link::admit(&plan).unwrap().missing.is_empty());
    let mut orphaned = plan.clone();
    let head = plan
        .nodes
        .iter()
        .position(|n| n.node_type == exact_kernel::NodeType::Head as u8)
        .unwrap();
    // The source compiler gives a Head no children; a plan can, so move the next view under it.
    let child = head + 1;
    let at = |n: usize| plan.node(exact_plan::NodesId(n as u32)).parent;
    assert_eq!(at(child), at(head));
    orphaned.nodes.to_mut()[child].parent = Some(exact_plan::NodesId(head as u32));
    orphaned.nodes.to_mut()[child].order = 0;
    let orphaned = Plan::decode(&orphaned.encode()).unwrap();
    let missing = exact_core_link::admit(&orphaned).unwrap().missing;
    assert_eq!(
        missing.get("nodes.parent.non-container"),
        Some(&1),
        "{missing:?}"
    );
    assert!(CoreEngine::new(&orphaned, 7, measured()).is_err());
    assert!(CoreEngine::new(&plan, 7, measured()).is_ok());
}

#[cfg(all(exact_native, exact_scene_admission))]
#[test]
fn the_native_document_title_does_not_take_a_layout_track() {
    let source = r##"component App
  view
    column gap=6 min-width=20
      view width=30 height=10
      head title="The document"
      view display="block" opacity=0.5 background-color="#aabbcc" width=30 height=10
"##;
    let mut plan = contract::compile(source).unwrap();
    // The source compiler restricts Head attributes. Exercise the plan reader with style rows.
    let head = plan
        .nodes
        .iter()
        .position(|n| n.node_type == exact_kernel::NodeType::Head as u8)
        .unwrap() as u32;
    let style = |id: exact_kernel::StyleId| {
        plan.bindings
            .iter()
            .find(|b| b.written && b.kind == exact_plan::BindingKind::Style && b.id == id as u16)
            .unwrap()
    };
    let display = style(exact_kernel::StyleId::Display);
    let mut height = style(exact_kernel::StyleId::MinWidth);
    height.id = exact_kernel::StyleId::Height as u16;
    let mut bindings: Vec<_> = plan
        .node(exact_plan::NodesId(head))
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .collect();
    bindings.extend([
        display,
        height,
        style(exact_kernel::StyleId::Opacity),
        style(exact_kernel::StyleId::BackgroundColor),
    ]);
    plan.nodes.to_mut()[head as usize].bindings = exact_plan::BindingsRange {
        start: plan.bindings.len() as u32,
        len: bindings.len() as u32,
    };
    plan.bindings.to_mut().extend(bindings);
    let plan = Plan::decode(&plan.encode()).unwrap();
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    let mut run = Run::default();
    open(&mut run, &mut core, &mut current);
    assert!(run.other.is_none(), "{:?}", run.other);
    let tables = core.scene.tables();
    assert_eq!(
        tables.sides.titles.values().next().unwrap().1,
        "The document"
    );
    for scene in [&core.scene, &current.scene] {
        let tables = scene.tables();
        let (title, value) = tables.sides.titles.values().next().unwrap();
        assert_eq!(value, "The document");
        let item = scene.item(title.node).unwrap();
        assert_eq!(
            item.node,
            exact_scene::Node::new(
                title.node,
                item.node.generation,
                exact_scene::Kind::Head as u32,
                0,
                0.,
                0.,
                0.,
                0.
            )
        );
        assert!(item.children.is_empty());
        assert!(!tables.sides.effects.contains_key(&u64::from(title.node)));
        assert_eq!(tables.sides.effects.len(), 1);
        assert!(!tables.sides.paints.contains_key(&u64::from(title.node)));
        assert_eq!(tables.sides.paints.len(), 1);
        let frames = frames_by_path(scene);
        assert_eq!(frames[&[0, 1][..]].map(f32::from_bits), [0.; 4]);
        assert_eq!(frames[&[0, 2][..]].map(f32::from_bits), [0., 16., 30., 10.]);
    }
}

#[test]
fn review_hidden_safe_area_readers_use_the_sample_when_shown() {
    use exact_engine_api::{InsetViewport, SafeAreaInsets};
    let hidden = r#"component App
  state shown = "none"
  action show
    shown = "flex"
  view
    column
      button press=show testId="show"
        text "Show"
      view display=shown
        view
          view padding-left="calc(2px + env(safe-area-inset-left))"
            view width=10 height=10
"#;
    let viewport = measured().viewport;
    let large = SafeAreaInsets {
        left: 33_554_430.,
        ..Default::default()
    };
    let usable = SafeAreaInsets { left: 7., ..large };
    for retained in [8, 64] {
        let source = format!(
            "{hidden}{}",
            "      view width=10 height=1\n".repeat(retained)
        );
        let plan = contract::compile(&source).unwrap();
        let (mut core, _) = hosts(&plan, false).unwrap();
        core.engine.open("/").unwrap();
        assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
        let before = frames_by_path(&core.scene);
        let started = std::time::Instant::now();
        assert_eq!(
            core.engine.resize_with_insets(viewport, large),
            Verdict::Idle
        );
        assert!(core.take().unwrap().is_none());
        let next = core.engine.work().unwrap().1;
        let restyles = next.restyle_visits;
        let solves = next.solver_work;
        assert_eq!((restyles, solves), (0, 0));
        eprintln!(
            "{retained} retained boxes, {restyles} restyles, {solves} solver steps, {} ns",
            started.elapsed().as_nanos()
        );

        let (mut cold_hidden, _) = hosts(&plan, false).unwrap();
        assert_eq!(
            cold_hidden.engine.resize_with_insets(viewport, large),
            Verdict::Accepted
        );
        cold_hidden.engine.open("/").unwrap();
        assert_eq!(cold_hidden.receive().unwrap(), Some(Verdict::Accepted));
        assert_eq!(frames_by_path(&cold_hidden.scene), before);

        let node = generated::find(&mut core, "show").unwrap();
        assert_eq!(core.send(Event::Press { node }).1, Verdict::CommitRefused);
        assert!(core.take().unwrap().is_none());
        assert_eq!(frames_by_path(&core.scene), before);
        assert_eq!(
            core.engine.resize_with_insets(viewport, large),
            Verdict::Idle
        );

        assert_eq!(
            core.engine.resize_with_insets(viewport, usable),
            Verdict::Idle
        );
        assert!(core.take().unwrap().is_none());
        assert_eq!(core.send(Event::Press { node }).1, Verdict::Accepted);
        assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
        let frames = frames_by_path(&core.scene);
        assert_eq!(
            frames[&[0, 1, 0, 0, 0][..]].map(f32::from_bits),
            [9., 0., 10., 10.]
        );

        let hidden = "shown = \"none\"";
        assert_eq!(source.matches(hidden).count(), 1);
        let shown = contract::compile(&source.replace(hidden, "shown = \"flex\"")).unwrap();
        let (mut cold, _) = hosts(&shown, false).unwrap();
        assert_eq!(
            cold.engine.resize_with_insets(viewport, usable),
            Verdict::Accepted
        );
        cold.engine.open("/").unwrap();
        assert_eq!(cold.receive().unwrap(), Some(Verdict::Accepted));
        assert_eq!(frames, frames_by_path(&cold.scene));
    }
}

#[test]
fn review_an_idle_inset_resize_clears_the_previous_font_refusal() {
    use exact_engine_api::{InsetViewport, SafeAreaInsets};
    let plan = contract::compile(include_str!("fixtures/safe-area.contract")).unwrap();
    let (mut core, _) = hosts(&plan, false).unwrap();
    core.engine.open("/").unwrap();
    assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
    let viewport = measured().viewport;
    let insets = SafeAreaInsets::default();
    let bad = Viewport {
        font: 4_000_000.,
        ..viewport
    };
    assert_eq!(
        core.engine.resize_with_insets(bad, insets),
        Verdict::AppRefused
    );
    assert_eq!(
        core.engine.resize_refusal().unwrap().detail,
        "layout.font-range"
    );
    assert_eq!(
        core.engine.resize_with_insets(viewport, insets),
        Verdict::Idle
    );
    assert_eq!(core.engine.resize_refusal(), None);
    assert!(core.take().unwrap().is_none());
}

#[cfg(exact_native)]
#[test]
fn review_email_checks_capitalization_values_before_forcing_none() {
    let source = r#"component App
  view
    input type="email" autocapitalize="words" aria-label="Email" width=42
"#;
    let plan = contract::compile(source).unwrap();
    let mut number = plan.clone();
    let numeric = number
        .bindings
        .iter()
        .find(|b| {
            b.kind == exact_plan::BindingKind::Style && b.id == exact_kernel::StyleId::Width as u16
        })
        .unwrap()
        .expr;
    number
        .bindings
        .to_mut()
        .iter_mut()
        .find(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel::PropId::Autocapitalize as u16
        })
        .unwrap()
        .expr = numeric;
    let number = Plan::decode(&number.encode()).unwrap();
    let missing = exact_core_link::admit(&number).unwrap().missing;
    assert_eq!(missing.get("value.prop.autocapitalize"), Some(&1));
    let (mut core, mut current) = hosts(&plan, false).unwrap();
    open(&mut Run::default(), &mut core, &mut current);
    let none = exact_scene::field_capitalization("none").unwrap();
    for scene in [&core.scene, &current.scene] {
        assert_eq!(
            scene
                .tables()
                .sides
                .fields
                .values()
                .next()
                .unwrap()
                .0
                .capitalization,
            none
        );
    }
}

#[cfg(exact_native)]
#[test]
fn review_native_opacity_publishes_without_a_carried_column_entry() {
    const LINKS: exact_core_plan::Links =
        include!(concat!(env!("OUT_DIR"), "/opacity-only.links.rs"));
    let plan = Plan::decode(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/opacity-only.plan"
    )))
    .unwrap();
    let check = |links: exact_core_plan::Links| links.selection() & exact_core_plan::CARRIED == 0;
    assert!(check(LINKS));
    assert!(!check(exact_core_plan::Links {
        columns: Some(&exact_core_plan::COLUMNS),
        ..LINKS
    }));
    let selected = CoreEngine::<false, false, false, { LINKS.selection() }>::product(
        &plan,
        7,
        measured(),
        LINKS,
    )
    .unwrap();
    let mut core = Host::new(selected, &plan);
    core.engine.open("/").unwrap();
    assert_eq!(core.receive().unwrap(), Some(Verdict::Accepted));
    let tables = core.scene.tables();
    let effect = tables.sides.effects.values().next().unwrap().0;
    assert_eq!(
        (effect.opacity, effect.interactive, effect.disabled_styled),
        (0.5, 1, 0)
    );
}
