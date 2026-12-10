use exact_engine_api::Engine;
use exact_engine_js_carrier::{start_module_app, Options};
use exact_session::{client::Client, Hosts, Started};
use std::fs;

#[test]
fn the_module_only_entry_runs_without_writer_symbols() {
    let fixture = tempfile::tempdir().unwrap();
    let app = fixture.path();
    fs::write(
        app.join("app.contract"),
        r#"component Calls
  resource label = heading() as shape string else empty()
  view
    text label testId="heading"
"#,
    )
    .unwrap();
    fs::write(
        app.join("app.ts"),
        "export function heading(): string { return 'Ready'; }",
    )
    .unwrap();
    let dir = app.join("session");
    let Started::New(handle) =
        start_module_app(&dir, app, Hosts::default(), Options::default()).unwrap()
    else {
        panic!("a new session");
    };
    let mut client = Client::connect(&dir).unwrap();
    use exact_session::api::{Answer, Op, Until};
    client.open("/").unwrap();
    let shown = client
        .call(Op::Wait {
            until: Until::Shows {
                test_id: "heading".into(),
                text: "Ready".into(),
            },
            within_ms: 5000,
            host: None,
        })
        .unwrap();
    exact_session::close(&dir).unwrap();
    handle.join();
    assert!(matches!(shown, Answer::Held(_)), "{shown:?}");

    #[cfg(debug_assertions)]
    check_linked_symbols();
}

#[test]
fn the_module_only_entry_refuses_a_collection_before_creating_the_session() {
    let fixture = tempfile::tempdir().unwrap();
    let app = fixture.path();
    fs::write(
        app.join("app.contract"),
        r#"type Note = {
  id: string,
}
collection notes: Note key id origin:
  order (id)
component Notes:
  view:
    list virtualized=true height=192 estimated-item-height=48:
      for note in notes:
        text note.id height=48
"#,
    )
    .unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"app":{"id":"test.module.only","name":"Notes"}}"#,
    )
    .unwrap();
    fs::write(app.join("app.ts"), "export {};").unwrap();
    let dir = app.join("session");
    let why = start_module_app(&dir, app, Hosts::default(), Options::default())
        .map(drop)
        .unwrap_err();
    assert!(
        why.contains("Open it with the collection host entry point"),
        "{why}"
    );
    assert!(!dir.exists());
    assert!(!exact_session::socket(&dir).exists());
}

#[cfg(debug_assertions)]
fn check_linked_symbols() {
    use std::process::Command;
    let mut nm = if cfg!(target_os = "macos") {
        let mut command = Command::new("xcrun");
        command.arg("llvm-nm");
        command
    } else {
        Command::new("nm")
    };
    let symbols = nm
        .args(["--demangle", "--defined-only"])
        .arg(std::env::current_exe().unwrap())
        .output()
        .unwrap();
    assert!(symbols.status.success(), "{:?}", symbols.stderr);
    let symbols = String::from_utf8_lossy(&symbols.stdout);
    assert!(symbols.contains("exact_engine_js_carrier::"));
    let writer_symbols = symbols
        .lines()
        .filter(|symbol| {
            symbol.contains("exact_partition_writer::")
                || symbol.contains("exact_origin_start::")
                || symbol.contains("exact_session::origin::start")
                || symbol.contains("contract::collection::ported")
                || symbol.contains("contract::collection::compile_path_ported")
        })
        .count();
    assert_eq!(writer_symbols, 0, "writer-backed symbols");
    println!("{writer_symbols} writer-backed symbols");
}
