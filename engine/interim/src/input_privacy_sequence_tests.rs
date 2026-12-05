use super::*;

const TOGGLE: &str = r#"component App
  state saved = "old"
  state concealed = false
  action save(value: string)
    saved = value
  action toggle
    concealed = !concealed
  view
    column
      input type=(concealed ? "password" : "text") value=saved input=save keydown=save testId="editor" aria-label="Editor"
      button "Toggle" press=toggle testId="toggle"
"#;

const RETIRE: &str = r#"component App
  state present = true
  state saved = "old"
  action save(value: string)
    saved = value
  action remove
    present = false
  view
    column
      if present
        input type="password" value=saved input=save testId="editor" aria-label="Editor"
      button "Remove" press=remove testId="remove"
"#;

fn ordinary(source: &str) -> Interim {
    let plan = contract::compile(source).unwrap().encode();
    let mut engine =
        Interim::from_plan(&plan, TARGET, Box::new(Fixed), DEFAULT_VIEWPORT, Links::ALL).unwrap();
    engine.open("/").unwrap();
    publish_ordinary(&mut engine);
    engine
}

fn captured(source: &str) -> Captured {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    let mut engine = Captured::from_captured_app(&path, TARGET).unwrap();
    engine.install_field_policy();
    engine.install_key_receiver();
    engine.open("/").unwrap();
    publish(&mut engine);
    engine
}

fn publish_ordinary(engine: &mut Interim) {
    let h = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
}

fn node(engine: &mut impl Engine, test_id: &str) -> Node {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("missing {test_id}");
    };
    node
}

fn press(engine: &mut impl Engine, node: Node) -> Verdict {
    engine.post(Event::Press { node })
}

fn text(node: Node, value: &str) -> Event {
    Event::Text {
        node,
        text: value.into(),
    }
}

fn retired_ordinary() -> (Interim, Target) {
    let mut engine = ordinary(RETIRE);
    let editor = node(&mut engine, "editor");
    let remove = node(&mut engine, "remove");
    let snapshot = engine.scene.snapshot();
    let target = Target::new(
        snapshot.header.revision,
        editor,
        snapshot.item(editor).unwrap().node.generation,
    );
    assert_eq!(press(&mut engine, remove), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    publish_ordinary(&mut engine);
    assert!(engine.scene.snapshot().item(editor).is_none());
    (engine, target)
}

fn assert_retired_observation(engine: &mut impl Engine, dropped: Event) {
    assert_eq!(engine.post(dropped), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Dropped);
    let turn = engine.turns(0).pop().unwrap();
    let Cause::Event(Event::Observed { record, value }) = turn.cause else {
        panic!("a retired observation records its kind");
    };
    assert_eq!(
        (value, record.value_offset, record.value_count),
        (vec![], 0, 0)
    );
    assert!(turn.writes.is_empty());
}

#[test]
fn retired_observations_without_receivers() {
    let (mut engine, target) = retired_ordinary();
    for (kind, phase) in [
        (Observed::Value, Phase::Completed),
        (Observed::Composition, Phase::Completed),
        (Observed::Composition, Phase::Cancelled),
    ] {
        assert_retired_observation(&mut engine, raw_observation(target, kind, phase));
    }
    assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"old\""]);
}

#[cfg(exact_canvas_draw)]
#[test]
fn retired_canvas_observation_against_a_stale_outer_revision() {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    let source = format!("{RETIRE}      canvas surface=tile width=40 height=40\n");
    std::fs::write(&path, source).unwrap();
    let compiled = build::Compiled::new(&path).unwrap();
    let core = Calling::<Declared>(Interim::compiled_with_source(&compiled, TARGET).unwrap());
    let mut canvas = Drawing::new(core, DrawSession::new(TARGET).advance(), &["tile"], 1.).unwrap();
    canvas.open("/").unwrap();
    let first = canvas.take_canvas_revision().unwrap().unwrap();
    assert_eq!(
        canvas.acknowledge_canvas(&first.acknowledgement),
        Verdict::Accepted
    );
    let editor = node(&mut canvas, "editor");
    let remove = node(&mut canvas, "remove");
    let shown_node = first.scene.nodes.iter().find(|n| n.node == editor).unwrap();
    let target = Target::new(first.scene.header.revision, editor, shown_node.generation);
    assert_eq!(press(&mut canvas, remove), Verdict::Queued);
    assert_eq!(canvas.run(), Verdict::Accepted);
    let current = canvas.take_canvas_revision().unwrap().unwrap();
    assert_eq!(
        canvas.acknowledge_canvas(&current.acknowledgement),
        Verdict::Accepted
    );
    assert!(current.scene.header.revision > target.revision);
    for (kind, phase) in [
        (Observed::Value, Phase::Completed),
        (Observed::Composition, Phase::Completed),
        (Observed::Composition, Phase::Cancelled),
    ] {
        let mut record = observation(target, kind, phase);
        record.generation = first.scene.header.generation;
        assert_retired_observation(
            &mut canvas,
            Event::Observed {
                record,
                value: SECRET.as_bytes().to_vec(),
            },
        );
    }
    assert_eq!(canvas.state(&["saved".into()]).unwrap(), ["\"old\""]);
}

#[test]
fn unpublished_conceal_at_posting() {
    for key_input in [false, true] {
        let mut engine = captured(TOGGLE);
        let editor = find_target(&mut engine, "editor");
        let toggle = node(&mut engine, "toggle");
        let shown = engine.shown_identity();
        assert_eq!(press(&mut engine, toggle), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.state(&["concealed".into()]).unwrap(), ["true"]);
        assert_eq!(press(&mut engine, toggle), Verdict::Queued);
        let input = if key_input {
            ShownInput::key(editor, format!("{SECRET}\nKeyA\nfalse\nfalse"), false)
        } else {
            ShownInput::text(editor.node, SECRET.into(), false)
        };
        assert_eq!(
            engine.post_shown(shown, editor.revision, editor.generation, input),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        assert_eq!(engine.run(), Verdict::Accepted);
        let turn = engine.turns(0).pop().unwrap();
        assert_eq!(turn.writes[0].value, format!("\"{SECRET}\""));
        assert_eq!(
            serde_json::to_string(&turn.cause).unwrap().contains(SECRET),
            !key_input
        );
    }
}

#[test]
fn bare_text_for_a_retired_field() {
    let (mut engine, target) = retired_ordinary();
    assert_eq!(engine.post(text(target.node, SECRET)), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::CommitRefused);
    assert_eq!(
        engine.turns(0).pop().unwrap().cause,
        Cause::Event(text(target.node, SECRET))
    );
    assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"old\""]);
}

#[test]
fn legacy_deque_before_dispatch() {
    let (mut engine, _, editor) = subject(Input::Text, 0);
    engine.posted().push_back(text(editor.node, SECRET));
    assert_eq!(engine.posted()[0], text(editor.node, SECRET));
    assert_eq!(engine.run(), Verdict::Accepted);
    let turn = engine.turns(0).pop().unwrap();
    assert!(!serde_json::to_string(&turn).unwrap().contains(SECRET));
}

#[test]
fn plain_observation_with_a_shared_buffer() {
    let source = r#"component App
  state saved = "old"
  action save(value: string)
    saved = value
  view
    column
      input type="password" input=save testId="secure" aria-label="Secure"
      input type="text" value=saved input=save testId="editor" aria-label="Editor"
"#;
    let mut engine = captured(source);
    let field = find_target(&mut engine, "editor");
    let mut record = observation(field, Observed::Value, Phase::Completed);
    record.value_offset = 3;
    record.value_count = 2;
    let value = format!("{SECRET}ok").into_bytes();
    assert_eq!(
        engine.post_observation(ShownInput::observation(record, value.clone(), false)),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"ok\""]);
    assert_eq!(
        engine.turns(0).pop().unwrap().cause,
        Cause::Event(Event::Observed { record, value })
    );
}

#[test]
fn public_record_after_private_edit() {
    let (mut engine, shown, editor) = subject(Input::Text, 0);
    assert_eq!(
        engine.post_shown(
            shown,
            editor.revision,
            editor.generation,
            ShownInput::text(editor.node, SECRET.into(), true),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let private = engine.turns(0).pop().unwrap();
    assert!(!serde_json::to_string(&private).unwrap().contains(SECRET));
    let reveal = node(&mut engine, "reveal");
    assert_eq!(press(&mut engine, reveal), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    publish(&mut engine);
    assert_eq!(engine.post(text(editor.node, "public")), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let public = engine.turns(0).pop().unwrap();
    assert_eq!(public.writes[0].value, "\"public\"");
    assert_eq!(
        engine.detail(public.index).unwrap().old,
        [Some(format!("\"{SECRET}\""))]
    );
}

#[test]
fn submit_after_private_edit() {
    let mut engine = captured(
        r#"component App
  state draft = "old"
  state saved = "old"
  action edit(value: string)
    draft = value
  action submit
    saved = draft
  view
    input type="password" value=draft input=edit submit=submit testId="editor" aria-label="Editor"
"#,
    );
    engine.install_field_submit();
    let editor = find_target(&mut engine, "editor");
    let shown = engine.shown_identity();
    assert_eq!(
        engine.post_shown(
            shown,
            editor.revision,
            editor.generation,
            ShownInput::text(editor.node, SECRET.into(), true),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert!(!serde_json::to_string(&engine.turns(0).pop().unwrap())
        .unwrap()
        .contains(SECRET));
    publish(&mut engine);
    let target = find_target(&mut engine, "editor");
    assert_eq!(
        engine.post_shown(
            shown,
            target.revision,
            target.generation,
            Event::Submit { target },
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let turn = engine.turns(0).pop().unwrap();
    assert_eq!(turn.writes[0].value, format!("\"{SECRET}\""));
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{SECRET}\"")]
    );
}

#[test]
fn private_record_url() {
    let mut engine = captured(
        r#"routes nav
  home "/"
    item "/items/:id"
component App
  state saved = "old"
  action save(value: string)
    saved = value
    nav = push(nav, path("item", value))
  view
    input type="password" value=saved input=save testId="editor" aria-label="Editor"
"#,
    );
    let editor = find_target(&mut engine, "editor");
    let shown = engine.shown_identity();
    assert_eq!(
        engine.post_shown(
            shown,
            editor.revision,
            editor.generation,
            ShownInput::text(editor.node, SECRET.into(), true),
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let turn = engine.turns(0).pop().unwrap();
    assert_eq!(engine.url(), format!("/items/{SECRET}"));
    assert_eq!(turn.url, engine.url());
    assert!(!serde_json::to_string(&turn.cause).unwrap().contains(SECRET));
    assert!(turn
        .writes
        .iter()
        .all(|write| !write.value.contains(SECRET)));
}

#[test]
fn read_only_legacy_borrow() {
    let source = r#"routes nav
  home "/"
    secure "/secure"
component App
  state saved = "old"
  action save(value: string)
    saved = value
  view
    input type=(top(nav).name == "secure" ? "password" : "text") value=saved input=save testId="editor" aria-label="Editor"
"#;
    #[derive(Clone, Copy, Debug)]
    enum Edit {
        Read,
        Insert,
        Replace,
    }
    for retained in [1, 8] {
        for edit in [Edit::Read, Edit::Insert, Edit::Replace] {
            let mut engine = captured(source);
            let field = find_target(&mut engine, "editor");
            let mut expected = VecDeque::new();
            for index in 0..retained {
                let value = format!("public{index}");
                assert_eq!(engine.post(text(field.node, &value)), Verdict::Queued);
                expected.push_back((value, false));
            }
            engine.open("/secure").unwrap();
            publish(&mut engine);
            let prior_reads = engine.input_slots.capture_reads;
            let started = Instant::now();
            match edit {
                Edit::Read => assert_eq!(engine.posted().len(), retained),
                Edit::Insert => {
                    engine.posted().push_front(text(field.node, SECRET));
                    expected.push_front((SECRET.into(), true));
                }
                Edit::Replace => {
                    engine.posted()[0] = text(field.node, SECRET);
                    expected[0] = (SECRET.into(), true);
                }
            }
            engine.open("/").unwrap();
            publish(&mut engine);
            let reads = engine.input_slots.capture_reads;
            let classified = usize::from(!matches!(edit, Edit::Read));
            assert_eq!(
                reads,
                [
                    prior_reads[0] + classified,
                    prior_reads[1] + classified,
                    prior_reads[2]
                ]
            );
            let [borrow_visits, sync_visits] = engine
                .input_slots
                .legacy_edit_visits
                .each_ref()
                .map(std::cell::Cell::get);
            let after = expected.len();
            assert_eq!(borrow_visits, retained);
            assert!(sync_visits <= after + classified * (retained + after));
            eprintln!(
                "{retained} queued, {edit:?}, {borrow_visits}/{sync_visits} visits, {classified} posting classifications, {:?}",
                started.elapsed()
            );
            for (value, private) in expected {
                assert_eq!(engine.run(), Verdict::Accepted);
                assert_eq!(
                    engine.state(&["saved".into()]).unwrap(),
                    [format!("\"{value}\"")]
                );
                let turn = engine.turns(0).pop().unwrap();
                let recorded = if private { "" } else { &value };
                assert_eq!(turn.cause, Cause::Event(text(field.node, recorded)));
                let write = if private { "•••" } else { &value };
                assert_eq!(turn.writes[0].value, format!("\"{write}\""));
            }
            assert!(engine.posted_is_empty());
        }
    }
}

#[test]
#[ignore = "the recorded cause needs an explicit private-input marker"]
fn replay_of_a_masked_cause() {
    let mut engine = captured(TOGGLE);
    let editor = node(&mut engine, "editor");
    let toggle = node(&mut engine, "toggle");
    assert_eq!(press(&mut engine, toggle), Verdict::Queued);
    assert_eq!(engine.post(text(editor, SECRET)), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{SECRET}\"")]
    );
    let turn = engine.turns(0).pop().unwrap();
    let Cause::Event(ref event) = turn.cause else {
        panic!("recorded text")
    };
    assert_eq!(event, &text(editor, ""));

    let mut replay = captured(TOGGLE);
    let replay_toggle = node(&mut replay, "toggle");
    assert_eq!(press(&mut replay, replay_toggle), Verdict::Queued);
    assert_eq!(replay.run(), Verdict::Accepted);
    let before = replay.turns(0);
    let verdict = replay.replay_journal_event(event.clone(), turn.arrival, false);
    if verdict == Verdict::Accepted {
        assert_eq!(replay.state(&["saved".into()]).unwrap(), ["\"\""]);
        assert_eq!(replay.turns(0).pop().unwrap(), turn);
    }
    assert_eq!(verdict, Verdict::AppRefused);
    assert_eq!(replay.state(&["saved".into()]).unwrap(), ["\"old\""]);
    assert_eq!(replay.turns(0), before);
}

#[test]
fn c_wrappers_use_their_own_posting_door() {
    let (mut engine, shown, editor) = subject(Input::Text, 0);
    let value = || {
        ShownInput::observation(
            observation(editor, Observed::Value, Phase::Completed),
            SECRET.as_bytes().to_vec(),
            true,
        )
    };
    let before = engine.turns(0);
    assert_eq!(
        engine.post_shown(shown, editor.revision, editor.generation, value()),
        Verdict::AppRefused
    );
    assert_eq!(
        engine.post_observation(ShownInput::text(editor.node, SECRET.into(), true)),
        Verdict::AppRefused
    );
    assert_eq!(
        engine.post_observation(ShownInput::key(editor, SECRET.into(), true)),
        Verdict::AppRefused
    );
    assert!(engine.posted_is_empty());
    assert_eq!(engine.turns(0), before);
    assert_eq!(engine.post_observation(value()), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(
        engine.state(&["saved".into()]).unwrap(),
        [format!("\"{SECRET}\"")]
    );
}

#[test]
fn d_plain_keys_do_not_read_the_live_field_type() {
    for retained in [8, 64] {
        let mut engine = captured(&format!(
            r#"component App
  state saved = "old"
  action save(value: string)
    saved = value
  view
    column
      input type="text" value=saved keydown=save testId="editor" aria-label="Editor"
      for row in range({retained}) key=row
        text `${{row}}`
"#,
        ));
        let editor = find_target(&mut engine, "editor");
        let shown = engine.shown_identity();
        let started = Instant::now();
        assert_eq!(
            engine.post_shown(
                shown,
                editor.revision,
                editor.generation,
                ShownInput::key(editor, "a\nKeyA\nfalse\nfalse".into(), false),
            ),
            Verdict::Queued
        );
        assert_eq!(engine.run(), Verdict::Accepted);
        let reads = engine.input_slots.capture_reads;
        eprintln!(
            "{retained} retained rows, posting node/hint and delivery node reads {reads:?}, {:?}",
            started.elapsed()
        );
        assert_eq!(reads, [1, 1, 0]);
        assert_eq!(engine.state(&["saved".into()]).unwrap(), ["\"a\""]);
        let turn = engine.turns(0).pop().unwrap();
        assert_eq!(turn.writes[0].value, "\"a\"");
    }
}

#[test]
fn d_fieldless_ordinary_queue_never_reads_stamp_entries() {
    for retained in [8, 64] {
        let mut engine = ordinary(&format!(
            r#"component App
  state count = 0
  action add
    count = count + 1
  view
    column
      button "Add" press=add testId="add"
      for row in range({retained}) key=row
        text `${{row}}`
"#,
        ));
        let add = node(&mut engine, "add");
        assert!(engine.take_posted().unwrap().is_empty());
        engine.input_slots.stamp_count_reads.set(0);
        let started = Instant::now();
        assert_eq!(press(&mut engine, add), Verdict::Queued);
        assert_eq!(engine.posted().len(), 1);
        assert_eq!(engine.run(), Verdict::Accepted);
        let reads = engine.input_slots.stamp_count_reads.get();
        eprintln!(
            "{retained} retained rows, ordinary queue stamp-entry reads {reads}, {:?}",
            started.elapsed()
        );
        assert_eq!(reads, 0);
        assert_eq!(engine.state(&["count".into()]).unwrap(), ["1"]);
        assert!(engine.posted_is_empty());
    }
}
