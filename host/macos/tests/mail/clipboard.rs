use super::super::*;

// A locked display cannot activate test windows. Supply the app activity and a private board.
pub(crate) fn link_named_board(compile: &mut Command, ws: &Path, work: &Path, root: &Path) {
    let commands = include_str!("../../../../apple/clipboard/ClipboardCommands.swift");
    let adapter = "ExactClipboardSession(sessionId: session,";
    assert_eq!(commands.matches(adapter).count(), 1);
    let activity = "NSApp.isActive && window.isVisible";
    assert_eq!(commands.matches(activity).count(), 1);
    let source = root.join("ClipboardCommands.swift");
    fs::write(
        &source,
        commands
            .replace(
                adapter,
                "ExactClipboardSession(sessionId: session, pasteboardName: fixtureBoardName,",
            )
            .replace(activity, "fixtureAppActive && window.isVisible"),
    )
    .unwrap();
    compile
        .arg(source)
        .arg("-I")
        .arg(ws.join("modules/packages/clipboard/swift/include"))
        .arg("-L")
        .arg(work)
        .args(["-lExactClipboardAdapter", "-lExactModules"]);
}

#[test]
#[ignore = "writes committed actions through AppKit to a named pasteboard"]
fn committed_text_reaches_the_pasteboard() {
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.contract"),
        r#"component App:
  state value = "Before"
  state rows = range(20)
  action save:
    let next = `Saved ${value}`
    value = next
    copyText("First")
    copyText(next)
  action again:
    copyText("Again")
  view:
    column:
      button "Copy" press=save testId="copy"
      button "Repeat" press=again testId="repeat"
      text value
      list virtualized=true listStyle="none" width=200 height=100 estimated-item-height=40:
        for i in rows key=i:
          row height=40:
            text `Row ${i}`
"#,
    )
    .unwrap();
    for worker in [false, true] {
        let manifest = serde_json::json!({
            "app":{"id":"org.example.copy","name":"Copy"}, "grants":["clipboard.write"],
            "host":{"macos":{"workerEngine":worker}}
        });
        fs::write(app.path().join("app.json"), manifest.to_string()).unwrap();
        let out = workspace_root().join(format!("target/macos-clipboard-{worker}"));
        let exercise = format!(
            "private let expectsWorker = {worker}\n{}",
            include_str!("ClipboardWindow.swift")
        );
        exercise_window(app.path(), &out, "Copy", &exercise, false);
    }
}
