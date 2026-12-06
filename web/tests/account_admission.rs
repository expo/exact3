use exact_static_web::{build, Build};

const WEB_MANIFEST: &str = r#"{"name":"Test","app":{"id":"exact.test","name":"Test"}}"#;
const AUTH_MANIFEST: &str = include_str!("../../contract/tests/fixtures/account/app.json");
const ACCOUNT: &str = "shape Account\n  state: string\ncomponent App\n  resource account = exactAccount() as shape Account\n  view\n    text account.state\n";

fn refuses_account(source: &str, manifest: &str, construct: &str) {
    for development in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path();
        let out = app.join("site");
        std::fs::write(app.join("app.contract"), source).unwrap();
        std::fs::write(app.join("app.json"), manifest).unwrap();
        let result = build(&Build {
            app: app.into(),
            out: out.clone(),
            development,
            fragment: None,
        });
        assert_eq!(
            result.findings.len(),
            1,
            "{construct}: {:?}",
            result.findings
        );
        let diagnostic = &result.findings[0];
        assert!(
            diagnostic.message.contains(construct)
                && diagnostic.message.contains("account sign-in"),
            "{diagnostic:?}"
        );
        assert!(
            format!("{diagnostic:?}").contains("native host"),
            "{diagnostic:?}"
        );
        // The native remedy is not the web's.
        assert!(
            !diagnostic.message.contains("Add an `auth` block"),
            "{diagnostic:?}"
        );
        assert!(!out.exists());
    }
}

#[test]
fn web_refuses_auth_manifest_and_exact_account_by_name() {
    refuses_account(
        "component App\n  view\n    text \"Hello\"\n",
        AUTH_MANIFEST,
        "auth",
    );
    refuses_account(ACCOUNT, WEB_MANIFEST, "exactAccount");
}

#[test]
fn web_refuses_exact_account_with_an_extra_resource() {
    let before_view = "  view\n";
    assert_eq!(ACCOUNT.matches(before_view).count(), 1);
    let account = ACCOUNT.replacen(
        before_view,
        "  resource extra = appSource() as shape Account\n  view\n",
        1,
    );
    refuses_account(&account, WEB_MANIFEST, "exactAccount");
}

#[test]
fn web_admits_the_page_without_the_account_resource_and_with_legacy_scope() {
    let source = ACCOUNT
        .replace("  resource account = exactAccount() as shape Account\n", "")
        .replace("text account.state", "text \"Hello\"");
    let mut scoped: serde_json::Value = serde_json::from_str(WEB_MANIFEST).unwrap();
    scoped["auth"] = serde_json::json!({"scope": "atproto"});
    for manifest in [WEB_MANIFEST.to_string(), scoped.to_string()] {
        for development in [true, false] {
            let temp = tempfile::tempdir().unwrap();
            let app = temp.path();
            let out = app.join("site");
            std::fs::write(app.join("app.contract"), &source).unwrap();
            std::fs::write(app.join("app.json"), &manifest).unwrap();
            let result = build(&Build {
                app: app.into(),
                out: out.clone(),
                development,
                fragment: None,
            });
            assert!(result.findings.is_empty(), "{:?}", result.findings);
            assert!(std::fs::read_to_string(out.join("index.html"))
                .unwrap()
                .contains(">Hello<"));
        }
    }
}

#[test]
fn web_refusal_preserves_the_previous_publication() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path();
    let out = app.join("site");
    let plain = "component App\n  view\n    text \"auth and exactAccount\"\n";
    std::fs::write(app.join("app.contract"), plain).unwrap();
    let manifest = app.join("app.json");
    std::fs::write(
        &manifest,
        r#"{"name":"Test","app":{"id":"exact.test","name":"Test"}}"#,
    )
    .unwrap();
    let build = || {
        build(&Build {
            app: app.into(),
            out: out.clone(),
            development: false,
            fragment: None,
        })
    };
    let outcome = build();
    assert!(outcome.findings.is_empty(), "{:?}", outcome.findings);
    let index = out.join("index.html");
    let saved = std::fs::read(&index).unwrap();
    std::fs::write(
        &manifest,
        include_str!("../../contract/tests/fixtures/account/app.json"),
    )
    .unwrap();
    let refusal = build();
    assert_eq!(refusal.findings.len(), 1);
    assert_eq!(refusal.findings[0].id, "web.static-required");
    assert!(
        refusal.findings[0].range.is_none(),
        "{:?}",
        refusal.findings[0]
    );
    assert!(refusal.findings[0].message.contains("`auth`"));
    assert_eq!(std::fs::read(index).unwrap(), saved);
}
