use serde_json::json;
use std::path::Path;

#[allow(dead_code)]
#[path = "support/differential.rs"]
mod differential;

const LATE: &str = r#"source load() -> string:
  url "https://reply.example/rows"
component App:
  resource answer = load() as shape string
  view:
    column:
      text answer testId="answer"
      text `${pending(answer)}` testId="pending"
      text "/*resource.mount*/" testId="mount-marker"
"#;

const SEND: &str = r#"source write() -> string:
  url "https://reply.example/write"
  method "PATCH"
component App:
  mutation saved as shape string
  action save:
    send saved = write()
  view:
    column:
      button press=save testId="save":
        text "Save"
      text `${pending(saved)}` testId="pending"
      text `${failed(saved)}` testId="failed"
      text (match saved { case some(v) => v, case none => "" }) testId="answer"
"#;

const FLAT: &str = r#"component App
  view
    list virtualized=false listStyle="none"
      for row in [1, 2] key=row
        column
          text "Row"
"#;

const VIEWPORT: &str = r#"type Window = {
  width: number,
  height: number,
}
component App:
  resource viewport = exactViewport() as shape Window
  view:
    text `${viewport.width},${viewport.height}`
"#;

const SAVES: &str = include_str!("../../apps/web-fixture/saves/app.contract");
const EXPR: &str = include_str!("../../apps/web-fixture/expr/app.contract");
const KEYED: &str = include_str!("../../apps/web-fixture/src3-items/app.contract");
const ROUTED: &str = include_str!("route-requests/app.contract");
const REUSE: &str = include_str!("../../apps/web-fixture/requests/reuse.contract");
const GUARD: &str = "if(!r.isConnected)return 'OwnerGone';";

#[test]
fn request_mount_check_is_selected_from_the_publication() {
    let root = tempfile::tempdir().unwrap();
    for (name, source, mode, count) in [
        ("flat", FLAT, "release", 0),
        ("viewport", VIEWPORT, "development", 0),
        ("late", LATE, "release", 1),
        ("late", LATE, "development", 1),
        ("send", SEND, "release", 1),
        ("send", SEND, "development", 1),
        ("keyed", KEYED, "release", 1),
    ] {
        publish(root.path(), name, source, None, &[mode]);
        let html = std::fs::read_to_string(
            root.path()
                .join("sites")
                .join(name)
                .join(mode)
                .join("index.html"),
        )
        .unwrap();
        assert_eq!(html.matches(GUARD).count(), count, "{name}/{mode}");
        assert!(!html.contains("if(entry.resource!==undefined&&!r.isConnected)"));
    }
}

#[test]
#[ignore = "publishes both modes on the browser fixture server origin"]
fn publish_reply_mount_matrix() {
    let origin = std::env::var("EXACT_REPLY_MOUNT_ORIGIN").unwrap();
    let directory = std::env::var_os("EXACT_REPLY_MOUNT_DIR").unwrap();
    let directory = Path::new(&directory);
    for (name, source, authority, entry) in [
        ("late", LATE, "https://reply.example", None),
        ("expr", EXPR, "https://expr.example", None),
        ("saves", SAVES, "https://feed.example", None),
        ("keyed", KEYED, "https://items.example", None),
        ("send", SEND, "https://reply.example", None),
        (
            "routed",
            ROUTED,
            "https://requests.example",
            Some("/items/7?q=blue"),
        ),
        ("reuse", REUSE, "https://reuse.example", Some("/detail/one")),
    ] {
        assert!(source.contains(authority), "{name}");
        publish(
            directory,
            name,
            &source.replace(authority, &origin),
            entry,
            &["release", "development"],
        );
    }
    publish(directory, "flat", FLAT, None, &["release"]);
    publish(directory, "viewport", VIEWPORT, None, &["development"]);
}

fn publish(root: &Path, name: &str, source: &str, entry: Option<&str>, modes: &[&str]) {
    let entries = entry.map(|entry| ("web_entries", json!(["/", entry])));
    let failures: Vec<_> = differential::publish(root, name, source, entries, modes)
        .into_iter()
        .flatten()
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
