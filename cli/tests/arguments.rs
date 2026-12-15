//! Named arguments that take values: a declared option is never read as a value, and an
//! integer outside its row's range is refused by name. `exact` also holds the resident
//! session mode started in a separate process.
use serde_json::Value;
use std::process::Command;

fn exact(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(args)
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

/// The first finding's id and message.
fn refused(args: &[&str]) -> (String, String) {
    let e = exact(args);
    let first = &e["findings"][0];
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    (text(&first["id"]), text(&first["message"]))
}

#[test]
fn a_value_bearing_argument_refuses_a_declared_option_as_its_value() {
    let missing = "cli.missing-argument".to_string();
    for option in ["--json", "--strict", "-h", "--text"] {
        let (id, message) = refused(&["type", "title", "--text", option, "--json"]);
        let named = format!("`--text` needs a value; `{option}` is an option");
        assert_eq!((&id, &message), (&missing, &named), "{option}");
    }
    let inline = refused(&["type", "title", "--text=--json", "--json"]);
    assert_eq!(
        inline.0,
        if cfg!(unix) {
            "session.no-app"
        } else {
            "cli.host-unsupported"
        },
        "an inline value is the value: {inline:?}"
    );
}

#[test]
fn an_integer_outside_its_range_is_refused_by_name() {
    let malformed = "cli.argument-malformed".to_string();
    let cases: &[(&[&str], &str)] = &[
        (
            &["wait", "list", "--shows", "Ideas", "--within", "-1"],
            "`--within` takes an integer from 0 to 86400000, not `-1`",
        ),
        (
            &["answer", "1", "--failed", "x", "--status", "70000"],
            "`--status` takes an integer from 100 to 599, not `70000`",
        ),
        (
            &["wait", "--settled", "-2", "--within", "10"],
            "`--settled` takes an integer from 0 to 9223372036854775807, not `-2`",
        ),
    ];
    for (args, message) in cases {
        let mut args = args.to_vec();
        args.push("--json");
        assert_eq!(refused(&args), (malformed.clone(), message.to_string()));
    }
}

#[test]
fn release_verbs_report_an_unknown_profile_as_usage() {
    for args in [
        &["build", "android", "--profile", "Preview", "--json"][..],
        &["push", "--profile", "Preview", "--json"],
    ] {
        let envelope = exact(args);
        assert_eq!(envelope["verdict"], "usage", "{envelope}");
        let finding = &envelope["findings"][0];
        assert_eq!(finding["id"], "cli.argument-malformed");
        assert_eq!(finding["actual"], "Preview");
        assert!(finding["message"].as_str().unwrap().contains("app-store"));
    }
}

#[test]
#[cfg(unix)]
fn exact_holds_the_session_mode() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_exact"))
        .arg("--session")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "usage: exact --session <app> <dir>"
    );
}

fn installed(args: &[impl AsRef<std::ffi::OsStr>]) -> (i32, Value) {
    let tmp = tempfile::tempdir().unwrap();
    let core = tmp.path().join("core");
    std::fs::create_dir(&core).unwrap();
    let bin = format!("bin/exact{}", std::env::consts::EXE_SUFFIX);
    let manifest = serde_json::json!({"version":2,"commit":"a".repeat(40),"target":exact_toolchain::TARGET,"component":"core","files":{bin:{"sha256":"a".repeat(64),"bytes":1,"executable":true}},"parts":{}});
    std::fs::write(core.join("manifest.json"), manifest.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_exact"))
        .args(args)
        .arg("--json")
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello"))
        .env("EXACT_TOOLCHAIN_ROOT", &core)
        .env("CHROME", tmp.path().join("missing-browser"))
        .env("EXACT_TOOLCHAIN_ORIGIN", "origin must never be contacted")
        .output()
        .unwrap();
    let envelope = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    (output.status.code().unwrap(), envelope)
}

#[test]
fn an_installed_web_build_plan_needs_no_browser() {
    let (code, plan) = installed(&["build", "web", "--plan"]);
    assert_eq!(code, 0, "{plan}");
    assert_eq!(plan["artifacts"], serde_json::json!([]));
}

#[test]
fn an_installed_browser_open_refuses_absence_in_its_envelope_before_fetch() {
    let (code, envelope) = installed(&["open", "web", "/"]);
    assert_eq!(code, 2);
    let finding = &envelope["findings"][0];
    assert_eq!(finding["id"], "cli.host-unsupported");
    let missing = if cfg!(unix) {
        "CHROME"
    } else {
        "Unix app session"
    };
    assert!(finding["message"].as_str().unwrap().contains(missing));
}

#[test]
#[cfg(unix)]
fn installed_preflight_refuses_non_utf8_before_selecting_parts() {
    use std::os::unix::ffi::OsStringExt;
    let path = std::ffi::OsString::from_vec(vec![b'/', 255]);
    let (_, envelope) = installed(&["open".into(), "web".into(), path]);
    assert_eq!(envelope["findings"][0]["id"], "cli.argument-encoding");
}

#[test]
#[cfg(unix)]
fn renamed_executable_starts_and_verifies_sessions_without_an_alias() {
    use std::io::BufRead;
    use std::process::{Child, Stdio};
    struct Resident(Child, std::path::PathBuf);
    impl Drop for Resident {
        fn drop(&mut self) {
            let _ = exact_session::close(&self.1);
            let _ = self.0.wait();
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    exact_session::copy_app(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello"),
        &app,
    )
    .unwrap();
    let binary = tmp.path().join("combined-tool");
    std::fs::copy(env!("CARGO_BIN_EXE_exact"), &binary).unwrap();
    let verified = Command::new(&binary)
        .args(["verify", "--json"])
        .current_dir(&app)
        .env_remove("EXACT_TOOLCHAIN_ROOT")
        .output()
        .unwrap();
    let closed = Command::new(&binary)
        .arg("close")
        .current_dir(&app)
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stdout)
    );
    assert!(closed.status.success());
    assert!(!tmp.path().join("exact-session").exists());
    let dir = exact_session::default_dir(&app).unwrap();
    let child = Command::new(&binary)
        .arg("--session")
        .args([&app, &dir])
        .env_remove("EXACT_TOOLCHAIN_ROOT")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut resident = Resident(child, dir);
    let mut line = String::new();
    std::io::BufReader::new(resident.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "ready");
    assert!(!tmp.path().join("exact-session").exists());
}

#[cfg(windows)]
#[test]
fn source_web_builds_explain_relative_paths_without_a_session() {
    let tmp = tempfile::tempdir().unwrap();
    for file in ["app.contract", "app.json"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../apps/hello")
            .join(file);
        std::fs::copy(path, tmp.path().join(file)).unwrap();
    }
    for args in [
        &["build", "web", "--out", r".\site"][..],
        &["why", r".\site"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_exact"))
            .args(args)
            .arg("--json")
            .current_dir(tmp.path())
            .env_remove("EXACT_TOOLCHAIN_ROOT")
            .output()
            .unwrap();
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{args:?} {result}");
    }
    for args in [&["why", "some-id"][..], &["verify"]] {
        let (code, result) = installed(args);
        assert_eq!(code, 2);
        assert_eq!(result["findings"][0]["id"], "cli.host-unsupported");
    }
}
