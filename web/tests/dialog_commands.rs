use exact_static_web::{build, Build};
#[test]
#[ignore = "hourly: modal commands publish through the transaction boundary"]
fn modal_commands_publish_through_the_transaction_boundary() {
    let app =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/dialog-command");
    let temp = tempfile::tempdir().unwrap();
    let result = build(&Build {
        app,
        out: temp.path().join("site"),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    if let Some(path) = std::env::var_os("EXACT_COMMANDS_PAGE") {
        std::fs::write(path, html).unwrap();
    }
}

#[test]
fn a_refused_modal_command_names_the_called_actions_file() {
    let temp = tempfile::tempdir().unwrap();
    // The publisher refuses sources outside the app's canonical directory.
    let root = temp.path().canonicalize().unwrap();
    let app = root.join("dialog-call");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        include_str!("../../apps/hello/app.json")
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    std::fs::write(
        app.join("app.contract"),
        "use Pane from \"./pane.contract\"\ncomponent App\n  view\n    Pane()\n",
    )
    .unwrap();
    std::fs::write(
        app.join("pane.contract"),
        r#"component Pane
  members "./reveal.contract"
  state target = "confirm"
  action confirm
    reveal()
    showModal("confirm")
  view
    column
      button "Open" press=confirm
      dialog id="confirm"
        text "Confirmation"
"#,
    )
    .unwrap();
    let callee = "members Pane\n  action reveal\n    showModal(target)\n";
    std::fs::write(app.join("reveal.contract"), callee).unwrap();

    let start = callee.find("showModal").unwrap();
    let range = exact_diag::Range::in_text(
        "dialog-call/reveal.contract",
        callee,
        start,
        start + "showModal".len(),
    );
    for development in [false, true] {
        let out = root.join(if development { "dev" } else { "release" });
        let result = build(&Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(result.exit_code, 1, "{:?}", result.findings);
        assert!(!out.exists());
        let [finding] = result.findings.as_slice() else {
            panic!("one refused call: {:?}", result.findings);
        };
        assert_eq!(finding.id, "web.static-required");
        assert!(finding.message.contains("needs a constant target id"));
        assert_eq!(
            finding.range.as_ref(),
            Some(&range),
            "the refusal must name the inlined call in its own file"
        );
    }
}
