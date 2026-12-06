use super::*;

/// A passing fake reports the pass a successful Cargo test prints.
fn charged(success: bool, timed_out: bool, ms: u64) -> process::Output {
    let passed = "     Running unittests src/lib.rs (out/deps/leaf-0a1b)\ntest valid ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;\n";
    process::Output {
        success,
        timed_out,
        code: Some(if success { 0 } else { 1 }),
        log: if success { passed.into() } else { String::new() },
        elapsed_ms: ms,
        cpu_ms: ms,
    }
}

#[test]
fn a_pass_before_an_overrun_is_kept_and_resubmission_resumes() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n---\ncheck = \"false\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n");
    repo.commit();
    repo.write("leaf/edit.txt", "edit\n");
    let mut options = repo.options();
    options.budget = Duration::from_millis(10);
    let first = crate::gate::gate_with(&options, |_, command, remaining| {
        assert_eq!(remaining.as_millis(), if command == "true" { 10 } else { 9 });
        Ok(charged(command == "true", command == "false", if command == "true" { 1 } else { 9 }))
    });
    assert!(!first.passed, "{first:?}");
    assert_eq!(repo.receipts(), 1, "{first:?}");
    let next = crate::gate::gate_with(&options, |_, command, _| {
        assert_eq!(command, "false");
        Ok(charged(true, false, 1))
    });
    assert!(next.passed, "{next:?}");
    assert!(next
        .passed_units
        .iter()
        .any(|u| u.key.command == crate::receipt::component("true") && u.reused));
}

#[test]
fn a_slow_build_is_outside_the_fast_test_budget() {
    let repo = Repo::new();
    repo.write("leaf/edit.txt", "edit\n");
    let mut options = repo.options();
    options.budget = Duration::from_millis(10);
    let verdict = crate::gate::gate_with(&options, |_, command, remaining| {
        let build = command.ends_with("--no-run");
        assert_eq!(remaining, if build { options.build_budget } else { options.budget });
        Ok(charged(true, false, if build { 10_000 } else { 1 }))
    });
    assert!(verdict.passed, "{verdict:?}");
    assert_eq!(verdict.cost.build_seconds, 10.0);
    assert_eq!(verdict.cost.test_seconds, 0.001);
}

#[test]
fn compile_only_prepare_uses_the_shared_build_allowance() {
    let prepare = "env RUSTFLAGS='--cfg exact_native --cfg exact_typography --cfg exact_canvas_draw' cargo test -p exact-engine-interim -p exact-engine-api --lib --test field_input --test completions --no-run";
    for (build_limit_ms, should_pass) in [(180_000, true), (120_000, false)] {
        let repo = Repo::new();
        repo.write_units(&format!(
            "---\nprepare = {prepare:?}\ncheck = 'true'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n"
        ));
        repo.commit();
        repo.write("leaf/edit.txt", "edit\n");
        let mut options = repo.options();
        options.budget = Duration::from_secs(180);
        options.build_budget = Duration::from_millis(build_limit_ms);
        let mut steps = Vec::new();
        let verdict = crate::gate::gate_with(&options, |_, command, allowance| {
            steps.push((command.to_owned(), allowance));
            Ok(match command {
                command if command == prepare => {
                    process::Output { cpu_ms: 396_844, ..charged(true, false, 120_001) }
                }
                "true" => charged(true, false, 1),
                _ => panic!("unexpected command: {command}"),
            })
        });
        assert_eq!(verdict.passed, should_pass, "{:?}", verdict.failures);
        assert_eq!(verdict.build_budget_exceeded, !should_pass);
        assert_eq!(verdict.cost.build_seconds, 120.001);
        assert_eq!(verdict.unit_times[0].prerequisite_steps_ms, 120_001);
        assert_eq!(steps[0], (prepare.into(), options.build_budget));
        assert_eq!(repo.receipts(), usize::from(should_pass));
        if should_pass {
            assert_eq!(steps[1..], [("true".into(), Duration::from_secs(120))]);
            assert_eq!(verdict.cost.test_seconds, 0.001);
            assert_eq!(verdict.unit_times[0].measured_ms, 1);
        } else {
            assert_eq!(steps.len(), 1);
            assert_eq!(verdict.cost.test_seconds, 0.0);
            assert_eq!(verdict.unit_times[0].measured_ms, 0);
            assert_eq!(verdict.failures.len(), 1);
            assert_eq!(verdict.failures[0].command, prepare);
            assert!(verdict.failures[0].reason.starts_with(
                "budget-exceeded: shared build budget of 120000 ms exhausted after 120001 ms of build time"
            ));
        }
    }
}

#[test]
fn prepare_command_classification() {
    let mut unit = crate::units::Unit::default();
    unit.check = "true".into();
    for (prepare, only_builds) in [
        ("cargo build -p x", true),
        ("cargo test -p x --no-run", true),
        ("env RUSTFLAGS='--cfg a --cfg b' cargo test -p x --lib --no-run", true),
        ("env A=1 B=2 cargo build -p x", true),
        ("cargo test -p x -- --no-run", false),
        ("env RUSTFLAGS='--cfg a' cargo test -p x --lib -- --no-run", false),
        ("env RUSTFLAGS='--cfg a' cargo test -p x --lib", false),
        ("sh scripts/prepare-fixture", false),
        ("env A=1 cargo test -p x || echo --no-run", false),
        ("cargo build -p x && sh scripts/prepare-fixture", true),
    ] {
        assert_eq!(
            prepare.split(" && ").any(crate::gate::prepare_part_only_builds),
            only_builds,
            "{prepare}"
        );
        // Plain Cargo tests also qualify through the existing build derivation.
        let charges_build = only_builds || prepare == "cargo test -p x -- --no-run";
        unit.prepare = Some(prepare.into());
        let mut steps = Vec::new();
        crate::measure::reading(&Default::default(), &unit, |command, building, _| {
            steps.push((command.to_owned(), building));
            Ok(charged(true, false, 1))
        })
        .unwrap();
        assert_eq!(steps, [(prepare.into(), charges_build), ("true".into(), false)], "{prepare}");
    }
}

#[test]
fn compile_only_prepare_runs_unchanged_with_real_cargo() {
    let repo = Repo::new();
    repo.write(
        "leaf/src/lib.rs",
        "#[cfg(not(fixture_prepare))] compile_error!(\"missing prepare flags\");\n\
         #[cfg(not(test))] compile_error!(\"expected a test build\");\n\
         #[test] fn must_not_run() { panic!(\"prepare ran tests\"); }\n",
    );
    repo.write_units(
        "---\nprepare = \"env RUSTFLAGS='--cfg fixture_prepare' cargo test -p leaf --lib --no-run\"\ncheck = 'true'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n",
    );
    repo.commit();
    repo.write("leaf/edit.txt", "edit\n");
    let verdict = repo.gate();
    assert!(verdict.passed, "{verdict:?}");
    assert_eq!(verdict.cost.units_run, 1);
    assert!(verdict.unit_times[0].prerequisite_steps_ms > 0);
    assert_eq!(repo.receipts(), 1);
}

#[test]
fn a_slow_test_still_exceeds_the_test_budget() {
    let repo = Repo::new();
    repo.write("leaf/edit.txt", "edit\n");
    let mut options = repo.options();
    options.budget = Duration::from_millis(10);
    let verdict = crate::gate::gate_with(&options, |_, command, _| {
        let build = command.ends_with("--no-run");
        Ok(charged(build, !build, 10))
    });
    assert!(
        !verdict.passed && verdict.failures.iter().any(|f| f.reason.contains("budget-exceeded")),
        "{verdict:?}"
    );
    assert_eq!(repo.receipts(), 0);
}

#[test]
fn a_failing_build_reports_its_output_and_earns_no_receipt() {
    let repo = Repo::new();
    repo.write("leaf/src/lib.rs", "compile_error!(\"seeded build refusal\");\n");
    let verdict = repo.gate();
    assert!(!verdict.passed, "{verdict:?}");
    assert!(
        verdict
            .failures
            .iter()
            .any(|f| f.command.ends_with("--no-run") && f.reason.contains("seeded build refusal")),
        "{verdict:?}"
    );
    assert_eq!(repo.receipts(), 0);
}

#[test]
fn malformed_unit_tables_and_unselectable_hourly_rows_are_discovery_errors() {
    let repo = Repo::new();
    for table in [
        "[unit]\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npaths = [\"leaf\"]\n",
        "---\ncheck = \"true\"\ngate = false\n",
    ] {
        repo.write_units(table);
        let verdict = repo.gate();
        assert!(
            verdict.failures.iter().any(|f| f.unit == "discovery"
                && (f.reason.contains("loop/tables/units") || f.reason.contains("row-000:"))),
            "{verdict:?}"
        );
    }
}

#[test]
fn nonzero_exit_and_tree_write_are_both_reported() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = \"printf '// changed' >> leaf/src/lib.rs; exit 7\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n");
    let verdict = repo.gate();
    assert!(failed(&verdict).contains(&"tree-changed"), "{verdict:?}");
    assert!(
        verdict.failures.iter().any(|f| f.reason.contains("command exited nonzero")),
        "{verdict:?}"
    );
}

#[test]
fn an_empty_index_detects_same_stat_content_changes_and_tracked_ignored_files() {
    let repo = Repo::new();
    repo.write("target/tracked.txt", "before\n");
    repo.command(&["git", "add", "-f", "target/tracked.txt"]);
    repo.commit();
    let root = repo.directory.path();
    let path = root.join("leaf/src/lib.rs");
    let old = std::time::SystemTime::now() - Duration::from_secs(10);
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(old))
        .unwrap();
    repo.command(&["git", "config", "core.checkStat", "minimal"]);
    repo.command(&["git", "config", "core.trustctime", "false"]);
    repo.command(&["git", "add", "leaf/src/lib.rs"]);
    let before = crate::gate::tree_id(root, None).unwrap();
    let path = root.join("leaf/src/lib.rs");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    repo.write("leaf/src/lib.rs", &PASSING.replace("{ 1 }", "{ 2 }"));
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_ne!(before.0, crate::gate::tree_id(root, None).unwrap().0);
    repo.write("target/tracked.txt", "after\n");
    let after = crate::gate::tree_id(root, None).unwrap();
    let diff = crate::process::capture(
        root,
        &["git", "diff-tree", "-r", "--name-only", &before.0, &after.0],
        &[],
        None,
    )
    .unwrap();
    assert!(diff.contains("target/tracked.txt"), "{diff}");
}

#[test]
fn a_reused_run_reads_the_tree_again_before_its_verdict() {
    let repo = Repo::new();
    let marker = repo.cache.path().join("generated-once");
    let source = repo.directory.path().join("leaf/src/lib.rs");
    repo.write("generated.txt", "ok\n");
    repo.write_units("---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n");
    repo.write("loop/tables/revision.toml", &format!("[[generator]]\nname = \"edit-on-reuse\"\ncommand = [\"sh\", \"-c\", \"if test -e {}; then printf '// written' >> {}; else touch {}; fi\"]\noutputs = [\"generated.txt\"]\n", marker.display(), source.display(), marker.display()));
    repo.commit();
    repo.write("leaf/edit.txt", "edit\n");
    assert!(repo.gate().passed);
    let next = repo.gate();
    assert!(next.passed_units.iter().all(|p| p.reused), "{next:?}");
    assert!(failed(&next).contains(&"tree-changed"), "{next:?}");
}

#[test]
fn build_derivation_refuses_shell_programs_and_inserts_before_harness_arguments() {
    use crate::gate::build_command;
    for command in [
        "cargo nextest run",
        "cargo test -p leaf --no-run",
        "cargo test -p leaf --help",
        "cargo test -p leaf -h",
        "cargo test -p leaf --list",
        "cd leaf && cargo test",
        "cargo test -p leaf && true",
        "cargo test -p leaf; true",
        "cargo test -p $PACKAGE",
        "cargo test -p leaf\ntrue",
        "cargo test -p leaf > target/log",
    ] {
        assert_eq!(build_command(command), None, "{command}");
    }
    for command in ["cargo test -p leaf -- --nocapture", "cargo test -p leaf --doc -- --nocapture"]
    {
        assert_eq!(build_command(command), Some("cargo test -p leaf --no-run".into()));
    }
    let repo = Repo::new();
    repo.write_units("---\ncheck = \"cargo test -p leaf && true\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n",
    );
    let verdict = repo.gate();
    assert!(verdict.passed, "{verdict:?}");
    assert!(verdict
        .unit_times
        .iter()
        .any(|u| u.unit.ends_with("row-000") && u.build_seconds == 0.0));
}

#[test]
fn build_deadline_refuses_a_slow_build_with_its_output() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = \"cargo test -p leaf\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n");
    repo.commit();
    repo.write("leaf/edit.txt", "edit\n");
    let mut options = repo.options();
    options.build_budget = Duration::from_millis(10);
    let verdict = crate::gate::gate_with(&options, |_, command, remaining| {
        assert_eq!(command, "cargo test -p leaf --no-run");
        assert_eq!(remaining, options.build_budget);
        Ok(charged(false, true, 10))
    });
    assert!(
        !verdict.passed
            && verdict
                .failures
                .iter()
                .any(|f| f.command.ends_with("--no-run") && f.reason.contains("budget-exceeded")),
        "{verdict:?}"
    );
    assert_eq!(verdict.not_started.len(), 1, "{verdict:?}");
    assert_eq!(repo.receipts(), 0);
}

#[test]
fn a_build_finishing_on_its_last_poll_leaves_a_unit_failure_and_final_tree_read() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = \"cargo test -p leaf --lib\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n---\ncheck = \"cargo test -p leaf --tests\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n");
    repo.commit();
    repo.write("leaf/edit.txt", "edit\n");
    let mut options = repo.options();
    options.build_budget = Duration::from_millis(10);
    let mut calls = 0;
    let verdict = crate::gate::gate_with(&options, |_, _, _| {
        calls += 1;
        Ok(charged(true, false, if calls == 1 { 10 } else { 1 }))
    });
    assert_eq!(calls, 2, "{verdict:?}");
    assert_eq!(verdict.passed_units.len(), 1);
    assert_eq!(verdict.unit_times.len(), 2);
    assert!(
        verdict
            .failures
            .iter()
            .any(|f| f.unit.ends_with("row-001") && f.reason.contains("budget-exceeded")),
        "{verdict:?}"
    );
    assert!(!failed(&verdict).contains(&"discovery"));
    assert_eq!(verdict.not_started.len(), 1);
    assert!(verdict.overhead_seconds.contains_key("verification"));
}

#[test]
fn prepare_supplies_the_build_input_once_and_doctests_run_as_declared() {
    for flag in ["--lib", "--doc"] {
        let repo = Repo::new();
        let input = repo.directory.path().join("target/input.rs");
        fs::create_dir_all(input.parent().unwrap()).unwrap();
        let marker = repo.cache.path().join("prepared");
        repo.write(
            "leaf/src/lib.rs",
            "include!(\"../../target/input.rs\");\n/// ```\n/// leaf::value();\n/// ```\npub fn documented() {}\n#[test]\nfn valid() {\n    value();\n}\n",
        );
        repo.write_units(&format!(
            r#"---
prepare = "test ! -e {} && touch {} && echo 'pub fn value() {{}}' > {}"
check = "cargo test -p leaf {flag}"
gate = true
budget_ms = 1000
package = "leaf"
paths = ["."]
"#,
            marker.display(),
            marker.display(),
            input.display()
        ));
        repo.commit();
        repo.write("leaf/edit.txt", "edit\n");
        let verdict = repo.gate();
        assert!(verdict.passed, "{flag}: {verdict:?}");
        assert_eq!(verdict.cost.units_run, 1);
    }
}

#[test]
fn requirements_are_present_absent_or_refused_on_blocking_units() {
    let repo = Repo::new();
    repo.write("Cargo.toml", "[workspace]\nmembers = [\"leaf\"]\nresolver = \"2\"\n");
    repo.write_units("---\ncheck = \"true\"\ngate = false\npaths = [\"leaf\"]\nrequires = [\"command -v sh\", \"test -f leaf/src/lib.rs\"]\n---\ncheck = \"exit 9\"\ngate = false\npaths = [\"leaf\"]\nrequires = [\"command -v exact_missing_fixture_tool\", \"test -f leaf/missing\"]\n");
    let (record, _) = hourly::hourly_fixture(repo.directory.path(), repo.cache.path()).unwrap();
    assert!(record.commands.iter().any(|c| c.command == "true" && c.exit_code == Some(0)));
    let skipped = record.commands.iter().find(|c| c.command == "exit 9").unwrap();
    let json = serde_json::to_value(skipped).unwrap();
    assert_eq!(json["status"], "skipped");
    assert!(json["log_tail"].as_str().unwrap().contains("exact_missing_fixture_tool"));
    assert!(json["log_tail"].as_str().unwrap().contains("leaf/missing"));
    assert_eq!(skipped.exit_code, None);
    let mut options = repo.options();
    options.all = true;
    let verdict = gate(&options);
    let json = serde_json::to_value(&verdict).unwrap();
    assert_eq!(json["skipped"].as_array().unwrap().len(), 1, "{verdict:?}");
    repo.write_units("---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npaths = [\"leaf\"]\nrequires = [\"sh\"]\n",
    );
    assert!(Units::load(repo.directory.path(), None).err().unwrap().contains("blocking"));
}

#[test]
fn a_completed_check_at_the_test_deadline_earns_no_receipt() {
    let repo = Repo::new();
    repo.write("leaf/edit.txt", "edit\n");
    let mut options = repo.options();
    options.budget = Duration::from_millis(10);
    let verdict = crate::gate::gate_with(&options, |_, command, _| {
        Ok(charged(true, false, if command.ends_with("--no-run") { 1 } else { 10 }))
    });
    assert!(!verdict.passed, "{verdict:?}");
    assert_eq!(repo.receipts(), 0, "{verdict:?}");
}

#[test]
fn explicit_doctest_rows_refuse_executable_and_compile_fail_mutations() {
    for (seed, fixed) in [
        (
            "/// ```\n/// assert_eq!(1, 2);\n/// ```\npub fn example() {}\n",
            "/// ```\n/// assert_eq!(1, 1);\n/// ```\npub fn example() {}\n",
        ),
        (
            "/// ```compile_fail\n/// let value = 1;\n/// ```\npub fn example() {}\n",
            "/// ```compile_fail\n/// let value: u8 = \"wrong\";\n/// ```\npub fn example() {}\n",
        ),
    ] {
        let repo = Repo::new();
        repo.write_units("---\ncheck = 'cargo test -p leaf --doc'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n");
        repo.commit();
        repo.write("leaf/src/lib.rs", seed);
        let refused = repo.gate();
        assert!(!refused.passed && repo.receipts() == 0, "{refused:?}");
        assert!(refused
            .failures
            .iter()
            .any(|f| f.command == "cargo test -p leaf --doc" && f.reason.contains("test failed")));
        repo.write("leaf/src/lib.rs", fixed);
        assert!(repo.gate().passed);
        assert_eq!(repo.receipts(), 1);
    }
}
