use exact_macos::{admit_plan, build::emit_links, select::select_for_plan, MacosAppConfig};

fn frame(attrs: &str) -> exact_plan::Plan {
    contract::compile(&format!(
        "component App:\n  view:\n    iframe {attrs} width=480\n"
    ))
    .unwrap()
}

#[test]
fn bundled_reader_admission_and_selected_hooks_agree() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("message.html"), "<p>Hello</p>").unwrap();
    let plan = frame(r#""/message.html" sandbox="" testId="message""#);
    admit_plan(&plan, dir.path(), false).unwrap();
    let cfg = MacosAppConfig::defaults_for("reader");
    for release in [true, false] {
        let selected = select_for_plan(&plan, &cfg, release);
        let (header, links) = emit_links(&selected);
        assert!(header.contains("webview_sizes") && header.contains("webview_policy"));
        assert!(links.contains("ExactWebViewReader"));
        assert!(!selected.no_std);
        let hello = contract::compile("component App:\n  view:\n    text \"Hello\"\n").unwrap();
        let (header, links) = emit_links(&select_for_plan(&hello, &cfg, release));
        assert!(!header.contains("webview_"));
        assert!(!links.contains("ExactWebViewReader"));
    }
    assert!(admit_plan(&plan, dir.path(), true).is_err());
}

#[test]
fn seeded_unsupported_frames_are_refused_before_build() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("message.html"), "<p>Hello</p>").unwrap();
    for attrs in [
        r#""https://example.org" sandbox="""#,
        r#""/message.html" sandbox="allow-scripts""#,
        r#""/message.html""#,
        r#""/absent.html" sandbox="""#,
        r#""/message.html" sandbox="" apple.allowsMagnification=true"#,
        r#""/../message.html" sandbox="""#,
        r#""https://example.org" partition="work""#,
    ] {
        let failures = admit_plan(&frame(attrs), dir.path(), false).expect_err(attrs);
        assert!(failures[0].message.contains("iframe"), "{failures:?}");
    }
}

#[cfg(unix)]
#[test]
fn seeded_symlink_cannot_bundle_html_from_outside_the_app() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(root.path().join("outside.html"), "<p>Outside</p>").unwrap();
    std::os::unix::fs::symlink("../outside.html", app.join("message.html")).unwrap();
    let plan = frame(r#""/message.html" sandbox="""#);
    let errors = admit_plan(&plan, &app, false).unwrap_err();
    assert!(errors[0].message.contains("inside the app"));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "compiles and runs the WebKit navigation delegate without a window server"]
fn seeded_local_policy_is_single_use_and_drops_stale_decisions() {
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("policy");
    assert!(Command::new("xcrun")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "swiftc",
            "-swift-version",
            "6",
            "../../modules/packages/webview/swift/ExactWebView.swift",
            "tests/ReaderPolicy.swift",
            "-o"
        ])
        .arg(&bin)
        .status()
        .unwrap()
        .success());
    assert!(Command::new(bin).status().unwrap().success());
}

#[test]
fn seeded_reader_cannot_load_a_document_from_another_plan_generation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("message.html"), "<p>Initial</p>").unwrap();
    std::fs::write(dir.path().join("delivery.json"), "{}").unwrap();
    let errors =
        admit_plan(&frame(r#""/message.html" sandbox="""#), dir.path(), false).unwrap_err();
    assert!(errors[0].message.contains("delivery.json"));
}

#[test]
fn seeded_reactive_reader_admits_data_but_never_grants_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let app = r#"component App:
  state message = "data:text/html,%3Cp%3EHello%3C%2Fp%3E"
  view:
    iframe src=message sandbox="" width=480 testId="message"
"#;
    let plan = contract::compile(app).unwrap();
    admit_plan(&plan, dir.path(), false).unwrap();
    let inline = frame(r#""data:text/html;charset=UTF-8;base64,SGVsbG8=" sandbox="""#);
    admit_plan(&inline, dir.path(), false).unwrap();
    for bad in [
        r#"sandbox="""#,
        r#""data:text/plain,Hello" sandbox="""#,
        r#""data:text/html,Hello" sandbox="allow-scripts""#,
    ] {
        assert!(admit_plan(&frame(bad), dir.path(), false).is_err(), "{bad}");
    }
    let unsafe_plan =
        contract::compile(&app.replace("sandbox=\"\"", "sandbox=\"allow-scripts\"")).unwrap();
    assert!(admit_plan(&unsafe_plan, dir.path(), false).is_err());
}
