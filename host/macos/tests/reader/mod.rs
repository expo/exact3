use super::{exercise_window, fs, workspace_root};

#[test]
#[ignore = "builds a signed macOS reader and exercises WebKit and Core layout"]
fn bundled_reader_resizes_and_blocks_scripts() {
    exercise_reader(false);
}

#[test]
#[ignore = "builds an AppKit mailbox and measures bundled and changing WebKit bodies"]
fn list_reader_resizes_and_blocks_scripts_on_worker() {
    exercise_reader(true);
}

fn exercise_reader(worker: bool) {
    let out = workspace_root().join(if worker {
        "target/macos-worker-reader-window"
    } else {
        "target/macos-reader-window"
    });
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.json"),
        r#"{"app":{"name":"Reader","id":"org.example.reader"}}"#,
    )
    .unwrap();
    let mut source = r#"component App:
  state showing = true
  state body = "data:text/html,%3Cstyle%3Ebody{margin:0;height:90px}%3C/style%3EShort"
  action next:
    body = "data:text/html;charset=utf-8,%3Cstyle%3Ebody{margin:0;height:218px}%3C/style%3EReply%20%E2%9C%93%3Cscript%3Edocument.body.innerText='ran'%3C/script%3E"
  action invalid:
    body = "https://example.invalid/remote"
  action reset:
    body = "data:text/html;base64,PHN0eWxlPmJvZHl7bWFyZ2luOjA7aGVpZ2h0OjYycHh9PC9zdHlsZT5SZXNldA=="
  action toggle:
    showing = !showing
  view:
    column width="100%":
      button press=toggle testId="toggle":
        text "Toggle"
      button press=next testId="next":
        text "Next"
      button press=invalid testId="invalid":
        text "Unsupported"
      button press=reset testId="reset":
        text "Reset"
      iframe src=body sandbox="" width="100%" testId="inline"
      if showing:
        iframe "/message.html" sandbox="" width="100%" testId="message"
"#.to_owned();
    if worker {
        source = source.replace(
            "  state showing",
            "  state rows = range(200)\n  state showing",
        );
        source.push_str(
            r#"      list virtualized=true width="100%" height=128 testId="rows":
        for i in rows key=`row-${i}`:
          row width="100%" height=32 testId=`row-${i}`:
            text `Message ${i}`
"#,
        );
    }
    fs::write(app.path().join("app.contract"), source).unwrap();
    fs::write(app.path().join("message.html"), r#"<style>
body { margin: 0 } p { margin: 0; height: 312px } @media(max-width: 550px) { p { height: 486px } }
</style><p><a href="about:blank#jump">Local message</a></p><script>document.body.innerHTML = 'Script ran'</script>"#).unwrap();
    let _home = exercise_window(
        app.path(),
        &out,
        "Reader",
        &include_str!("../ReaderWindow.swift").replace("expectWorker", &worker.to_string()),
        false,
    );
}
