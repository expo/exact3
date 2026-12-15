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

#[test]
fn clipboard_package_writes_share_the_committed_command_order() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    use exact_core_plan::clipboard_identity::PACKAGE_ID;
    let manifest = serde_json::json!({
        "name": "Notes", "app": {"name":"Notes","id":"org.example.notes"},
        "packages": [PACKAGE_ID], "grants": ["clipboard.write"]
    });
    std::fs::write(dir.path().join("app.json"), manifest.to_string()).unwrap();
    std::fs::write(
        &entry,
        format!(
            r#"use writeText as copy from "{PACKAGE_ID}"

component App:
  state message = "second"
  action save:
    copyText("first")
    copy(text=message)
    copyText("third")
  view:
    button "Copy" press=save testId="copy"
"#
        ),
    )
    .unwrap();
    let app = Compiled::new(&entry).unwrap();
    let links = exact_core_link::emit_uikit(app.plan(), false, false, false, false).unwrap();
    assert!(links.contains("clipboard: Some(exact_core_plan::admit_clipboard::<true>)"));
    let mut other = app.plan().clone();
    assert!(exact_core_plan::clipboard_command(&other, "writeText"));
    let row = other.modules.first_mut().unwrap();
    row.package = row.extension;
    assert!(!exact_core_plan::clipboard_command(&other, "writeText"));
    let mut engine = CoreEngine::compiled_for_test(&app, 1, false).unwrap();
    engine.open("/").unwrap();
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "copy".into(),
        })
        .unwrap()
    else {
        panic!("copy button missing")
    };
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let mut writes = Vec::new();
    engine.take_clipboard_writes(|text| writes.push(text.to_owned()));
    assert_eq!(writes, ["first", "second", "third"]);
    engine.take_clipboard_writes(|_| panic!("delivered twice"));

    let unused = std::fs::read_to_string(&entry)
        .unwrap()
        .replace(" press=save", "");
    std::fs::write(&entry, unused).unwrap();
    let dormant = Compiled::new(&entry).unwrap();
    assert!(!exact_core_plan::clipboard_writer_required(dormant.plan()));
    let links = exact_core_link::emit_uikit(dormant.plan(), false, false, false, false).unwrap();
    assert!(links.contains("clipboard: Some(exact_core_plan::admit_clipboard::<true>)"));
}
