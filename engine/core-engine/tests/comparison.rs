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
