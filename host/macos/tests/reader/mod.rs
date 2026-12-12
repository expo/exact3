use super::{exercise_window, fs, workspace_root};

#[test]
#[ignore = "builds a signed macOS reader and exercises WebKit and Core layout"]
fn bundled_reader_resizes_and_blocks_scripts() {
    let out = workspace_root().join("target/macos-reader-window");
    let app = tempfile::tempdir().unwrap();
    fs::write(
        app.path().join("app.json"),
        r#"{"app":{"name":"Reader","id":"org.example.reader"}}"#,
    )
    .unwrap();
    fs::write(
        app.path().join("app.contract"),
        r#"component App:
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
"#,
    )
    .unwrap();
    fs::write(app.path().join("message.html"), r#"<style>
body { margin: 0 } p { margin: 0; height: 312px } @media(max-width: 550px) { p { height: 486px } }
</style><p><a href="about:blank#jump">Local message</a></p><script>document.body.innerHTML = 'Script ran'</script>"#).unwrap();
    let _home = exercise_window(
        app.path(),
        &out,
        "Reader",
        include_str!("../ReaderWindow.swift"),
        false,
    );
}
