//! Warning output and error-only CI gates.

use super::diagnostics::{diagnostics, App};
use serde_json::Value;

/// LLP 1116 D6: a warning is a diagnostic of severity `"warning"` after
/// every refusal, in the same array or on the same stream; it never fails
/// the build, and a refusal says `"severity": "error"`.
#[test]
fn warnings_follow_the_refusals_and_never_fail_the_build() {
    let app = App::new("warnings");
    let source = "type Ack = {\n  ok: bool,\n}\ncomponent App:\n  mutation wrote as shape Ack\n  action save:\n    send wrote = keep(performanceNow())\n  view:\n    button \"save\" press=save\n";
    app.write("app.contract", source);
    let warnings = diagnostics(&app.run(&["app.contract", "--json", "-o", "out.plan"]), 0);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(diagnostics(&app.run(&["app.contract", "--json", "--errors-only"]), 0).is_empty());
    assert_eq!(warnings[0]["id"], "type-performance-now-persisted");
    assert_eq!(warnings[0]["severity"], "warning");
    assert_eq!(warnings[0]["file"], "app.contract");
    assert_eq!(
        (&warnings[0]["line"], &warnings[0]["col"]),
        (&7.into(), &23.into())
    );
    assert!(app.0.join("out.plan").exists(), "a warning writes the plan");
    let human = app.run(&["app.contract"]);
    assert!(human.status.success(), "{human:?}");
    assert!(String::from_utf8_lossy(&human.stdout).contains("nodes,"));
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(
        stderr.starts_with("app.contract:7:23 warning [type-performance-now-persisted] "),
        "{stderr}"
    );
    // Beside a refusal: the refusal first, the warning after, and the
    // refusal's exit status.
    app.write(
        "app.contract",
        &source.replace("button \"save\"", "button widht=3 \"save\""),
    );
    let errors = diagnostics(&app.run(&["app.contract", "--json", "--errors-only"]), 1);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["severity"], "error");
    let both = diagnostics(&app.run(&["app.contract", "--json"]), 1);
    let ids: Vec<(&Value, &Value)> = both.iter().map(|d| (&d["severity"], &d["id"])).collect();
    assert_eq!(
        ids,
        [
            (&"error".into(), &"lower-unknown-attr".into()),
            (&"warning".into(), &"type-performance-now-persisted".into())
        ]
    );
    let human = app.run(&["app.contract"]);
    assert_eq!(human.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&human.stderr);
    // Each diagnostic, then its line and a caret under its columns.
    let lines: Vec<&str> = stderr.lines().collect();
    assert!(
        lines.len() == 6
            && lines[0].contains("[lower-unknown-attr]")
            && lines[1] == " 9 |     button widht=3 \"save\" press=save"
            && lines[2] == "   |            ^^^^^"
            && lines[3].contains(" warning [")
            && lines[4].starts_with(" 7 |     send wrote = keep(performanceNow())"),
        "{stderr}"
    );
}

#[test]
fn imports_at_the_same_coordinates_each_report_a_clock_warning() {
    let app = App::new("import-clock-warnings");
    app.write(
        "app.contract",
        r#"use Draft from "./draft.contract"
use Entry from "./entry.contract"
component App:
  view:
    column:
      Draft()
      Entry()
      Draft()
"#,
    );
    for (component, file, source) in [
        ("Draft", "draft.contract", "keep"),
        ("Entry", "entry.contract", "post"),
    ] {
        app.write(
            file,
            &format!(
                r#"type {component}Ack = {{ ok: bool }}
component {component}:
  mutation wrote as shape {component}Ack
  action save:
    send wrote = {source}(performanceNow())
  view:
    button "Save" press=save
"#
            ),
        );
    }

    let warnings = diagnostics(&app.run(&["app.contract", "--json"]), 0);
    let mut files = Vec::new();
    for w in &warnings {
        assert_eq!(w["id"], "type-performance-now-persisted");
        assert_eq!(w["line"], 5);
        assert_eq!(w["col"], 23);
        let path = std::path::Path::new(w["file"].as_str().unwrap());
        files.push(path.file_name().unwrap());
    }
    files.sort_unstable();
    assert_eq!(files, ["draft.contract", "entry.contract"]);
}
