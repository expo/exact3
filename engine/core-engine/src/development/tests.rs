use super::*;

#[test]
fn compiled_engine_reads_screen_state_scene_and_exclusions() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    std::fs::write(
        &entry,
        r#"component App
  state count = 0
  state open = false
  action inc
    count = count + 1
    open = true
  view
    column
      text "Count: " + count.toString() testId="label"
      button "Bump" testId="bump" press=inc
      if open
        text "Opened" testId="opened"
"#,
    )
    .unwrap();
    let compiled = Compiled::new(&entry).unwrap();
    let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
    engine.open("/").unwrap();
    assert_eq!(engine.screen().unwrap(), ["Count: 0", "Bump"]);
    assert_eq!(engine.state(&["count".into()]).unwrap(), ["0"]);
    assert!(engine.declared(Declaration::Slot, "count").is_some());
    assert!(engine.declared(Declaration::Action, "inc").is_some());
    assert!(engine
        .scene()
        .iter()
        .any(|m| m.test_id.as_deref() == Some("bump")));
    let excluded = engine.excluded("opened").unwrap();
    assert_eq!(excluded.len(), 1);
    assert_eq!(excluded[0].kind, "condition");
    assert_eq!(excluded[0].now, "false");
    assert_eq!(excluded[0].reads, ["open"]);

    let Answered::Node(Some(bump)) = engine
        .sync(Question::Find {
            test_id: "bump".into(),
        })
        .unwrap()
    else {
        panic!("bump button missing");
    };
    let turn = engine.next_turn_index();
    assert_eq!(engine.post(Event::Press { node: bump }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.screen().unwrap(), ["Count: 1", "Bump", "Opened"]);
    assert_eq!(engine.state(&["count".into()]).unwrap(), ["1"]);
    let detail = engine.detail(turn).unwrap();
    assert_eq!(detail.target.as_deref(), Some("bump"));
    assert_eq!(detail.handler.as_deref(), Some("inc"));
    assert_eq!(detail.old[0].as_deref(), Some("0"));
    assert!(engine.excluded("opened").unwrap().is_empty());
}

#[test]
fn authored_tests_record_committed_clipboard_text_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    std::fs::write(
        &entry,
        r#"component App:
  state label = "First"
  action copy:
    copyText(label)
    copyText("Second")
  view:
    button "Copy" press=copy testId="copy"
"#,
    )
    .unwrap();
    let app = Compiled::new(&entry).unwrap();
    assert!(CoreEngine::compiled(&app, 1).is_err());
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"grants":["clipboard.write"]}"#,
    )
    .unwrap();
    let mut engine = CoreEngine::compiled_for_test(&app, 1, false).unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "copy".into(),
        })
        .unwrap()
    else {
        panic!("copy button missing");
    };
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let mut writes = Vec::new();
    engine.take_clipboard_writes(|text| writes.push(text.to_owned()));
    assert_eq!(writes, ["First", "Second"]);
    engine.take_clipboard_writes(|_| panic!("delivered twice"));
}
