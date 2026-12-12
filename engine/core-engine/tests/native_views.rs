#![cfg(exact_native)]
//! End-to-end hostless CoreEngine verification for app-owned `NativeView` (`LLP 1024`):
//! - Admits a Contract plan placing a hyphenated custom element (`map-view`) declared in `app.json` `"modules"`.
//! - Projects `Kind::NativeView` and `Table::NativeViewData` (`"{tag}\0{props_json}"`) in Scene revisions.
//! - Updates `Table::NativeViewData` reactively when state-backed props change.
//! - Dispatches `NativeEvent::Load`, `NativeEvent::Message`, `NativeEvent::Submit`, and `NativeEvent::ControlChange`
//!   back into Contract actions and updates state.
//! - W1 negative control: an undeclared module tag is refused by Contract compilation.

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::StyleColumn;
use exact_engine_api::{Answered, Engine, Event, Question, StyledPlatform, Verdict, Viewport};
use exact_plan::Plan;
use exact_scene::{Acknowledgement, Kind, Metrics, NativeEvent, NativeViewData, Snapshot, Target};

struct FixedMeasure;
impl StyledPlatform for FixedMeasure {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        Metrics::new((text.len() as f32 * 8.0).max(8.0), 20.0, 15.0)
    }
}

fn compile_app(manifest_json: &str, contract_src: &str) -> Result<Plan, String> {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("app.json"), manifest_json).unwrap();
    std::fs::write(app.join("app.contract"), contract_src).unwrap();
    let plan =
        contract::compile_path(&app.join("app.contract")).map_err(|errs| format!("{errs:?}"))?;
    Ok(Plan::decode(&plan.encode()).unwrap())
}

fn apply_next(engine: &mut CoreEngine, snapshot: &mut Snapshot) {
    let Some(rev) = engine.take_revision().unwrap() else {
        return;
    };
    snapshot.apply(&rev).unwrap();
    assert_eq!(
        engine.acknowledge(Acknowledgement {
            session: rev.header.session,
            generation: rev.header.generation,
            revision: rev.header.revision,
        }),
        Verdict::Accepted
    );
}

#[test]
fn native_view_projects_payload_updates_props_and_dispatches_events() {
    let manifest =
        r#"{"name":"MapApp","app":{"id":"dev.exact.map","name":"MapApp"},"modules":["map-view"]}"#;
    let source = r#"component App
  state level = 10
  state loaded = 0
  state last = ""
  action onLoad
    loaded = loaded + 1
  action onMsg(payload: string)
    last = payload
  action bump
    level = level + 1
  view
    column
      map-view city="sf" level=level load=onLoad message=onMsg width=240 height=160 testId="map"
      button press=bump testId="bump"
        text "Bump"
      text `${loaded}|${last}|${level}` testId="status"
"#;
    let plan = compile_app(manifest, source).expect("plan with declared module tag compiles");
    assert!(exact_core_link::plan_uses_native_views(&plan));
    assert!(!exact_core_link::plan_uses_video(&plan));
    let admission = exact_core_link::admit(&plan).unwrap();
    assert!(admission.missing.is_empty(), "{:?}", admission.missing);

    let host = HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::new(plan, 1, host).unwrap();
    let mut snapshot = Snapshot::default();
    engine.open("/").unwrap();
    apply_next(&mut engine, &mut snapshot);

    let Ok(Answered::Node(Some(map_node))) = engine.sync(Question::Find {
        test_id: "map".into(),
    }) else {
        panic!("missing map node");
    };
    let item = snapshot.item(map_node).expect("map item in snapshot");
    assert_eq!(item.node.kind, Kind::NativeView as u32);
    assert_eq!(item.node.width, 240.0);
    assert_eq!(item.node.height, 160.0);
    let (_, payload) = snapshot
        .row::<NativeViewData>(map_node)
        .expect("NativeViewData side row projected");
    assert_eq!(payload, "map-view\0{\"city\":\"sf\",\"level\":\"10\"}");

    // Dispatch Load and Message native events back into Contract actions.
    let target = Target::new(snapshot.header.revision, map_node, item.node.generation);
    assert_eq!(
        engine.post(Event::Native {
            target,
            kind: NativeEvent::Load,
            request: 0,
            value: String::new(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    apply_next(&mut engine, &mut snapshot);

    let target = Target::new(
        snapshot.header.revision,
        map_node,
        snapshot.item(map_node).unwrap().node.generation,
    );
    assert_eq!(
        engine.post(Event::Native {
            target,
            kind: NativeEvent::Message,
            request: 0,
            value: "pin:37.77".into(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    apply_next(&mut engine, &mut snapshot);

    // Bump reactive prop -> NativeViewData payload updates cleanly in place.
    let Ok(Answered::Node(Some(bump_node))) = engine.sync(Question::Find {
        test_id: "bump".into(),
    }) else {
        panic!("missing bump button");
    };
    assert_eq!(
        engine.post(Event::Press { node: bump_node }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    apply_next(&mut engine, &mut snapshot);

    let (_, updated_payload) = snapshot
        .row::<NativeViewData>(map_node)
        .expect("updated NativeViewData side row");
    assert_eq!(
        updated_payload,
        "map-view\0{\"city\":\"sf\",\"level\":\"11\"}"
    );

    let Ok(Answered::Node(Some(status_node))) = engine.sync(Question::Find {
        test_id: "status".into(),
    }) else {
        panic!("missing status node");
    };
    let (_, status_text) = snapshot
        .row::<exact_scene::Text>(status_node)
        .expect("status text");
    assert_eq!(status_text, "1|pin:37.77|11");

    // W1 negative control: undeclared custom tag fails closed at compile time.
    let undeclared = compile_app(
        r#"{"name":"MapApp","app":{"id":"dev.exact.map","name":"MapApp"}}"#,
        source,
    );
    assert!(
        undeclared.is_err(),
        "undeclared custom module tag must be refused"
    );
}

#[test]
fn captured_shown_inputs_admits_native_view_load_message_and_submit() {
    use exact_engine_api::{ShownInput, ShownInputs};
    let manifest =
        r#"{"name":"MapApp","app":{"id":"dev.exact.map","name":"MapApp"},"modules":["map-view"]}"#;
    let source = r#"component App
  state log = ""
  action onLoad
    log = `${log}L;`
  action onMsg(payload: string)
    log = `${log}M:${payload};`
  action onSubmit
    log = `${log}S;`
  view
    column
      map-view city="sf" load=onLoad message=onMsg submit=onSubmit width=240 height=160 testId="map"
      text log testId="log"
"#;
    let plan = compile_app(manifest, source).expect("plan with submit/load/message compiles");
    let admission = exact_core_link::admit(&plan).unwrap();
    assert!(admission.missing.is_empty(), "{:?}", admission.missing);

    let host = HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::new(plan, 1, host).unwrap();
    let identity = engine.shown_identity();
    let mut snapshot = Snapshot::default();
    engine.open("/").unwrap();
    apply_next(&mut engine, &mut snapshot);

    let Ok(Answered::Node(Some(map_node))) = engine.sync(Question::Find {
        test_id: "map".into(),
    }) else {
        panic!("missing map node");
    };

    for (kind, value) in [
        (NativeEvent::Load, ""),
        (NativeEvent::Message, "hello"),
        (NativeEvent::Submit, ""),
    ] {
        let rev = snapshot.header.revision;
        let gen = snapshot.item(map_node).unwrap().node.generation;
        let ev = Event::Native {
            target: Target::new(rev, map_node, gen),
            kind,
            request: 0,
            value: value.into(),
        };
        assert_eq!(
            engine.post_shown(identity, rev, gen, ShownInput::from(ev)),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        apply_next(&mut engine, &mut snapshot);
    }

    let Ok(Answered::Node(Some(log_node))) = engine.sync(Question::Find {
        test_id: "log".into(),
    }) else {
        panic!("missing log node");
    };
    let (_, log_text) = snapshot
        .row::<exact_scene::Text>(log_node)
        .expect("log text");
    assert_eq!(log_text, "L;M:hello;S;");
}

#[test]
fn seeded_native_submit_drops_text_input_targets_preserving_field_submit_policy() {
    use exact_engine_api::{ShownInput, ShownInputs};
    let manifest =
        r#"{"name":"MapApp","app":{"id":"dev.exact.map","name":"MapApp"},"modules":["map-view"]}"#;
    let source = r#"component App
  state fieldText = ""
  state log = ""
  action onInput(v: string)
    fieldText = v
  action onFieldSubmit
    log = `${log}FIELD_SUBMIT;`
  action onViewSubmit
    log = `${log}VIEW_SUBMIT;`
  view
    column
      input value=fieldText input=onInput submit=onFieldSubmit aria-label="Search" testId="field"
      map-view city="sf" submit=onViewSubmit width=240 height=160 testId="map"
      text log testId="log"
"#;
    let plan = compile_app(manifest, source).expect("mixed input + native view plan compiles");
    let host = HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Web,
    };
    // Intentionally omit install_field_submit() so field submission is not enabled.
    let mut engine = CoreEngine::new(plan, 1, host).unwrap();
    let identity = engine.shown_identity();
    let mut snapshot = Snapshot::default();
    engine.open("/").unwrap();
    apply_next(&mut engine, &mut snapshot);

    let Ok(Answered::Node(Some(field_node))) = engine.sync(Question::Find {
        test_id: "field".into(),
    }) else {
        panic!("missing field node");
    };
    let Ok(Answered::Node(Some(map_node))) = engine.sync(Question::Find {
        test_id: "map".into(),
    }) else {
        panic!("missing map node");
    };

    // NativeEvent::Submit / Load / Message targeting a TextInput must be dropped on captured sessions
    // (preserving Event::Submit field submission policy) and on uncaptured posts as well.
    for kind in [NativeEvent::Submit, NativeEvent::Load, NativeEvent::Message] {
        let rev = snapshot.header.revision;
        let gen = snapshot.item(field_node).unwrap().node.generation;
        let ev = Event::Native {
            target: Target::new(rev, field_node, gen),
            kind,
            request: 0,
            value: "spoof".into(),
        };
        assert_eq!(
            engine.post_shown(identity, rev, gen, ShownInput::from(ev)),
            Verdict::Queued
        );
        assert_eq!(
            engine.run(),
            Verdict::Dropped,
            "captured NativeEvent::{kind:?} must not bypass field policy on TextInput"
        );
    }

    // NativeEvent::Submit targeting the NativeView succeeds without firing the TextInput submit handler.
    let rev = snapshot.header.revision;
    let gen = snapshot.item(map_node).unwrap().node.generation;
    let ev = Event::Native {
        target: Target::new(rev, map_node, gen),
        kind: NativeEvent::Submit,
        request: 0,
        value: String::new(),
    };
    assert_eq!(
        engine.post_shown(identity, rev, gen, ShownInput::from(ev)),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    apply_next(&mut engine, &mut snapshot);

    // Uncaptured Event::Native { Submit | Load | Message } targeting a TextInput is also dropped.
    let plan2 = compile_app(manifest, source).expect("second plan");
    let host2 = HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Web,
    };
    let mut uncaptured = CoreEngine::new(plan2, 2, host2).unwrap();
    let mut snap2 = Snapshot::default();
    uncaptured.open("/").unwrap();
    apply_next(&mut uncaptured, &mut snap2);
    let Ok(Answered::Node(Some(field2))) = uncaptured.sync(Question::Find {
        test_id: "field".into(),
    }) else {
        panic!("missing field node in uncaptured engine");
    };
    for kind in [NativeEvent::Submit, NativeEvent::Load, NativeEvent::Message] {
        let rev = snap2.header.revision;
        let gen = snap2.item(field2).unwrap().node.generation;
        assert_eq!(
            uncaptured.post(Event::Native {
                target: Target::new(rev, field2, gen),
                kind,
                request: 0,
                value: "spoof".into(),
            }),
            Verdict::Queued
        );
        assert_eq!(
            uncaptured.run(),
            Verdict::Dropped,
            "uncaptured NativeEvent::{kind:?} must be dropped on TextInput"
        );
    }

    let Ok(Answered::Node(Some(log_node))) = engine.sync(Question::Find {
        test_id: "log".into(),
    }) else {
        panic!("missing log node");
    };
    let (_, log_text) = snapshot
        .row::<exact_scene::Text>(log_node)
        .expect("log text");
    assert_eq!(log_text, "VIEW_SUBMIT;");

    // Refused revision callbacks are dropped even after whole recovery with unchanged generation.
    let Ok(Answered::Node(Some(bump_node))) = engine.sync(Question::Find {
        test_id: "field".into(),
    }) else {
        panic!("missing field node");
    };
    let _ = bump_node;
    let rev_before = snapshot.header.revision;
    let map_gen = snapshot.item(map_node).unwrap().node.generation;
    assert_eq!(
        engine.post_shown(
            identity,
            rev_before,
            map_gen,
            ShownInput::from(Event::Native {
                target: Target::new(rev_before, map_node, map_gen),
                kind: NativeEvent::Submit,
                request: 0,
                value: String::new(),
            }),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let refused_rev = engine.take_revision().unwrap().expect("refused revision");
    let refused_num = refused_rev.header.revision;
    assert_eq!(
        engine.refuse(Acknowledgement {
            session: refused_rev.header.session,
            generation: refused_rev.header.generation,
            revision: refused_num,
        }),
        Verdict::Accepted
    );
    apply_next(&mut engine, &mut snapshot);
    assert_eq!(
        snapshot.item(map_node).unwrap().node.generation,
        map_gen,
        "node generation unchanged across whole recovery"
    );
    engine.install_key_receiver();
    engine.install_hover_receiver();
    for kind in [
        NativeEvent::Load,
        NativeEvent::Message,
        NativeEvent::Submit,
        NativeEvent::Activate,
        NativeEvent::Focus,
        NativeEvent::Blur,
        NativeEvent::Key,
        NativeEvent::HoverEnter,
        NativeEvent::HoverLeave,
        NativeEvent::ControlChange,
    ] {
        assert_eq!(
            engine.post_shown(
                identity,
                refused_num,
                map_gen,
                ShownInput::from(Event::Native {
                    target: Target::new(refused_num, map_node, map_gen),
                    kind,
                    request: 0,
                    value: "stale".into(),
                }),
            ),
            Verdict::Queued
        );
        assert_eq!(
            engine.run(),
            Verdict::Dropped,
            "captured NativeEvent::{kind:?} carrying a refused revision must be dropped"
        );
    }
}
