//! Integration tests for read-only signed release catalog CLI flags on `exact update`
//! (`LLP 1242` D5, `P17`).
use serde_json::Value;
use std::process::Command;

fn run_exact(cwd: &std::path::Path, args: &[&str], envs: &[(&str, &str)]) -> (i32, Value) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_exact"));
    cmd.current_dir(cwd).args(args);
    cmd.env_remove("EXACT_TOOLCHAIN_ORIGIN");
    cmd.env_remove("EXACT_TOOLCHAIN_TRUST_ROOT");
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn exact");
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8(out.stdout).expect("utf-8 stdout");
    let env: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("invalid JSON envelope: {e}\nstdout={stdout}"));
    (code, env)
}

#[test]
fn update_releases_flags_enforce_readonly_and_fail_closed_without_trust() {
    let tmp = tempfile::tempdir().unwrap();

    // Seeded: `--releases` without `--check` fails closed and writes zero files.
    let (code, env) = run_exact(tmp.path(), &["update", "--releases", "--json"], &[]);
    assert_eq!(code, 2, "{env}");
    assert_eq!(env["findings"][0]["id"], "cli.missing-argument");
    assert!(std::fs::read_dir(tmp.path()).unwrap().next().is_none());

    // Seeded: `--all-pages` without `--releases` is refused.
    let (code, env) = run_exact(
        tmp.path(),
        &["update", "--check", "--all-pages", "--json"],
        &[],
    );
    assert_eq!(code, 2, "{env}");
    assert_eq!(env["findings"][0]["id"], "cli.unexpected-argument");

    // Seeded: `--trust-root` without `--releases` is refused.
    std::fs::write(tmp.path().join("root.1.txt"), "placeholder").unwrap();
    let (code, env) = run_exact(
        tmp.path(),
        &["update", "--check", "--trust-root", "root.1.txt", "--json"],
        &[],
    );
    assert_eq!(code, 2, "{env}");
    assert_eq!(env["findings"][0]["id"], "cli.unexpected-argument");
    std::fs::remove_file(tmp.path().join("root.1.txt")).unwrap();

    // Seeded: `--check --releases` from an unenrolled empty directory fails closed
    // without requiring or creating `app.json`.
    let origin = tmp.path().join("origin");
    std::fs::create_dir_all(&origin).unwrap();
    let origin_str = origin.to_str().unwrap();
    let (code, env) = run_exact(
        tmp.path(),
        &["update", "--check", "--releases", "--json"],
        &[
            ("EXACT_TOOLCHAIN_ORIGIN", origin_str),
            ("EXACT_TOOLCHAIN_AIRGAPPED_ORIGIN", origin_str),
        ],
    );
    assert_ne!(code, 0, "{env}");
    assert!(!tmp.path().join("app.json").exists());
    assert!(!tmp.path().join(".exact").exists());
}
