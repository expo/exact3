//! Mac desktop opt-ins, LLP 1115.002.
use exact_macos::{plist::render_info_plist, MacosAppConfig};
use serde_json::{json, Value};

fn config(workspace: Value) -> Result<MacosAppConfig, String> {
    MacosAppConfig::parse_json(
        &json!({"host":{"macos":{"workspace":workspace}}}).to_string(),
        "sample",
    )
}

fn workspace() -> Value {
    json!({
      "panes": ["source", "items", "detail"],
      "dividers": ["source-width", "items-width"],
      "documentField": "body",
      "documentTitle": "title",
      "rows": "rows"
    })
}

#[test]
fn seeded_workspace_requires_one_unique_binding_per_divider() {
    for (key, bad) in [
        ("dividers", json!(["only"])),
        ("panes", json!(["source", "source", "detail"])),
        ("rows", json!("body")),
        ("documentTitle", json!(" ")),
        ("documentField", json!(false)),
        ("unknown", json!(1)),
    ] {
        let mut input = workspace();
        input[key] = bad;
        assert!(config(input).is_err(), "accepted malformed {key}");
    }
}

#[test]
fn only_workspace_apps_declare_the_document_class() {
    let standard = render_info_plist(&MacosAppConfig::defaults_for("hello")).unwrap();
    assert!(!standard.contains("CFBundleDocumentTypes"));
    assert!(!standard.contains("ExactWorkspace"));
    let mut input = workspace();
    input["documentTitle"] = json!("file&title");
    let desktop = render_info_plist(&config(input).unwrap()).unwrap();
    assert!(desktop.contains("ExactTextDocument"));
    assert!(desktop.contains("file&amp;title"));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "executes the native Swift rules without a window server"]
fn seeded_workspace_native_rules() {
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("rules");
    let status = Command::new("xcrun")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "swiftc",
            "swift/WorkspaceRules.swift",
            "tests/WorkspaceRulesTests.swift",
            "-o",
        ])
        .arg(&bin)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(Command::new(&bin).status().unwrap().success());
}

#[test]
fn seeded_workspace_requires_mounted_control_kinds() {
    let plan = contract::compile(r#"
component App:
  state primary = 216
  state secondary = 280
  state body = ""
  state title = ""
  view:
    row:
      box(testId="source"):
        input(type="range", min=128, max=420, bind=primary, aria-label="primary", testId="source-width")
        input(type="range", min=160, max=520, bind=secondary, aria-label="secondary", testId="items-width")
      box(testId="items"):
        scroll(testId="rows", height=180):
          text "Empty"
      box(testId="detail"):
        input(testId="title", bind=title, aria-label="title")
        textarea(testId="body", bind=body, aria-label="body")
"#).unwrap();
    config(workspace())
        .unwrap()
        .validate_workspace(&plan)
        .unwrap();
    for (a, b) in [
        ("/dividers/0", "/panes/0"),
        ("/rows", "/documentField"),
        ("/documentTitle", "/panes/2"),
    ] {
        let mut wrong = workspace();
        let first = wrong.pointer(a).unwrap().clone();
        let second = wrong.pointer(b).unwrap().clone();
        *wrong.pointer_mut(a).unwrap() = second;
        *wrong.pointer_mut(b).unwrap() = first;
        assert!(
            config(wrong).unwrap().validate_workspace(&plan).is_err(),
            "accepted swapped {a} and {b}"
        );
    }
    let mut missing = workspace();
    missing["rows"] = json!("absent");
    assert!(config(missing).unwrap().validate_workspace(&plan).is_err());
}
