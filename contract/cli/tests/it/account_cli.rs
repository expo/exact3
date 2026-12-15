//! Account builds through the `contract` executable: a refused build keeps the
//! output it would replace, and a target that cannot publish account work refuses
//! before writing.

use std::path::{Path, PathBuf};
use std::process::Command;

const SOURCE: &str = include_str!("../../../tests/fixtures/account/app.contract");
const MANIFEST: &str = include_str!("../../../tests/fixtures/account/app.json");

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct App(PathBuf);

impl App {
    fn new(name: &str, source: &str, manifest: Option<&str>) -> Self {
        let path = std::env::temp_dir().join(format!(
            "contract-account-cli-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("app.contract"), source).unwrap();
        if let Some(manifest) = manifest {
            std::fs::write(path.join("app.json"), manifest).unwrap();
        }
        Self(path)
    }

    fn source(&self) -> PathBuf {
        self.0.join("app.contract")
    }
}

impl Drop for App {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn refused_account_build_preserves_existing_output() {
    let source = format!("{SOURCE}\nunsupported declaration\n");
    let app = App::new("aborted-account-compile", &source, Some(MANIFEST));
    let output = app.0.join("app.plan");
    std::fs::write(&output, b"previous build").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_contract"))
        .args(["build", "--json", "-o"])
        .arg(&output)
        .arg(app.source())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    let diagnostics: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        diagnostics[0]["id"], "syntax-expected-declaration",
        "{diagnostics}"
    );
    assert_eq!(std::fs::read(output).unwrap(), b"previous build");
}

#[test]
fn explicit_web_target_refuses_account_collection_before_publication() {
    let app = App::new("web-port", SOURCE, Some(MANIFEST));
    let out = app.0.join("app.plan");
    let result = Command::new(env!("CARGO_BIN_EXE_contract"))
        .args(["build", "--target", "web", "--map", "-o"])
        .arg(&out)
        .arg(app.source())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("lower-collection-port"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!out.exists());
    assert!(!app.0.join("app.plan.map.json").exists());
}

#[test]
fn explicit_web_target_refuses_an_account_without_a_collection() {
    let source = "type Account = {\n  state: string,\n}\ncomponent App:\n  resource account = exactAccount() as shape Account\n  view:\n    text account.state\n";
    for (name, manifest) in [("web-account", Some(MANIFEST)), ("web-plain", None)] {
        let plain = "component App\n  view\n    text \"Hello\"\n";
        let app = App::new(
            name,
            if manifest.is_some() { source } else { plain },
            manifest,
        );
        let out = app.0.join("app.plan");
        let result = Command::new(env!("CARGO_BIN_EXE_contract"))
            .args(["build", "--target", "web", "-o"])
            .arg(&out)
            .arg(app.source())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        if manifest.is_none() {
            assert!(result.status.success(), "{stderr}");
            continue;
        }
        assert!(
            !result.status.success()
                && stderr.contains("account sign-in is not yet supported on the web target")
                && stderr.contains("native host"),
            "{stderr}"
        );
        assert!(!out.exists());
    }
}

/// A widget entry of an app whose manifest selects native PKCE is refused for
/// the web before its plan is written, by the app's manifest, though the
/// entry reads no account; a native target builds it.
#[test]
fn a_web_entry_build_refuses_a_pkce_manifest_before_writing() {
    let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    manifest["watch"] = serde_json::json!({ "source": "watch.contract", "component": "App" });
    let app = App::new(
        "web-entry",
        "component App\n  view\n    text \"app\"\n",
        Some(&manifest.to_string()),
    );
    std::fs::write(
        app.0.join("watch.contract"),
        "component App\n  view\n    text \"watch\"\n",
    )
    .unwrap();
    let out = app.0.join("watch.plan");
    let build = |target: &str| {
        Command::new(env!("CARGO_BIN_EXE_contract"))
            .args([
                "build", "--entry", "watch", "--target", target, "--json", "-o",
            ])
            .arg(&out)
            .arg(app.source())
            .output()
            .unwrap()
    };
    let web = build("web");
    let said: serde_json::Value = serde_json::from_slice(&web.stdout).unwrap();
    assert_eq!(web.status.code(), Some(1), "{said}");
    assert_eq!(said[0]["id"], "target-account-unsupported", "{said}");
    assert!(
        said[0]["file"]
            .as_str()
            .unwrap()
            .ends_with("watch.contract"),
        "{said}"
    );
    assert!(!out.exists());
    let ios = build("ios");
    assert!(ios.status.success(), "{ios:?}");
    assert!(out.exists());
}

#[test]
fn ios_cli_build_refuses_collections_before_publication() {
    let repo = repository();
    let temp = App::new("ios-cli-port", SOURCE, Some(MANIFEST));
    let out = temp.0.join("app.plan");
    for app in [
        "session/tests/fixtures/served-products",
        "apps/notes/fixtures/local",
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_contract"))
            .args(["build", "--target", "ios", "-o"])
            .arg(&out)
            .arg(repo.join(app).join("app.contract"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && stderr.contains("lower-collection-port"),
            "{app}: {stderr}"
        );
        assert!(!out.exists());
    }
}

#[test]
fn ios_cli_build_reports_a_bare_aria_level_as_a_lowering_warning() {
    let app = App::new(
        "ios-lowering-warning",
        "component App\n  view\n    text \"Results\" aria-level=2\n",
        None,
    );
    let out = app.0.join("app.plan");
    let result = Command::new(env!("CARGO_BIN_EXE_contract"))
        .args(["build", "--target", "ios", "-o"])
        .arg(&out)
        .arg(app.source())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{stderr}");
    assert!(stderr.contains("lower-level-without-heading"), "{stderr}");
    assert!(exact_plan::Plan::decode(&std::fs::read(out).unwrap()).is_ok());
}

/// Runs where `contract build` finds its TypeScript driver; where the build
/// refuses for want of one, the test says it did not run.
#[test]
fn typescript_build_bundles_only_app_exports() {
    let source = "type Account = {\n  state: string,\n}\ntype Outcome = {\n  ok: bool,\n}\ncomponent App:\n  resource account = exactAccount() as shape Account\n  resource own = appSource() as shape Account\n  mutation outcome as shape Outcome\n  action signIn:\n    send outcome = exactSignIn()\n  view:\n    text account.state + own.state\n";
    let app = App::new("typescript-exports", source, Some(MANIFEST));
    std::fs::write(
        app.0.join("app.ts"),
        "export const appSource = () => ({state: 'local'});\n",
    )
    .unwrap();
    for flags in [&[][..], &["--dev"][..]] {
        let built = Command::new(env!("CARGO_BIN_EXE_contract"))
            .args(["build", "-o"])
            .arg(app.0.join("app.plan"))
            .args(flags)
            .arg(app.source())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&built.stderr);
        if flags.is_empty() && stderr.contains("TypeScript native driver unavailable") {
            eprintln!("not executed: the build's TypeScript driver lookup found none: {stderr}");
            return;
        }
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let bundle: serde_json::Value =
            serde_json::from_slice(&std::fs::read(app.0.join("app.bundle.json")).unwrap()).unwrap();
        assert_eq!(bundle["exports"], serde_json::json!(["appSource"]));
    }
}
