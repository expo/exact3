use crate::{tests::Repo, units::Units};

#[test]
fn failed_hourly_records_keep_the_first_error_and_a_bounded_tail() {
    let repo = Repo::new();
    let mut rows = String::new();
    let mut cases = Vec::new();
    for (i, (marker, size)) in [
        ("error[E0001]: first failure", 100_000),
        ("fatal: bad revision", 9_000),
        ("schema: error: invalid input", 10_000),
        ("thread 'fixture' panicked at fixture.rs:1", 10_000),
        ("test fixture ... FAILED", 100_000),
        ("(fail) fixture", 10_000),
        (r#"{"level":"error","message":"compiler failure"}"#, 100_000),
        ("schema: 12/80", 100_000),
    ]
    .into_iter()
    .enumerate()
    {
        let start = if i == 0 { "error handling test passed" } else { "starting" };
        let diagnostic = format!("{start}\n{marker}\n  detail from the first failure\n");
        let mut log = diagnostic + &"ø".repeat(if i == 0 { 20_000 } else { 512 }) + "\n";
        log.push_str(&"schéma: 496/533\n".repeat(size / 16));
        log = log.chars().take(size - 11).collect::<String>() + "\nlast line\n";
        assert_eq!(log.chars().count(), size);
        repo.write(&format!("data/row-{i}.txt"), &log);
        let command = format!("cat data/row-{i}.txt; exit 1");
        rows.push_str(&format!("---\ncheck = {command:?}\ngate = false\npaths = ['data']\n"));
        cases.push((command, marker, log));
    }
    repo.write_units(&rows);
    repo.command(&["cargo", "fmt", "--all"]);
    repo.commit();
    let (_, path) =
        super::hourly_with(repo.directory.path(), repo.cache.path(), crate::process::shell)
            .unwrap();
    let record: super::Record = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(record.failed_count, cases.len());
    let mut failed = Vec::new();
    for (i, (command, marker, log)) in cases.iter().enumerate() {
        let row = record.commands.iter().find(|row| &row.command == command).unwrap();
        assert_eq!(row.status, "failed");
        let saved = row.log_tail.as_deref().unwrap();
        let retained = saved.chars().count();
        assert_eq!(retained, 8000, "{command}");
        assert!(saved.ends_with("\nlast line\n"));
        if i < cases.len() - 1 {
            if !saved.starts_with(marker) {
                failed.push(*marker);
                continue;
            }
            let (excerpt, _) = saved.split_once("\n… output omitted …\n").unwrap();
            let widths: Vec<_> = excerpt.lines().map(|line| line.chars().count()).collect();
            assert_eq!(widths.len(), 3);
            assert!(widths.iter().all(|&width| width <= 512), "{widths:?}");
            assert!(excerpt.contains("detail from the first failure"));
            println!(
                "{} input chars, {retained} retained, excerpt line widths {widths:?}",
                log.chars().count()
            );
        } else {
            let previous_tail: String = log.chars().skip(log.chars().count() - 8000).collect();
            assert_eq!(saved, previous_tail);
        }
    }
    assert!(failed.is_empty(), "log_tail lost the first diagnostic: {failed:?}");
}

#[test]
fn a_diagnostic_already_in_the_tail_is_kept_once() {
    let message = "error: unique\n";
    let prefix = "p".repeat(10_000);
    for progress in [0, 8000 - message.len()] {
        let log = format!("{prefix}: {message}{}", "x".repeat(progress));
        let saved = super::failure_log(&log, "");
        assert_eq!(saved.matches(message).count(), 1);
        assert_eq!(saved, &log[log.len() - 8000..]);
    }
}

#[test]
fn a_diagnostic_straddling_the_bare_tail_keeps_its_message_once() {
    let message = "error: boundary\n";
    let log = format!("{}: {message}{}", "p".repeat(1000), "x".repeat(8002 - message.len()));
    assert!(!crate::process::tail(&log, 8000).contains(message));
    let saved = super::failure_log(&log, "");
    assert_eq!(saved.chars().count(), 8000);
    assert_eq!(saved.matches(message).count(), 1);
    assert_eq!(saved.matches("… output omitted …").count(), 1);
}

#[test]
fn hourly_records_keep_generated_reasons_with_large_logs() {
    let repo = Repo::new();
    repo.write("data/requirement.txt", &"r".repeat(2000));
    repo.write("data/failure.txt", &format!("error: original failure\n{}", "p".repeat(100_000)));
    let requirements = (1..=5)
        .map(|n| format!("printf '%s' {n}; cat data/requirement.txt; exit 1"))
        .collect::<Vec<_>>();
    repo.write_units(&format!(
        r#"
---
check = "false # requires"
requires = {requirements:?}
gate = false
paths = ["data"]
---
check = "cat data/failure.txt; echo '// source write' >> leaf/src/lib.rs; exit 1"
gate = false
paths = ["data"]
"#
    ));
    repo.command(&["cargo", "fmt", "--all"]);
    repo.commit();
    let (record, _) =
        super::hourly_with(repo.directory.path(), repo.cache.path(), crate::process::shell)
            .unwrap();
    let mut failures = Vec::new();
    for (name, status, prefix, diagnostic) in [
        ("false # requires", "skipped", "missing requirements: ", requirements[0].as_str()),
        ("cat data/failure.txt", "failed", "working-tree-changed: ", "error: original failure"),
    ] {
        let row = record.commands.iter().find(|row| row.command.starts_with(name)).unwrap();
        assert_eq!(row.status, status, "{name}");
        let saved = row.log_tail.as_deref().unwrap();
        if !saved.starts_with(prefix) || !saved.contains(diagnostic) || saved.chars().count() > 8000
        {
            failures.push((
                name,
                saved.chars().count(),
                saved.chars().take(100).collect::<String>(),
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn resource_settings_cannot_hide_compound_or_script_cargo_writes_or_quiet() {
    let repo = Repo::new();
    repo.write("driver.sh", "#!/bin/sh\ncargo test --offline -p leaf\n");
    for command in [
        "cargo test --manifest-path leaf/Cargo.toml --target-dir target/private && cargo test -p leaf",
        "sh driver.sh",
    ] {
        repo.write_units(&format!(r#"
[settings.hourly_resources]
{command:?} = ["independent"]
---
check = {command:?}
gate = false
paths = ["leaf"]
builds = "The driver compiles its fixture."
quiet = true
exclusive = ["build-directory"]
"#));
        let units = Units::load(repo.directory.path(), None).unwrap();
        let row = units.units.iter().find(|u| u.check == command).unwrap();
        assert!(row.quiet, "explicit quiet must survive settings: {command}");
        assert!(row.exclusive.iter().any(|r| r == "build-directory"), "shared Cargo must retain ownership: {command}");
    }
}

#[test]
fn preparation_and_early_check_share_resource_admission() {
    let repo = Repo::new();
    repo.write(
        "leaf/src/main.rs",
        r#"fn main() {
    std::fs::create_dir("target/cache-held").unwrap();
    std::fs::write("target/early-ran", "checked").unwrap();
    std::fs::remove_dir("target/cache-held").unwrap();
}
"#,
    );
    repo.write_units(
        r#"
---
check = "cargo run --offline -p leaf --bin leaf"
gate = false
paths = ["leaf"]
builds = "The fixture uses its private output directory."
exclusive = ["cache:held"]
---
check = "cargo test --offline -p leaf --lib"
build_prepare = "mkdir target/cache-held && touch target/prepared && rmdir target/cache-held"
gate = false
paths = ["leaf"]
builds = "Preparation holds the fixture cache."
exclusive = ["build-directory", "cache:held"]
"#,
    );
    repo.command(&["cargo", "fmt", "--all"]);
    repo.commit();
    let root = repo.directory.path();
    let units = Units::load(root, None).unwrap();
    let commands = super::commands_for(&units, crate::units::Platform::Macos);
    let mut jobs = super::jobs_for(&units, &commands);
    let command = |name| commands.iter().position(|row| row.command == name).unwrap();
    let early = command("cargo run --offline -p leaf --bin leaf");
    let prepared = command("cargo test --offline -p leaf --lib");
    assert_eq!(super::schedule::next(&jobs, &[prepared], &[early]), None);
    jobs[prepared].exclusive.retain(|name| name != "cache:held");
    assert_eq!(
        super::schedule::next(&jobs, &[prepared], &[early]),
        Some(prepared),
        "removing the shared resource must admit an overlap"
    );
    let (record, _) =
        super::hourly_run(root, repo.cache.path(), 3, 1, |root, units, commands, start, class| {
            super::parallel(root, units, commands, start, 3, 1, class)
        })
        .unwrap();
    assert!(record.passed, "{record:?}");
    #[cfg(debug_assertions)]
    assert_eq!(record.commands[prepared].test_cases, 1);
    assert!(root.join("target/prepared").is_file());
    assert_eq!(std::fs::read_to_string(root.join("target/early-ran")).unwrap(), "checked");
    assert!(!root.join("target/cache-held").exists());
}

#[test]
fn real_rows_opening_fixed_target_products_keep_shared_ownership() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    let packages =
        ["exact-apple-tool", "exact-session-ios", "exact-session-verify", "exact-engine-interim"];
    let reaches_prebuild = |u: &&crate::units::Unit| {
        let words = shlex::split(&u.check).unwrap();
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        let selected = super::artifacts::option_values(&words, "--package", "-p");
        // These commands run only hostless checks or the isolated Swift image loader.
        let isolated = words.iter().any(|w| matches!(*w, "--lib" | "--doc"))
            || u.check.ends_with(" schema_operations_cover_records_and_every_ordered_pair")
            || u.check.ends_with(" image_decode_flights_keep_live_interests_and_key_by_scale");
        !isolated && selected.iter().any(|p| packages.contains(p))
    };
    let rows: Vec<_> = units.units.iter().filter(reaches_prebuild).collect();
    for required in
        ["image_product_compares", "feature_bytes_follow_the_image_plan", "--test text_styles"]
    {
        assert!(
            rows.iter().any(|u| u.check.contains(required)),
            "prebuild command omitted: {required}"
        );
    }
    println!("FIXED_TARGET_ROWS {:?}", rows.iter().map(|u| &u.check).collect::<Vec<_>>());
    crate::units::table_checks::tool_paths::audit(root, &units);
}

#[test]
fn build_preparation_cannot_skip_a_declared_prepare() {
    let repo = Repo::new();
    repo.write_units(
        r#"
---
check = "true"
prepare = "exit 7"
build_prepare = "true"
builds = "The fixture prepares its product."
exclusive = ["build-directory"]
gate = false
paths = ["leaf"]
"#,
    );
    let refusal = Units::load(repo.directory.path(), None).err();
    assert!(
        refusal.as_deref().is_some_and(|r| r.contains("prepare and build_prepare")),
        "both preparations must execute or the combination must be refused: {refusal:?}"
    );
}

#[test]
fn nested_explicit_target_directory_fallback_keeps_shared_ownership() {
    for target in ["--target-dir target", "--target-dir=target"] {
        let repo = Repo::new();
        repo.write(
            "nested.sh",
            &format!(
                "cargo build --offline -p leaf {target} && printf '%s' \"$CARGO_HOME\" > target/cargo-home.used\n"
            ),
        );
        repo.write_units("---\ncheck = 'sh nested.sh'\ngate = false\npaths = ['leaf']\n");
        repo.command(&["cargo", "fmt", "--all"]);
        repo.commit();
        let (record, _) = super::hourly_run(
            repo.directory.path(),
            repo.cache.path(),
            2,
            1,
            |root, units, commands, start, class| {
                super::parallel(root, units, commands, start, 2, 1, class)
            },
        )
        .unwrap();
        let row = record.commands.iter().find(|c| c.command == "sh nested.sh").unwrap();
        assert_eq!(
            row.status,
            "passed",
            "{target} exited {:?}\n{}",
            row.exit_code,
            row.log_tail.as_deref().unwrap_or("No command output was recorded.")
        );
        let home =
            std::fs::read_to_string(repo.directory.path().join("target/cargo-home.used")).unwrap();
        let root = repo.directory.path().canonicalize().unwrap();
        assert!(std::path::Path::new(&home).starts_with(root), "{home}");
        assert!(repo.directory.path().join("target/debug/libleaf.rlib").exists());
        assert!(row.resources.iter().any(|r| r == "build-directory"),
            "explicit target flags can override fallback isolation, so ownership stays shared: {row:?}");
    }
}

fn selected_doctest_row(selection: &str) -> super::Command {
    let repo = Repo::new();
    repo.write(
        "Cargo.toml",
        "[workspace]\nmembers=['leaf','app','spare']\ndefault-members=['spare']\nresolver='2'\n",
    );
    repo.write(
        "leaf/src/lib.rs",
        "/// ```\n/// assert_eq!(2 + 2, 5);\n/// ```\npub fn value() -> u8 { 1 }\n",
    );
    repo.write_units(&format!(
        "---\ncheck = 'cargo test --offline {selection}'\ngate = false\npaths = ['leaf']\n"
    ));
    repo.command(&["cargo", "fmt", "--all"]);
    repo.commit();
    let (record, _) = super::hourly_run(
        repo.directory.path(),
        repo.cache.path(),
        2,
        1,
        |root, units, commands, start, class| {
            super::parallel(root, units, commands, start, 2, 1, class)
        },
    )
    .unwrap();
    record.commands.into_iter().find(|c| c.command.ends_with(selection)).unwrap()
}

#[test]
fn attached_package_selection_keeps_selected_doctest_failures() {
    let row = selected_doctest_row("-pleaf");
    assert_eq!(row.status, "failed", "selected doctest failure was omitted: {row:?}");
    assert!(row.log_tail.as_deref().unwrap().contains("FAILED"));
}

#[test]
fn equals_package_selection_keeps_selected_doctest_failures() {
    let row = selected_doctest_row("-p=leaf");
    assert_eq!(row.status, "failed", "selected doctest failure was omitted: {row:?}");
    assert!(row.log_tail.as_deref().unwrap().contains("FAILED"));
}

#[test]
fn unresolved_artifact_package_selection_is_an_error() {
    // Cargo accepts the version-qualified spelling; an unresolved projection must refuse it.
    let row = selected_doctest_row("-pleaf:0.1.0");
    assert_eq!(row.status, "failed", "unresolved selection omitted doctests: {row:?}");
    let log = row.log_tail.as_deref().unwrap();
    assert!(log.contains("artifact-package-selection") && log.contains("leaf:0.1.0"), "{row:?}");
}

#[test]
fn shell_check_runs_after_build_preparation_without_artifact_derivation() {
    let repo = Repo::new();
    repo.write_units(
        r#"
---
check = "test -f target/shell-ready && touch target/shell-ran"
build_prepare = "touch target/shell-ready"
builds = "The shell preparation supplies the fixture."
exclusive = ["fixture-output"]
gate = false
paths = ["leaf"]
"#,
    );
    repo.command(&["cargo", "fmt", "--all"]);
    repo.commit();
    let (record, _) = super::hourly_run(
        repo.directory.path(),
        repo.cache.path(),
        2,
        1,
        |root, units, commands, start, class| {
            super::parallel(root, units, commands, start, 2, 1, class)
        },
    )
    .unwrap();
    let row = record.commands.iter().find(|c| c.command.contains("shell-ran")).unwrap();
    assert_eq!(row.status, "passed", "{row:?}");
    assert!(repo.directory.path().join("target/shell-ran").exists());
}

#[test]
fn early_private_target_cannot_be_overridden_by_nested_cargo() {
    let repo = Repo::new();
    let storage = tempfile::tempdir().unwrap();
    let mut guard =
        super::artifacts::Guard::new(repo.directory.path(), storage.path(), true, 1).unwrap();
    guard.own_target(&repo.directory.path().join("target/private"));
    for option in ["--target-dir target", "--target-dir=target"] {
        let output = guard
            .shell(
                &format!("cargo build --offline -p leaf {option}"),
                std::time::Instant::now() + std::time::Duration::from_secs(20),
            )
            .unwrap();
        assert!(!output.success, "nested target override escaped private ownership: {option}");
        assert!(output.log.contains("private-target-override"));
    }
    assert!(!repo.directory.path().join("target/debug/libleaf.rlib").exists());
}

#[test]
fn recorded_replay_fixture_contains_only_row_names_and_durations() {
    let rows: Vec<serde_json::Value> = super::timings::RECORD_PATHS
        .checkout()
        .1
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(rows.len() >= 255, "the first recorded run had 255 commands");
    let invalid = r#"{"command":"fixture","seconds":1,"build_seconds":0,"evidence":"unknown"}"#;
    assert!(crate::hourly::timings::Timings::parse(invalid, || {}).is_err());
    assert!(
        rows.iter().all(|r| r.as_object().unwrap().keys().all(|k| [
            "command",
            "build_prepare",
            "seconds",
            "build_seconds",
            "evidence"
        ]
        .contains(&k.as_str()))),
        "resource ownership comes from the current table, never the duration fixture"
    );
}

#[test]
fn fixed_tool_path_must_name_the_executable_this_row_built() {
    let repo = Repo::new();
    repo.write("leaf/src/main.rs", "fn main() { println!(\"fixture-tool\"); }\n");
    repo.write("leaf/tests/tool.rs", r#"
#[test]
fn opens_the_built_tool() {
    let opened = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/debug/leaf");
    let output = std::process::Command::new(&opened).output().expect("the shared tool exists");
    assert_eq!(output.stdout, b"fixture-tool\n");
    assert_eq!(opened.canonicalize().unwrap(), std::path::Path::new(env!("CARGO_BIN_EXE_leaf")).canonicalize().unwrap(), "the fixed path opens a different executable than this row built");
}
"#);
    for (resource, expected) in [("build-directory", "passed"), ("private-fixture", "failed")] {
        repo.write_units(&format!(
            r#"
---
check = "cargo test --offline -p leaf --test tool"
builds = "The test opens a fixed shared executable."
exclusive = [{resource:?}]
gate = false
paths = ["leaf"]
"#
        ));
        repo.command(&["cargo", "fmt", "--all"]);
        repo.commit();
        let (record, _) = super::hourly_run(
            repo.directory.path(),
            repo.cache.path(),
            2,
            1,
            |root, units, commands, start, class| {
                super::parallel(root, units, commands, start, 2, 1, class)
            },
        )
        .unwrap();
        let row = record.commands.iter().find(|c| c.command.ends_with("--test tool")).unwrap();
        assert_eq!(row.status, expected, "{row:?}");
        if expected == "failed" {
            assert!(row.log_tail.as_deref().unwrap().contains("a different executable"));
        }
    }
}

#[test]
fn tools_use_real_cargo_artifacts_and_refuse_a_missing_declared_tool() {
    let repo = crate::tests::Repo::new();
    repo.write("leaf/src/main.rs", "fn main() { println!(\"tool works\"); }\n");
    repo.write("leaf/tests/tool.rs", &format!(r#"
#[path = {:?}] mod tools;
#[test] fn tool() {{
    let path = tools::tool(std::path::Path::new(env!("CARGO_MANIFEST_DIR")), "leaf", &["--offline", "-p", "leaf", "--bin", "leaf"]);
    let output = std::process::Command::new(&path).output().unwrap();
    assert_eq!(output.stdout, b"tool works\n");
    assert_eq!(path, std::path::PathBuf::from(env!("CARGO_BIN_EXE_leaf")));
}}
"#, std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/browser/cargo.rs")));
    // The helper's JSON reader is available in the fixture through the workspace dependency.
    let manifest = std::fs::read_to_string(repo.directory.path().join("leaf/Cargo.toml")).unwrap();
    repo.write("leaf/Cargo.toml", &format!("{manifest}\n[dependencies]\nserde_json = \"1\"\n"));
    repo.write(
        "leaf/src/bin/peer.rs",
        &format!(
            r#"
#[path = {:?}] mod tools;
fn main() {{
    let name = std::env::args().nth(1).unwrap_or("leaf".into());
    let path = tools::peer(&name, &["--offline", "-p", "leaf", "--bins"]);
    assert_eq!(std::process::Command::new(path).output().unwrap().stdout, b"tool works\n");
}}
"#,
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/browser/cargo.rs")
        ),
    );
    crate::test_environment::link_registry(repo.directory.path()).unwrap();
    let mut command = crate::test_environment::command_in("cargo", repo.directory.path());
    command
        .args(["test", "--offline", "-p", "leaf", "--test", "tool"])
        .env("CARGO_TARGET_DIR", repo.directory.path().join("private"));
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let peer = repo.directory.path().join("private/debug/peer");
    assert!(crate::test_environment::command(&peer).status().unwrap().success());
    let missing = crate::test_environment::command(&peer).arg("absent").output().unwrap();
    assert!(
        !missing.status.success()
            && String::from_utf8_lossy(&missing.stderr)
                .contains("tool absent is missing beside the running Cargo product")
    );
    let output = command
        .env("EXACT_TEST_TOOLS", r#"{"CARGO_BIN_EXE_leaf":"missing-tool"}"#)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&output.stdout);
    assert!(
        !output.status.success()
            && log.contains("tool leaf is missing")
            && log.contains("cargo build --offline -p leaf --bin leaf"),
        "{log}"
    );
}

#[test]
fn preparation_provides_the_cross_package_tool_from_its_private_artifact() {
    let repo = Repo::new();
    repo.write("app/src/main.rs", "fn main() { println!(\"prepared-tool\"); }\n");
    repo.write(
        "leaf/tests/prepared.rs",
        r#"
#[test] fn prepared() {
    let tools = std::env::var("EXACT_TEST_TOOLS").expect("dispatcher provides tool paths");
    let path = tools.split('"').nth(3).unwrap();
    assert!(path.contains("target/hourly"), "tool was not built privately: {path}");
    let output = std::process::Command::new(path).output().unwrap();
    assert_eq!(output.stdout, b"prepared-tool\n");
}
"#,
    );
    repo.write_units(
        r#"
---
check = "cargo test --offline -p leaf --test prepared"
build_prepare = "cargo build --offline -p app --bin app"
builds = "The row builds its tool privately."
exclusive = ["private-tool"]
gate = false
paths = ["leaf"]
"#,
    );
    repo.command(&["cargo", "fmt", "--all"]);
    repo.commit();
    let (record, _) =
        super::hourly_run(repo.directory.path(), repo.cache.path(), 2, 1, |r, u, c, s, class| {
            super::parallel(r, u, c, s, 2, 1, class)
        })
        .unwrap();
    let row = record.commands.iter().find(|c| c.command.ends_with("--test prepared")).unwrap();
    assert_eq!(row.status, "passed", "{row:?}");
    assert!(
        row.shared_resources.is_empty() && !row.resources.iter().any(|r| r == "build-directory")
    );
}

#[test]
fn private_rows_keep_only_declared_native_cache_outputs() {
    let repo = Repo::new();
    repo.write("toolchain/device/release.toml", "[profile.dev]\nopt-level = 1\n");
    let storage = tempfile::tempdir().unwrap();
    let mut guard =
        super::artifacts::Guard::new(repo.directory.path(), storage.path(), true, 1).unwrap();
    guard.own_target(&repo.directory.path().join("target/private"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let bare = "cargo build --offline -p leaf --target-dir target/skelios/fixture --config toolchain/device/release.toml";
    let (environment, wrapper) = cargo_admission::device_snapshot(
        repo.directory.path(),
        &repo.directory.path().join("target/skelios/fixture"),
    );
    let native = format!("{environment}{bare} {wrapper}");
    let refused = guard.shell(&native, deadline).unwrap();
    assert!(!refused.success && refused.log.contains("private-target-override"));
    let target = repo.directory.path().join(".exact/carrier/target");
    let carrier = format!(
        "env -u CARGO_TARGET_DIR cargo build --offline -p leaf --target-dir '{}'",
        target.display()
    );
    let staged =
        "cargo build --offline -p leaf --target-dir target/carrier-fixture/.exact/carrier/target";
    assert!(!guard.shell(&carrier, deadline).unwrap().success);
    let refused = guard.shell(staged, deadline).unwrap();
    assert_eq!(refused.code, Some(125), "{}", refused.log);
    guard.native_cache = true;
    assert!(guard.shell(&carrier, deadline).unwrap().success);
    let admitted = guard.shell(staged, deadline).unwrap();
    assert!(admitted.success, "{}", admitted.log);
    let admitted = guard.shell(&native, deadline).unwrap();
    assert!(admitted.success, "{}", admitted.log);
    let refused = guard.shell(bare, deadline).unwrap();
    assert!(refused.code == Some(125) && refused.log.contains("device-wrapper-override"));
    let refused =
        guard.shell("cargo build --offline -p leaf --target-dir target", deadline).unwrap();
    assert!(!refused.success && refused.log.contains("private-target-override"));
    assert!(
        guard
            .shell("cargo build --offline -p leaf --config profile.dev.opt-level=1", deadline)
            .unwrap()
            .success
    );
}

#[test]
fn native_cargo_outputs_stay_in_this_checkout() {
    let repo = Repo::new();
    let foreign = Repo::new();
    let root = repo.directory.path();
    let mut guard = super::artifacts::Guard::new(root, repo.cache.path(), true, 1).unwrap();
    guard.own_target(&root.join("target/private"));
    guard.native_cache = true;
    let target = foreign.directory.path().join(".exact/carrier/target");
    std::os::unix::fs::symlink(foreign.directory.path(), root.join("native-alias")).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut admitted = Vec::new();
    for command in [
        format!("cargo build --offline -p leaf --target-dir '{}'", target.display()),
        format!("CARGO_TARGET_DIR='{}' cargo build --offline -p leaf", target.display()),
        format!("CARGO_BUILD_TARGET_DIR='{}' cargo build --offline -p leaf", target.display()),
        format!("CARGO_BUILD_BUILD_DIR='{}' cargo build --offline -p leaf", target.display()),
        "cargo build --offline -p leaf --target-dir native-alias/.exact/carrier/target".into(),
        format!(
            "cargo build --offline -p leaf --config 'build.build-dir=\"{}\"'",
            target.display()
        ),
        format!(
            "EXACT_HOURLY_GUARD_ROOT='{}' cargo build --offline -p leaf --target-dir '{}/target/skelios/fixture'",
            foreign.directory.path().canonicalize().unwrap().display(),
            foreign.directory.path().display()
        ),
    ] {
        let output = guard.shell(&command, deadline).unwrap();
        if output.code != Some(125) || !output.log.contains("private-target-override") {
            admitted.push(command);
        }
    }
    assert!(admitted.is_empty() && !target.exists(), "admitted: {admitted:?}");
}

#[test]
fn cargo_output_overrides_follow_directory_ownership() {
    let repo = Repo::new();
    let root = repo.directory.path().canonicalize().unwrap();
    let storage = tempfile::tempdir().unwrap();
    let mut guard = super::artifacts::Guard::new(&root, storage.path(), false, 1).unwrap();
    let private = root.join("target/private");
    repo.write("target/private/keep/.keep", "");
    repo.write("target/private-sibling/.keep", "");
    repo.write("target/skelios/.keep", "");
    std::os::unix::fs::symlink(root.join("target"), private.join("escape")).unwrap();
    std::os::unix::fs::symlink(root.join("target"), root.join("target/skelios/escape")).unwrap();
    std::os::unix::fs::symlink(root.join("target/not-yet"), private.join("dangling")).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut failures = Vec::new();
    let run = |guard: &super::artifacts::Guard,
               cases: &[(&str, &str, bool)],
               failures: &mut Vec<String>| {
        for &(environment, args, admitted) in cases {
            let output = guard
                .shell(&format!("{environment} cargo build --offline -p leaf {args}"), deadline)
                .unwrap();
            if if admitted {
                !output.success
            } else {
                output.code != Some(125) || !output.log.contains("private-target-override")
            } {
                failures
                    .push(format!("{environment} {args} (admitted: {admitted}): {}", output.log));
            }
        }
    };
    guard.own_target(&private);
    run(
        &guard,
        &[
            ("", "--target-dir 'target/private/cli output'", true),
            ("", "--target-dir=target/private/keep/../equals", true),
            ("", "--config 'build.build-dir=\"target/private/build\"'", true),
            ("", "--config=\"build.build-dir='target/private/literal'\"", true),
            ("CARGO_TARGET_DIR=target/private/env", "", true),
            ("CARGO_BUILD_BUILD_DIR=target/private/env-build", "", true),
            ("CARGO_BUILD_TARGET_DIR=target/private/env-target", "", true),
            ("", "--target-dir target", false),
            ("", "--target-dir=target/private-sibling", false),
            ("", "--target-dir target/private/keep/../../debug", false),
            ("", "--target-dir target/private/escape/debug", false),
            ("", "--target-dir target/private/dangling/debug", false),
            ("", "--config 'build.build-dir=\"target/private/escape/debug\"'", false),
            ("", "--config 'build.build-dir=\"{workspace-root}/target/debug\"'", false),
            ("CARGO_TARGET_DIR=target/private/../debug", "", false),
            ("CARGO_BUILD_BUILD_DIR=target/env-build", "", false),
            ("CARGO_BUILD_BUILD_DIR='{workspace-root}/target/env-template'", "", false),
            ("CARGO_BUILD_BUILD_DIR='target/private/template}'", "", false),
            ("CARGO_BUILD_TARGET_DIR=target/env-target", "", false),
            ("CARGO_BUILD_TARGET_DIR='target/private/{workspace-path-hash}'", "", false),
            ("CARGO_BUILD_TARGET_DIR='target/private/template}'", "", false),
            ("", "--target-dir target/skelios/recipe", false),
        ],
        &mut failures,
    );
    guard.native_cache = true;
    run(&guard, &[
        ("", "--target-dir target/skelios/recipe --config 'build.build-dir=\"target/skelios/recipe\"'", true),
        ("", "--target-dir target/skelios/recipe --config 'build.build-dir=\"target/debug\"'", false),
        ("", "--target-dir target/skelios/escape/debug", false),
        ("", "--target-dir target/skelios/../debug", false),
    ], &mut failures);
    let undeclared = super::artifacts::Guard::new(&root, storage.path(), false, 1).unwrap();
    run(&undeclared, &[("", "--target-dir target", false)], &mut failures);
    assert!(failures.is_empty() && !root.join("target/debug").exists(), "{}", failures.join("\n"));
    assert!(private.join("env-build").is_dir());
    assert!(!root.join("target/env-build").exists());
    assert!(!root.join("target/env-template").exists());
}

#[test]
fn private_cargo_allows_profile_assignments_and_the_checkout_release_config() {
    let repo = Repo::new();
    let fixture = Repo::new();
    let root = repo.directory.path();
    let mut guard = super::artifacts::Guard::new(root, repo.cache.path(), true, 1).unwrap();
    guard.own_target(&root.join("target/private"));
    let escaped = root.join("target/profile-escape");
    let redirect = format!("[build]\nbuild-dir = \"{}\"\n", escaped.display());
    repo.write("profile.local.toml", &redirect);
    repo.write("profile.dev.opt-level=2", &redirect);
    repo.write("toolchain/device/release.toml", "[profile.dev]\nopt-level = 1\n");
    repo.write("leaf/toolchain/device/release.toml", &redirect);
    fixture.write("profile.local.toml", &redirect);
    let release = root.join("toolchain/device/release.toml");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut failures = Vec::new();
    let (environment, wrapper) =
        cargo_admission::device_snapshot(root, &root.join("target/private/device-link-inputs"));
    for (cwd, option, native, admitted) in [
        (root, "--config profile.dev.opt-level=1", false, true),
        (root, "--config=profile.dev.opt-level=1", false, true),
        (root, "--config profile.dev.package.leaf.opt-level=1", false, true),
        (root, "--config 'profile.dev={opt-level=1}'", false, false),
        (root, "--config profile.local.toml", false, false),
        (root, "--config=profile.local.toml", false, false),
        (root, "--config profile.dev.opt-level=2", false, false),
        (root, "--config=profile.dev.opt-level=2", false, false),
        (fixture.directory.path(), "--config profile.local.toml", false, false),
        (root, "--config toolchain/device/release.toml", false, false),
        (root, "--config toolchain/device/release.toml", true, true),
        (&root.join("leaf"), "--config ../toolchain/device/release.toml", true, true),
        (&root.join("leaf"), "--config toolchain/device/release.toml", true, false),
        (&root.join("leaf"), &format!("--config='{}'", release.display()), true, true),
    ] {
        guard.native_cache = native;
        let (environment, wrapper) =
            if option.contains("release.toml") { (&*environment, &*wrapper) } else { ("", "") };
        let command = format!(
            "cd '{}' && {environment}cargo build --offline -p leaf {option} {wrapper}",
            cwd.display()
        );
        let output = guard.shell(&command, deadline).unwrap();
        if if admitted {
            !output.success
        } else {
            output.code != Some(125) || !output.log.contains("private-target-override")
        } {
            failures.push(format!("{command} (admitted: {admitted}): {}", output.log));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(!escaped.exists(), "Cargo wrote using the shadow config");
}

#[test]
fn private_artifact_preparation_checks_cargo_output_environment() {
    let repo = Repo::new();
    let root = repo.directory.path();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let prepare = |variable, directory| {
        super::artifacts::Plan::build(
            root,
            &format!("{variable}={directory} cargo build --offline -p leaf"),
            repo.cache.path(),
            deadline,
            (Some(&root.join("target/private")), None),
        )
    };
    assert!(prepare("CARGO_BUILD_BUILD_DIR", "target/private/build").is_ok());
    for variable in ["CARGO_BUILD_BUILD_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_ARTIFACT_DIR"]
    {
        let result = prepare(variable, "target/unowned");
        match result {
            Err(super::deadlines::PhaseError::Failure(error, _)) => {
                assert!(error.contains("private-target-override"), "{variable}: {error}");
            }
            Err(super::deadlines::PhaseError::TimedOut(error, _)) => panic!("{variable}: {error}"),
            Ok(_) => panic!("{variable}: private build accepted an unowned output"),
        }
    }
    assert!(!root.join("target/unowned").exists());
}

#[test]
fn private_cargo_checks_artifact_output_selectors() {
    let repo = Repo::new();
    let fixture = Repo::new();
    let root = repo.directory.path();
    repo.write("app/src/main.rs", "fn main() {}\n");
    fixture.write("app/src/main.rs", "fn main() {}\n");
    let mut guard = super::artifacts::Guard::new(root, repo.cache.path(), true, 1).unwrap();
    guard.own_target(&root.join("target/private"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let sibling = root.file_name().unwrap().to_str().unwrap();
    let relative = format!("../{sibling}/target/escaped");
    let run = |cwd: &std::path::Path, env, args| {
        guard
            .shell(
                &format!(
                    "cd '{}' && RUSTC_BOOTSTRAP=1 {env} cargo build --offline -Zunstable-options -p app {args}",
                    cwd.display()
                ),
                deadline,
            )
            .unwrap()
    };
    let cases = [
        (root, "", "--artifact-dir target/private/separate", true),
        (root, "", "--artifact-dir=target/private/equals", true),
        (root, "CARGO_BUILD_ARTIFACT_DIR=target/private/env", "", true),
        (root, "", "--artifact-dir target/escaped", false),
        (root, "", "--artifact-dir=target/escaped", false),
        (root, "", "--out-dir target/escaped", false),
        (root, "", "--out-dir=target/escaped", false),
        (root, "CARGO_BUILD_ARTIFACT_DIR=target/escaped", "", false),
        (fixture.directory.path(), "", &format!("--artifact-dir='{relative}'"), false),
        (fixture.directory.path(), &format!("CARGO_BUILD_ARTIFACT_DIR='{relative}'"), "", false),
    ];
    let mut failures = Vec::new();
    for (cwd, env, args, admitted) in cases {
        let output = run(cwd, env, args);
        if if admitted {
            !output.success
        } else {
            output.code != Some(125) || !output.log.contains("private-target-override")
        } {
            failures.push(format!("{env} {args} (admitted: {admitted}): {}", output.log));
        }
    }
    for legacy in ["--out-dir target/private/legacy", "--out-dir=target/private/legacy"] {
        let output = run(root, "", legacy);
        assert!(output.success || output.log.contains("--out-dir"), "{}", output.log);
    }
    let app = guard
        .shell("cargo run --offline -p app -- --artifact-dir target/escaped", deadline)
        .unwrap();
    assert!(app.success, "{}", app.log);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    for form in ["separate", "equals", "env"] {
        assert!(root.join("target/private").join(form).join("app").is_file(), "{form}");
    }
    assert!(!root.join("target/escaped").exists());
}

#[test]
fn tool_maps_refuse_unknown_rows_and_opaque_builds() {
    let repo = Repo::new();
    let check = "cargo test --offline -p leaf --lib";
    let table = format!(
        r#"
[settings.hourly_tools]
{check:?} = "cargo build --offline -p app --bin app"
[settings.hourly_builds]
{check:?} = "The row builds its cross-package tool."
---
check = {check:?}
gate = false
paths = ["leaf"]
"#
    );
    repo.write_units(&table);
    let units = Units::load(repo.directory.path(), None).unwrap();
    assert_eq!(
        units.units[0].tool_build.as_deref(),
        Some("cargo build --offline -p app --bin app")
    );
    repo.write_units(&table.replacen(check, "cargo test --offline -p absent --lib", 1));
    assert!(Units::load(repo.directory.path(), None)
        .err()
        .unwrap()
        .contains("name an existing command"));
    repo.write_units(&table.replace("cargo build --offline -p app --bin app", "sh opaque.sh"));
    assert!(Units::load(repo.directory.path(), None)
        .err()
        .unwrap()
        .contains("tool_build requires"));
}

#[test]
fn private_cargo_keeps_an_outside_fixture_in_its_own_target() {
    let root = Repo::new();
    let fixture = Repo::new();
    let storage = tempfile::tempdir().unwrap();
    let mut guard =
        super::artifacts::Guard::new(root.directory.path(), storage.path(), true, 1).unwrap();
    guard.own_target(&root.directory.path().join("target/private"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let cwd = fixture.directory.path().to_string_lossy().replace('\'', "'\\''");
    let build = "cargo build --offline -p leaf --message-format=json";
    let assert_artifact_in = |log: &str, target: &std::path::Path| {
        let artifact = log
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|row| row["reason"] == "compiler-artifact" && row["target"]["name"] == "leaf")
            .unwrap_or_else(|| panic!("no Cargo artifact for leaf: {log}"));
        let target = target.canonicalize().unwrap();
        let files = artifact["filenames"].as_array().unwrap();
        assert!(
            files.iter().filter_map(serde_json::Value::as_str).any(|file| {
                let file = std::path::Path::new(file);
                file.extension().is_some_and(|ext| ext == "rlib")
                    && file
                        .canonicalize()
                        .is_ok_and(|path| path.starts_with(&target) && path.is_file())
            }),
            "leaf must build inside {target:?}: {files:?}"
        );
    };
    let output = guard.shell(&format!("cd '{cwd}' && {build}"), deadline).unwrap();
    assert!(output.success, "{}", output.log);
    assert_artifact_in(&output.log, &fixture.directory.path().join("target"));
    let shared = root.directory.path().join("target").to_string_lossy().replace('\'', "'\\''");
    let refused = guard
        .shell(
            &format!("cd '{cwd}' && cargo build --offline -p leaf --target-dir '{shared}'"),
            deadline,
        )
        .unwrap();
    assert!(
        !refused.success && refused.log.contains("private-target-override"),
        "an outside cwd must not bypass root ownership: {}",
        refused.log
    );
    let sibling = root.directory.path().file_name().unwrap().to_str().unwrap();
    let shared = format!("../{sibling}/target");
    let mut admitted = Vec::new();
    for command in [
        format!("cargo build --offline -p leaf --target-dir '{shared}'"),
        format!("cargo build --offline -p leaf --target-dir='{shared}'"),
        format!("cargo build --offline -p leaf --target-dir '../{sibling}/missing/../target'"),
        format!("CARGO_TARGET_DIR='{shared}' cargo build --offline -p leaf"),
        format!("CARGO_BUILD_TARGET_DIR='{shared}' cargo build --offline -p leaf"),
        format!("CARGO_BUILD_BUILD_DIR='{shared}' cargo build --offline -p leaf"),
        format!("cargo build --offline -p leaf --config 'build.build-dir=\"{shared}\"'"),
    ] {
        let output = guard.shell(&format!("cd '{cwd}' && {command}"), deadline).unwrap();
        if output.code != Some(125) || !output.log.contains("private-target-override") {
            admitted.push(command);
        }
    }
    let outside = guard
        .shell(
            &format!("cd '{cwd}' && cargo build --offline -p leaf --target-dir ./own-target"),
            deadline,
        )
        .unwrap();
    assert!(outside.success, "{}", outside.log);
    assert!(fixture.directory.path().join("own-target/debug/libleaf.rlib").is_file());
    let private = guard
        .shell(&format!("cd '{cwd}' && {build} --target-dir '{shared}/private/explicit'"), deadline)
        .unwrap();
    assert!(private.success, "{}", private.log);
    assert_artifact_in(&private.log, &root.directory.path().join("target/private/explicit"));
    assert!(
        admitted.is_empty() && !root.directory.path().join("target/debug").exists(),
        "admitted: {admitted:?}"
    );
}

#[test]
fn private_guards_keep_nested_fixture_domains_separate() {
    let repo = Repo::new();
    let root = repo.directory.path();
    let mut guard = super::artifacts::Guard::new(root, repo.cache.path(), true, 1).unwrap();
    guard.own_target(&root.join("target/private-guard"));
    let executable = std::env::current_exe().unwrap().to_string_lossy().replace('\'', "'\\''");
    let tests = [
        "hourly::regressions_tests::early_private_target_cannot_be_overridden_by_nested_cargo",
        "hourly::regressions_tests::fixed_tool_path_must_name_the_executable_this_row_built",
        "hourly::regressions_tests::private_rows_keep_only_declared_native_cache_outputs",
        "hourly::schedule::checks::resource_tests::an_independent_resource_starts_beside_real_compilation",
    ];
    for test in tests {
        let command = format!("'{executable}' --exact --nocapture {test}");
        let output =
            nested_guard(&guard, &command, test, crate::tests::FIXTURE_WAIT, || false).unwrap();
        assert!(output.success && output.log.contains("1 passed; 0 failed"), "{}", output.log);
    }

    crate::test_environment::link_registry(root).unwrap();
    repo.write("target/nested-fixtures/.keep", "");
    let test =
        "hourly::regressions_tests::cargo_admission::cargo_output_selectors_used_by_hourly_rows_are_admitted";
    let output = nested_guard(
        &guard,
        &format!("TMPDIR=\"$PWD/target/nested-fixtures\" CARGO_BUILD_BUILD_DIR=target/foreign CARGO_BUILD_TARGET_DIR=target/foreign CARGO_BUILD_ARTIFACT_DIR=target/foreign '{executable}' --exact {test}"),
        test,
        crate::tests::FIXTURE_WAIT,
        || false,
    )
    .unwrap();
    assert!(output.success && output.log.contains("1 passed; 0 failed"), "{}", output.log);
}

fn nested_guard(
    guard: &super::artifacts::Guard,
    command: &str,
    event: &str,
    bound: std::time::Duration,
    mut abort_ready: impl FnMut() -> bool,
) -> Result<crate::process::Output, String> {
    let groups = crate::tests::FixtureGroups::new();
    let command = format!("EXACT_LOOP_FIXTURE_GROUPS='{}' {command}", groups.path().display());
    let start = std::time::Instant::now();
    let mut observed = None;
    let output = crate::process::run_until(
        guard.shell_command(&command),
        || {
            let elapsed = start.elapsed();
            if abort_ready() {
                observed = Some(elapsed);
            }
            observed.is_some() || elapsed >= bound
        },
        true,
    )?;
    if output.timed_out {
        // A separate group's watcher ends it once the killed process that started it is gone.
        let entries = || std::fs::read_dir(groups.path()).unwrap().flatten();
        let recorded = entries().count();
        let wait = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < wait
            && entries().any(|entry| {
                let group: i32 = entry.file_name().to_str().unwrap().parse().unwrap();
                unsafe { libc::kill(-group, 0) == 0 }
            })
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let stopped = groups.reap_abandoned();
        let detail = match observed {
            Some(elapsed) => format!("observed {event} after {elapsed:?}"),
            None => {
                format!("nested guard completion was not published for {event} within {bound:?}")
            }
        };
        let log = crate::process::tail(&output.log, 2500);
        return Err(format!(
            "{detail}; {recorded} separate groups recorded, {stopped} left for the parent to stop\n{log}"
        ));
    }
    Ok(output)
}

#[test]
fn hourly_timeout_reaps_the_sleeper_and_runs_the_next_row() {
    use crate::tests::FIXTURE_WAIT;

    let repo = Repo::new();
    let root = repo.directory.path();
    deadline_rows(&repo, "run");
    let guard = super::artifacts::Guard::new(root, repo.cache.path(), false, 1).unwrap();
    let executable = std::env::current_exe().unwrap();
    let executable = executable.to_string_lossy().replace('\'', "'\\''");
    let child = "hourly::regressions_tests::dispatch_sleeping_hourly_row";
    let pid_file = root.join("target/sleeper.pid");
    let run = |scenario, abort_on_pid| {
        let event = if abort_on_pid { "the unbounded sleeper PID" } else { scenario };
        nested_guard(
            &guard,
            &format!("EXACT_LOOP_DEADLINE_FIXTURE={scenario} '{executable}' --ignored --exact --nocapture {child}"),
            event,
            FIXTURE_WAIT,
            || abort_on_pid && sleeper_pid(&pid_file).is_some(),
        )
    };
    let seed = match run("unbounded", true) {
        Err(error) => error,
        Ok(output) => panic!(
            "unbounded fixture exited {:?} before the abort at sleeper startup: {}",
            output.code, output.log
        ),
    };
    assert!(seed.starts_with("observed the unbounded sleeper PID"), "{seed}");
    assert!(seed.contains("1 separate groups recorded, 0 left for the parent to stop"), "{seed}");
    assert!(!root.join("target/deadline-records").exists(), "an aborted tier must not publish");
    assert_sleeper_exited(&pid_file, "aborted tier");
    println!("{}", seed.lines().next().unwrap());
    for scenario in ["run", "preparation", "requirement", "publisher"] {
        std::fs::remove_file(&pid_file).unwrap();
        if scenario != "run" {
            deadline_rows(&repo, scenario);
        }
        let output = run(scenario, false).unwrap();
        assert!(
            output.success,
            "{scenario} exited {:?} after {} ms: {}",
            output.code, output.elapsed_ms, output.log
        );
        if scenario == "run" {
            let summary = output
                .log
                .find("hourly: dispatch deadline bound 7681 s (7201 s for commands plus helper waits); cold replay estimate 60.000 s (18 workers)")
                .unwrap_or_else(|| panic!("missing serial bound and replay estimate: {}", output.log));
            let timed_out = output
                .log
                .find("1 timed out")
                .unwrap_or_else(|| panic!("missing timeout count: {}", output.log));
            assert!(
                summary < timed_out,
                "dispatch summary must precede the timeout count: {}",
                output.log
            );
            assert!(
                output.log.lines().any(|line| line.contains("timed-out")
                    && line.contains("deadline-records/")
                    && line.ends_with("/row-001.log")),
                "missing log file in timeout summary: {}",
                output.log
            );
        }
    }
    std::fs::remove_file(&pid_file).unwrap();
    let early = run("publisher-early", false).unwrap();
    assert!(!early.success && !pid_file.exists(), "{}", early.log);
    assert!(early.log.contains("expected the sleeper to start before timeout"), "{}", early.log);
    assert!(early.log.contains("publisher is starting"), "{}", early.log);
}

#[test]
fn hourly_limits_use_wall_readings_and_protect_cold_preparation() {
    let recorded = super::timings::Timings::parse(
        r#"{"command":"true","seconds":1200.0,"build_seconds":1000.0}
{"command":"false","seconds":0.1,"build_seconds":0.1}
{"command":"other","seconds":2.0,"build_seconds":2.0,"evidence":"apportioned"}"#,
        || {},
    )
    .unwrap();
    for (command, expected) in
        [("true", (4000, 4800)), ("false", (3600, 3600)), ("other", (3600, 3600))]
    {
        let row = super::Command { command: command.into(), ..Default::default() };
        let limits = super::Limits::for_row(&row, None, &recorded);
        assert_eq!((limits.prepare.as_secs(), limits.run.as_secs()), expected, "{command}");
    }
}

#[test]
#[ignore = "subprocess entry for the bounded hourly timeout fixture"]
fn dispatch_sleeping_hourly_row() {
    use super::Phase;
    use std::time::Duration;

    let fixture = std::env::var("EXACT_LOOP_DEADLINE_FIXTURE").unwrap();
    let scenario = fixture.strip_suffix("-early").unwrap_or(&fixture);
    let (phase, allowance) = match fixture.as_str() {
        "run" => (Phase::Run, Duration::from_secs(1)),
        "publisher" => (Phase::Run, PUBLISHER_TIMEOUT),
        "publisher-early" => (Phase::Run, Duration::from_secs(5)),
        "preparation" | "requirement" => (Phase::Preparation, Duration::from_secs(1)),
        "unbounded" => (Phase::Run, Duration::from_secs(60)),
        _ => panic!("unknown fixture scenario"),
    };
    let root = std::env::current_dir().unwrap();
    let units = Units::load(&root, None).unwrap();
    let commands = super::commands_for(&units, super::Platform::Macos)
        .into_iter()
        .filter(|c| c.units.iter().any(|id| id.starts_with("row-")))
        .collect();
    let (_, path) = super::record_run(
        &root,
        &root.join("target/deadline-records"),
        &units,
        super::subset::Selection::full(commands),
        (1, 1),
        |root, units, commands, start, class| {
            let mut layout = super::Dispatch::new(root, units, commands);
            match phase {
                Phase::Run => layout.limits[1].run = allowance,
                Phase::Preparation => layout.limits[1].prepare = allowance,
            }
            if scenario == "publisher" {
                layout.limits[1].prepare = PUBLISHER_STARTUP_LIMIT;
            }
            super::dispatch(root, units, commands, start, (1, 1), class, layout)
        },
    )
    .unwrap();
    let record: super::Record = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let [first, waiting, third, rest @ ..] = record.commands.as_slice() else {
        panic!("the fixture rows must be recorded");
    };
    assert!(!record.passed);
    assert_eq!(record.status, "complete");
    assert_eq!(record.failed_count, 1);
    assert_eq!(record.passed_count, 2);
    assert!(record.not_started.is_empty());
    assert_eq!(first.status, "passed");
    assert_eq!(waiting.status, "timed-out");
    assert_eq!(waiting.exit_code, None);
    assert_eq!(third.status, "passed");
    let timeout = waiting.timeout.as_ref().unwrap();
    if scenario == "run" {
        assert!(first.start_offset_seconds < waiting.start_offset_seconds);
    }
    let (offset, elapsed) = match phase {
        Phase::Run => (waiting.start_offset_seconds, waiting.seconds),
        Phase::Preparation => (waiting.build_start_offset_seconds, waiting.build_seconds),
    };
    assert_eq!(timeout.phase, phase);
    let deadline = allowance.as_secs_f64();
    assert_eq!(timeout.deadline_seconds, deadline);
    let bound = PUBLISHER_STARTUP_LIMIT.as_secs_f64() + 2.0;
    assert!((deadline..bound).contains(&timeout.elapsed_seconds), "{scenario}: {timeout:?}");
    assert!(
        offset + elapsed <= third.start_offset_seconds,
        "{scenario}: third row started before the waiting row finished"
    );
    let log = waiting.log_tail.as_deref().unwrap_or_default();
    assert!(
        log.ends_with("waiting for child\n"),
        "{scenario}: expected the sleeper to start before timeout, saw {log:?}"
    );
    if scenario == "publisher" {
        let [reader] = rest else { panic!("the publisher's reader must be recorded") };
        assert_eq!(reader.status, "refused");
        assert_eq!(reader.refused_by.as_deref(), Some(waiting.command.as_str()));
        assert_eq!(record.refused_count, 1);
    } else {
        assert!(rest.is_empty());
    }
    assert!(!root.join("target/unexpected").exists());
    assert_sleeper_exited(&root.join("target/sleeper.pid"), scenario);
    println!("{scenario}: sleeper gone, third row passed after {:.3} s", record.makespan_seconds);
}

pub(super) const PUBLISHER_STARTUP_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
pub(super) const PUBLISHER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

pub(super) fn sleeper_pid(path: &std::path::Path) -> Option<libc::pid_t> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok().filter(|&pid| pid > 0)
}

fn assert_sleeper_exited(path: &std::path::Path, scenario: &str) {
    let pid = sleeper_pid(path)
        .unwrap_or_else(|| panic!("{scenario}: no sleeper PID published at {}", path.display()));
    let bound = crate::tests::FIXTURE_WAIT;
    let until = std::time::Instant::now() + bound;
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(
            std::time::Instant::now() < until,
            "{scenario}: sleeper {pid} was still alive after {bound:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH),
        "{scenario}: could not observe exit of sleeper {pid}"
    );
}

fn deadline_rows(repo: &Repo, scenario: &str) {
    let sleeping =
        r#"sleep 2147483647 & echo $! > target/sleeper.pid; echo waiting for child; wait "$!""#;
    let waiting = match scenario {
        "run" => format!("check = '{sleeping}'\nunavailable_exit = 75\n"),
        "requirement" => {
            format!("check = 'touch target/unexpected'\nrequires = ['{sleeping}']\n")
        }
        "preparation" => format!(
            "check = 'touch target/unexpected'\nbuild_prepare = '{sleeping}'\nbuilds = 'fixture preparation'\n"
        ),
        "publisher" => {
            repo.write(
                "leaf/src/lib.rs",
                r#"
#[test]
fn wait_for_child() {
    println!("publisher is starting");
    // Exercise a slow test-process startup before there is a child to reap.
    std::thread::sleep(std::time::Duration::from_millis(5500));
    let mut child = std::process::Command::new("sleep").arg("2147483647").spawn().unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::write(root.join("target/sleeper.tmp"), child.id().to_string()).unwrap();
    println!("waiting for child");
    std::fs::rename(root.join("target/sleeper.tmp"), root.join("target/sleeper.pid")).unwrap();
    child.wait().unwrap();
}
"#,
            );
            "check = 'cargo test --offline -p leaf --lib -- --nocapture'\nbuilds = 'fixture publisher'\nexclusive = ['cache:fixture']\npublishes = 'cache:fixture'\n".into()
        }
        _ => panic!("unknown fixture scenario"),
    };
    let reader = if scenario == "publisher" {
        r#"
---
check = "touch target/unexpected # reader"
gate = false
paths = ["leaf"]
prebuilt = ["cache:fixture"]
"#
    } else {
        ""
    };
    repo.write_units(&format!(
        r#"
---
check = "true # first"
gate = false
paths = ["leaf"]
hourly_seconds = 30.0
---
{waiting}
gate = false
paths = ["leaf"]
hourly_seconds = 20.0
---
check = "true # third"
gate = false
paths = ["leaf"]
hourly_seconds = 10.0
{reader}
"#
    ));
    repo.commit();
}

#[test]
fn a_nested_guard_without_completion_names_the_missing_event() {
    let repo = Repo::new();
    let guard =
        super::artifacts::Guard::new(repo.directory.path(), repo.cache.path(), true, 1).unwrap();
    let executable = std::env::current_exe().unwrap().to_string_lossy().replace('\'', "'\\''");
    let seed = "hourly::regressions_tests::nested_guard_never_completes";
    let command = format!("'{executable}' --ignored --exact {seed}");
    let error = nested_guard(&guard, &command, seed, std::time::Duration::from_secs(3), || false)
        .err()
        .unwrap();
    assert!(error.contains("nested guard completion was not published"), "{error}");
    assert!(error.contains("1 separate groups recorded, 0 left for the parent to stop"), "{error}");
    println!("{error}");
}

#[test]
#[ignore = "subprocess entry for the missing nested-guard event"]
fn nested_guard_never_completes() {
    let root = std::env::current_dir().unwrap();
    let _ = crate::process::shell(
        &root,
        "sleep 60",
        std::time::Instant::now() + crate::tests::FIXTURE_WAIT,
    );
}

#[test]
#[ignore = "runs selected real platform rows through the hourly dispatcher"]
fn dispatch_real_rows() {
    let filter = std::env::var("EXACT_LOOP_TEST_ROWS").expect("name the check(s), separated by |");
    let names: Vec<_> = filter.split('|').collect();
    assert!(dispatch_named_rows(&names).iter().all(|c| c.status == "passed"));
}

fn dispatch_named_rows(names: &[&str]) -> Vec<super::Command> {
    use super::{commands_for, parallel, Instant};

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    let mut commands: Vec<_> = commands_for(&units, crate::units::Platform::Macos)
        .into_iter()
        .filter(|c| names.iter().any(|name| !name.is_empty() && c.command.contains(name)))
        .collect();
    assert_eq!(commands.len(), names.len(), "select each named row once");
    for command in &mut commands {
        command.status = "not_started".into();
    }
    assert!(!parallel(
        root,
        &units,
        &mut commands,
        Instant::now(),
        3,
        1,
        super::ProcessorClass::detect(root)
    ));
    for command in &commands {
        println!("{}", serde_json::to_string(command).unwrap());
    }
    commands
}

#[test]
#[ignore = "builds the optimized linking row through the real dispatcher"]
fn dispatch_linking_rows_own_their_outputs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let paths = [
        "core-host-stripped",
        "all-host-stripped",
        "calls-host-stripped",
        "hostseam-hello.plan",
        "hostseam-hello.sites",
    ];
    let modified = |name: &str| {
        root.join("target").join(name).metadata().and_then(|file| file.modified()).ok()
    };
    let before = paths.map(modified);
    let commands = dispatch_named_rows(&["-p exact-engine-interim --test linking"]);
    let written: Vec<_> = paths
        .into_iter()
        .zip(before)
        .filter_map(|(name, time)| (modified(name) != time).then_some(name))
        .collect();
    assert!(written.is_empty(), "linking rows wrote shared files: {written:?}");
    let [interim] = commands.as_slice() else {
        panic!("the linking row must run");
    };
    assert!(interim.resources.is_empty());
    assert_eq!(interim.status, "passed");
}

#[path = "cargo_admission_tests.rs"]
mod cargo_admission;
