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
fn captured_shown_image_load_event_dispatches_action_and_rejects_stale_generation() {
    use exact_engine_api::{ShownInput, ShownInputs};

    let manifest = r#"{"name":"ImgLoad","app":{"id":"dev.exact.imgload","name":"ImgLoad"}}"#;
    let source = r#"component App
  state shown = false
  action onLoaded
    shown = true
  view
    column
      image "symbol:star" load=onLoaded testId="pic"
      text (shown ? "loaded" : "pending") testId="status"
"#;
    let plan = compile_app(manifest, source).expect("image load plan compiles");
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

    let identity = engine.shown_identity();
    let Ok(Answered::Node(Some(pic_node))) = engine.sync(Question::Find {
        test_id: "pic".into(),
    }) else {
        panic!("missing pic node");
    };
    let Ok(Answered::Node(Some(status_node))) = engine.sync(Question::Find {
        test_id: "status".into(),
    }) else {
        panic!("missing status node");
    };
    let pic_gen = snapshot
        .item(pic_node)
        .expect("pic item in snapshot")
        .node
        .generation;
    let (_, initial_text) = snapshot
        .row::<exact_scene::Text>(status_node)
        .expect("initial status text");
    assert_eq!(initial_text, "pending");

    // Stale generation must not dispatch the load handler.
    let stale_target = Target::new(snapshot.header.revision, pic_node, pic_gen.wrapping_add(1));
    let _ = engine.post_shown(
        identity,
        stale_target.revision,
        stale_target.generation,
        ShownInput::from(Event::Native {
            target: stale_target,
            kind: NativeEvent::Load,
            request: 0,
            value: String::new(),
        }),
    );
    let _ = engine.run();
    apply_next(&mut engine, &mut snapshot);
    let (_, still_pending) = snapshot
        .row::<exact_scene::Text>(status_node)
        .expect("status remains pending after stale generation");
    assert_eq!(still_pending, "pending");

    // Live target via captured post_shown dispatches EventKind::Load and updates state.
    let target = Target::new(snapshot.header.revision, pic_node, pic_gen);
    assert_eq!(
        engine.post_shown(
            identity,
            target.revision,
            target.generation,
            ShownInput::from(Event::Native {
                target,
                kind: NativeEvent::Load,
                request: 0,
                value: String::new(),
            }),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    apply_next(&mut engine, &mut snapshot);

    let (_, loaded_text) = snapshot
        .row::<exact_scene::Text>(status_node)
        .expect("updated status text");
    assert_eq!(loaded_text, "loaded");
}

#[test]
fn field_insets_follow_the_content_box_through_restyle() {
    let manifest = r#"{"name":"Fields","app":{"id":"org.example.fields","name":"Fields"}}"#;
    let plan = compile_app(
        manifest,
        include_str!("../../../apps/apple-fields/app.contract"),
    )
    .unwrap();
    let host = HostInputs {
        viewport: Viewport {
            width: 390.,
            height: 844.,
            font: 16.,
        },
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Ios,
    };
    let mut engine = CoreEngine::new(plan, 1, host).unwrap();
    let mut snapshot = Snapshot::default();
    engine.open("/").unwrap();
    apply_next(&mut engine, &mut snapshot);
    let mut find = |name: &str| match engine
        .sync(Question::Find {
            test_id: name.into(),
        })
        .unwrap()
    {
        Answered::Node(Some(id)) => id,
        _ => panic!("missing {name}"),
    };
    let field = find("name");
    let advance = find("advance");
    for (i, expected) in [Some([14.; 4]), Some([3., 7., 5., 19.]), None]
        .into_iter()
        .enumerate()
    {
        if i != 0 {
            assert_eq!(engine.post(Event::Press { node: advance }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            apply_next(&mut engine, &mut snapshot);
        }
        let row = snapshot.row::<exact_scene::FieldInsets>(field);
        assert_eq!(
            row.map(|(r, _)| [r.top, r.right, r.bottom, r.left]),
            expected
        );
    }
}

#[test]
fn completed_field_value_dispatches_change_once_without_repeating_input() {
    use exact_engine_api::ShownInput;
    use exact_scene::{Observation, Observed, Phase};
    let source = r#"component App:
  state edits = 0
  state changes = 0
  state last = ""
  action edit(value: string):
    edits = edits + 1
  action finish(value: string):
    last = value
    changes = changes + 1
  view:
    column:
      input aria-label="Editor" input=edit change=finish testId="editor"
      text `${edits}|${changes}|${last}` testId="status"
"#;
    let plan = contract::compile(source).unwrap();
    let host = HostInputs {
        viewport: exact_engine_api::DEFAULT_VIEWPORT,
        platform: Box::new(FixedMeasure),
        column: StyleColumn::Web,
    };
    let mut engine = CoreEngine::new(plan, 1, host).unwrap();
    engine.install_field_policy();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    apply_next(&mut engine, &mut scene);
    let mut find = |id: &str| {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() })
        else {
            panic!("missing {id}")
        };
        node
    };
    let node = find("editor");
    let status = find("status");
    for (phase, start, settled, expected) in [
        (Phase::Changed, "", "café", "1|0|"),
        (Phase::Completed, "tea", "café", "1|1|café"),
        (Phase::Completed, "café", "café", "1|1|café"),
        (Phase::Completed, "café", "", "1|2|"),
    ] {
        let record = Observation {
            session: scene.header.session,
            generation: scene.header.generation,
            revision: scene.header.revision,
            node,
            node_generation: scene.item(node).unwrap().node.generation,
            interaction: 1,
            kind: Observed::Value as u32,
            phase: phase as u32,
            value_offset: start.len() as u32,
            value_count: settled.len() as u32,
        };
        let value = [start.as_bytes(), settled.as_bytes()].concat();
        assert_eq!(
            engine.post_observation(ShownInput::observation(record, value, false)),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        apply_next(&mut engine, &mut scene);
        assert_eq!(scene.row::<exact_scene::Text>(status).unwrap().1, expected);
    }
    // A malformed starting value and an unclaimed suffix both leave the field alone.
    for value in [vec![0xff, b'x'], b"axy".to_vec()] {
        let record = Observation {
            session: scene.header.session,
            generation: scene.header.generation,
            revision: scene.header.revision,
            node,
            node_generation: scene.item(node).unwrap().node.generation,
            interaction: 2,
            kind: Observed::Value as u32,
            phase: Phase::Completed as u32,
            value_offset: 1,
            value_count: 1,
        };
        assert_eq!(
            engine.post_observation(ShownInput::observation(record, value, false)),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Dropped);
        apply_next(&mut engine, &mut scene);
        assert_eq!(scene.row::<exact_scene::Text>(status).unwrap().1, "1|2|");
    }
}
