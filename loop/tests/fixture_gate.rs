//! Real gate runs over one-crate fixtures: every override the blocking scrub removes, a caller
//! Cargo configuration that keys its own receipts (through an included file, and when a run
//! changes it), a game binary at a custom path, a Bun receipt rechecked under the completion
//! rules, and five measured readings of an unnamed package. Each makes real Cargo or Bun runs past the blocking processor ceiling, so the
//! complete loop suite runs them hourly.
mod support;

fn gate_fixture(check: &str) -> (tempfile::TempDir, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    support::isolate_cargo(root.path());
    let write = |path: &str, data: &str| {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    write(".gitignore", "target/\n");
    write("Cargo.toml", "[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2021'\n[[test]]\nname = 'touch'\npath = 'src/touch.rs'\n");
    write("src/lib.rs", "/// ```\n/// assert!(!cfg!(gate_seed));\n/// ```\npub fn documented() {}\n#[test] fn fixture() { assert!(option_env!(\"RUSTUP_TOOLCHAIN\").is_some()); assert!(!cfg!(gate_seed)); }");
    // Under --nocapture, the touch test prints a failed summary and a count line before its own
    // pass, and appends to an included Cargo configuration file when its marker exists.
    write("src/touch.rs", "#[test] fn touch() { println!(\"\\ntest result: FAILED. 0 passed; 1 failed; printed\\nrunning 1 test\"); let home = std::path::PathBuf::from(std::env::var_os(\"CARGO_HOME\").unwrap()); if home.join(\"touch\").exists() { use std::io::Write; std::fs::OpenOptions::new().append(true).open(home.join(\"flags.toml\")).unwrap().write_all(b\"# touched\\n\").unwrap(); } }");
    write("fixture.test.mjs", "import { test } from 'bun:test'; test('fixture', () => {});");
    write("loop/tables/units/fixture.toml", &format!(
        "check = {check:?}\npackage = 'fixture'\npaths = ['fixture.test.mjs']\ngate = true\nmeasured_ms = 250\nbudget_ms = 500\n"
    ));
    let lock = support::command_in("cargo", root.path())
        .args(["generate-lockfile", "--offline"])
        .output()
        .unwrap();
    assert!(lock.status.success(), "{lock:?}");
    commit(root.path(), true);
    (root, cache)
}

fn commit(root: &std::path::Path, init: bool) {
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Fixture inputs hold.",
        ],
    ]
    .into_iter()
    .skip(usize::from(!init))
    {
        let out = support::command_in("git", root).args(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

fn fixture_gate(root: &std::path::Path, cache: &std::path::Path) -> std::process::Command {
    let mut command = support::command_in(env!("CARGO_BIN_EXE_exact-loop"), root);
    command.args(["gate", "--base", "HEAD", "--all", "--cache"]).arg(cache);
    command
}

fn fixture_verdict(mut command: std::process::Command) -> serde_json::Value {
    let output = command.output().unwrap();
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stdout)))
}

#[cfg(unix)]
#[test]
fn real_cargo_refuses_each_override_the_blocking_scrub_removes() {
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    let shim = tempfile::tempdir().unwrap();
    for (name, marker) in [("cargo", "cargo-shim-ran"), ("runner", "runner-shim-ran")] {
        let path = shim.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\ntouch {marker}\nexit 41\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let inherited = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(shim.path().to_path_buf()).chain(std::env::split_paths(&inherited)),
    )
    .unwrap();
    let rustc = support::command("rustc").arg("-vV").output().unwrap();
    let host = String::from_utf8(rustc.stdout).unwrap();
    let host = host.lines().find_map(|line| line.strip_prefix("host: ")).unwrap();
    let runner = format!("CARGO_TARGET_{}_RUNNER", host.to_uppercase().replace(['-', '.'], "_"));
    let seed = OsString::from("--cfg gate_seed");
    let library = [
        ("RUSTFLAGS", seed.clone()),
        ("PATH", path),
        (runner.as_str(), shim.path().join("runner").into_os_string()),
    ];
    let documentation =
        [("RUSTDOCFLAGS", seed), ("CARGO_ENCODED_RUSTDOCFLAGS", "--cfg\x1fgate_seed".into())];
    for (check, seeds) in [
        ("cargo test -p fixture --lib fixture -- --exact", &library[..]),
        ("cargo test -p fixture --doc", &documentation[..]),
    ] {
        let (root, cache) = gate_fixture(check);
        let (root, cache) = (root.path(), cache.path());
        let clean = fixture_verdict(fixture_gate(root, cache));
        assert_eq!(clean["passed"], true, "{check}: {clean}");
        for (name, value) in seeds {
            if *name != "PATH" {
                let mut unqualified = support::command_in("cargo", root);
                unqualified.args(check.split(' ').skip(1)).env(name, value);
                let unqualified = unqualified.output().unwrap();
                let log = String::from_utf8_lossy(&unqualified.stdout);
                let ran = root.join("runner-shim-ran");
                let own = if *name == runner {
                    ran.exists()
                } else {
                    log.contains("assertion failed: !cfg!(gate_seed)")
                };
                assert!(!unqualified.status.success() && own, "{name} leaves {check}: {log}");
                let _ = std::fs::remove_file(ran);
            }
            let dirty = || {
                let mut command = fixture_gate(root, cache);
                command.env(name, value);
                command
            };
            let reused = fixture_verdict(dirty());
            assert_eq!(reused["cost"]["units_reused"], 1, "{name}: {reused}");
            let mut fresh = dirty();
            fresh.args(["--remeasure", "fixture"]);
            let checked = fixture_verdict(fresh);
            assert_eq!(checked["passed"], true, "{name}: {checked}");
            assert_eq!(checked["cost"]["units_run"], 1, "{name}: {checked}");
        }
        for marker in ["cargo-shim-ran", "runner-shim-ran"] {
            assert!(!root.join(marker).exists(), "{check}: {marker}");
        }
        let reused_clean = fixture_verdict(fixture_gate(root, cache));
        assert_eq!(reused_clean["cost"]["units_reused"], 1, "{reused_clean}");
    }
}

#[test]
fn caller_cargo_configuration_reruns_instead_of_reusing_a_receipt() {
    let check = "cargo test -p fixture --lib fixture -- --exact";
    let (root, cache) = gate_fixture(check);
    let (root, cache) = (root.path(), cache.path());
    let clean = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(clean["passed"], true, "{clean}");
    let config = support::cargo_home(root).join("config.toml");
    std::fs::write(&config, "[build]\nrustflags = [\"--cfg\", \"gate_seed\"]\n").unwrap();
    let unqualified =
        support::command_in("cargo", root).args(check.split(' ').skip(1)).output().unwrap();
    let log = String::from_utf8_lossy(&unqualified.stdout);
    assert!(!unqualified.status.success() && log.contains("!cfg!(gate_seed)"), "{log}");
    let seeded = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(seeded["cost"]["units_reused"], 0, "{seeded}");
    assert_eq!(seeded["passed"], false, "{seeded}");
    let reason = seeded["failures"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("!cfg!(gate_seed)"), "{seeded}");
    std::fs::remove_file(&config).unwrap();
    let restored = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(restored["passed"], true, "{restored}");
    assert_eq!(restored["cost"]["units_reused"], 1, "{restored}");
}

#[test]
fn an_included_cargo_configuration_keys_receipts_and_a_change_during_a_run_records_no_pass() {
    let check = "cargo test -p fixture --test touch -- --exact touch --nocapture";
    let (root, cache) = gate_fixture(check);
    let (root, cache) = (root.path(), cache.path());
    let home = support::cargo_home(root);
    let flags = home.join("flags.toml");
    std::fs::write(home.join("config.toml"), "include = [\"flags.toml\"]\n").unwrap();
    std::fs::write(&flags, "").unwrap();
    let clean = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(clean["passed"], true, "a printed summary refused a real pass: {clean}");
    std::fs::write(&flags, "[build]\nrustflags = [\"--cfg\", \"gate_seed\"]\n").unwrap();
    let included = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(included["cost"]["units_reused"], 0, "an included file was not keyed: {included}");
    std::fs::write(&flags, "").unwrap();
    assert_eq!(fixture_verdict(fixture_gate(root, cache))["cost"]["units_reused"], 1);

    // The run itself changes the included file: the gate records no pass under the key it
    // began with, and a later run under that configuration runs again.
    let fresh = tempfile::tempdir().unwrap();
    std::fs::write(home.join("touch"), "").unwrap();
    let touched = fixture_verdict(fixture_gate(root, fresh.path()));
    assert_eq!(touched["passed"], false, "{touched}");
    assert_eq!(touched["passed_units"].as_array().unwrap().len(), 0, "{touched}");
    let reason = touched["failures"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("Cargo configuration outside the tree changed"), "{touched}");
    std::fs::remove_file(home.join("touch")).unwrap();
    std::fs::write(&flags, "").unwrap();
    let rerun = fixture_verdict(fixture_gate(root, fresh.path()));
    assert_eq!(rerun["passed"], true, "{rerun}");
    assert_eq!(rerun["cost"]["units_run"], 1, "a receipt survived the changed run: {rerun}");
}

#[test]
fn a_game_binary_at_a_custom_path_passes_a_real_gate_by_its_own_selector() {
    let check = "cargo test --manifest-path game/Cargo.toml -p game-fixture --bin publish selected";
    let (root, cache) = gate_fixture(check);
    let (root, cache) = (root.path(), cache.path());
    let package = "[package]\nname = 'game-fixture'\nversion = '0.1.0'\nedition = '2021'\n";
    let bin = "[[bin]]\nname = 'publish'\npath = 'src/publish.rs'\n";
    for (path, text) in [
        ("game/Cargo.toml", format!("{package}[workspace]\n{bin}")),
        ("game/src/lib.rs", String::new()),
        ("game/src/publish.rs", "fn main() {}\n#[test]\nfn selected() {}\n".into()),
    ] {
        std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        std::fs::write(root.join(path), text).unwrap();
    }
    let lock = support::command_in("cargo", root)
        .args(["generate-lockfile", "--offline", "--manifest-path", "game/Cargo.toml"])
        .output()
        .unwrap();
    assert!(lock.status.success(), "{lock:?}");
    std::fs::write(root.join(".gitignore"), "target/\ngame/target/\n").unwrap();
    commit(root, false);
    let verdict = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(verdict["passed"], true, "the binary's harness was read as a library: {verdict}");
    assert_eq!(verdict["cost"]["units_run"], 1, "{verdict}");
}

#[test]
fn blocking_bun_rechecks_old_receipts_and_refuses_a_skipped_filter() {
    let (root, cache) = gate_fixture("bun test ./fixture.test.mjs --test-name-pattern fixture");
    let (root, cache) = (root.path(), cache.path());
    let first = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(first["passed"], true, "{first}");
    let key = first["passed_units"][0]["key"]["hash"].as_str().unwrap();
    let receipt = cache.join("receipts").join(format!("{key}.json"));
    std::fs::write(receipt, serde_json::json!({"key": key, "completed_filter": true}).to_string())
        .unwrap();
    let checked = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(checked["passed"], true, "{checked}");
    assert_eq!(checked["cost"]["units_run"], 1, "{checked}");
    assert_eq!(fixture_verdict(fixture_gate(root, cache))["cost"]["units_reused"], 1);
    std::fs::write(
        root.join("fixture.test.mjs"),
        "import { test } from 'bun:test'; test.skip('fixture', () => {});",
    )
    .unwrap();
    let refused = fixture_verdict(fixture_gate(root, cache));
    assert_eq!(refused["passed"], false, "{refused}");
    assert_eq!(refused["passed_units"].as_array().unwrap().len(), 0, "{refused}");
    let reason = refused["failures"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("test-filter-empty") && reason.contains("0 pass"), "{refused}");
}

#[test]
fn measure_reads_an_unnamed_package_without_writing_a_declaration() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    support::isolate_cargo(root);
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "#[test] fn runs() {}\n").unwrap();
    let output = support::command_in(env!("CARGO_BIN_EXE_exact-loop"), root)
        .args(["gate", "measure", "default:fixture", "--check"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let row = &report["measurements"][0];
    assert_eq!(row["unit"], "default:fixture");
    let readings = row["readings_ms"].as_array().unwrap();
    assert_eq!(readings.len(), 5);
    assert_eq!(row["measured_ms"].as_u64(), readings.iter().filter_map(|n| n.as_u64()).max());
    assert!(!root.join("loop/tables/units").exists());
}
