use super::*;

fn table(repo: &Repo, rows: &[(&str, u64)]) {
    let text = rows
        .iter()
        .map(|(check, budget)| {
            format!(
                "---\ncheck = {check:?}\ngate = true\npackage = \"leaf\"\nbudget_ms = {budget}\n"
            )
        })
        .collect::<String>();
    repo.write_units(&text);
    repo.commit();
    let previous =
        fs::read_to_string(repo.directory.path().join("leaf/edit.txt")).unwrap_or_default();
    repo.write("leaf/edit.txt", &format!("{previous}changed\n"));
}

#[test]
#[cfg(unix)]
fn a_spawn_at_the_open_file_limit_reports_a_machine_failure() {
    descriptor_limit("a_spawn_at_the_open_file_limit_reports_a_machine_failure", false);
}

#[test]
#[cfg(unix)]
fn a_test_spawn_at_the_open_file_limit_keeps_the_completed_build() {
    descriptor_limit("a_test_spawn_at_the_open_file_limit_keeps_the_completed_build", true);
}

#[cfg(unix)]
fn descriptor_limit(test: &str, after_build: bool) {
    const CHILD: &str = "EXACT_LOOP_OPEN_FILES_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let groups = FixtureGroups::new();
        let test = format!("tests::budgets::{test}");
        let mut launch = command(std::env::current_exe().unwrap());
        launch
            .args(["--exact", &test, "--nocapture"])
            .env(CHILD, "1")
            .env("EXACT_LOOP_FIXTURE_GROUPS", groups.path());
        let output = process::program(launch, Instant::now() + FIXTURE_WAIT).unwrap();
        assert!(!output.timed_out, "descriptor-limit fixture did not exit: {}", output.log);
        assert!(output.success && output.log.contains("1 passed; 0 failed"), "{}", output.log);
        return;
    }
    let repo = Repo::new();
    let check = if after_build { "cargo test -p leaf --lib" } else { "touch target/unexpected" };
    table(&repo, &[(check, 1000), ("touch target/later", 2000)]);
    let mut build_ran = false;
    let verdict = crate::gate::gate_with(&repo.options(), |root, command, remaining| {
        if after_build && !build_ran {
            assert_eq!(command, "cargo test -p leaf --lib --no-run");
            let output = process::shell(root, command, Instant::now() + remaining)?;
            assert!(output.success, "{}", output.log);
            build_ran = true;
            return Ok(output);
        }
        assert_eq!(command, check);
        let mut limits: libc::rlimit = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) }, 0);
        let original = limits;
        limits.rlim_cur = 64;
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) }, 0);
        let mut held = Vec::new();
        let result = process::shell_until(root, command, || {
            loop {
                match fs::File::open("/dev/null") {
                    Ok(file) => held.push(file),
                    Err(error) => {
                        assert_eq!(error.raw_os_error(), Some(libc::EMFILE));
                        break;
                    }
                }
            }
            false
        });
        drop(held);
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &original) }, 0);
        result
    });
    assert!(!verdict.passed);
    assert_eq!(verdict.failures.len(), 1, "{verdict:?}");
    let failure = &verdict.failures[0];
    assert_eq!(failure.unit, "machine", "{failure:?}");
    assert_eq!(failure.reason, "machine-limit: open-file limit reached at 64; raise the limit");
    assert_eq!(verdict.not_started.len(), 2);
    let stopped = &verdict.not_started[0];
    assert_eq!(stopped.unit, "row-000");
    assert_eq!(stopped.command, check);
    assert_eq!(verdict.not_started[1].unit, "row-001");
    assert_eq!(build_ran, after_build);
    if after_build {
        assert_eq!(stopped.reason, format!("test step unstarted: {}", failure.reason));
        assert!(verdict.cost.build_seconds > 0.0);
    } else {
        assert_eq!(stopped.reason, failure.reason);
    }
    assert_eq!(verdict.cost.units_run, usize::from(after_build), "{verdict:?}");
    assert_eq!(verdict.unit_times.len(), usize::from(after_build));
    assert_eq!(verdict.cost.test_seconds, 0.0);
    assert_eq!(repo.receipts(), 0);
    for path in ["target/unexpected", "target/later"] {
        assert!(!repo.directory.path().join(path).exists());
    }
}

#[test]
fn a_build_timeout_names_the_shared_allowance_and_unreached_test_phase() {
    build_timeout(true);
}

#[test]
fn a_build_that_never_publishes_readiness_names_the_missing_event() {
    build_timeout(false);
}

fn build_timeout(publish: bool) {
    let repo = Repo::new();
    repo.write(
        "leaf/build.rs",
        r#"fn main() {
    println!("cargo:rerun-if-changed=delay.txt");
    if let Ok(mode) = std::fs::read_to_string("delay.txt") {
        std::fs::write("../target/build-ran", "started").unwrap();
        if mode == "ready" {
            std::fs::write("../target/delay.txt.ready", "ready").unwrap();
        }
        loop { std::thread::park(); }
    }
}
"#,
    );
    repo.write_units(
        r#"---
check = "cargo test -p leaf --lib"
gate = true
package = "leaf"
paths = ["."]
budget_ms = 100
---
check = "true # later"
gate = true
package = "leaf"
budget_ms = 200
"#,
    );
    repo.commit();
    repo.command(&["cargo", "test", "-p", "leaf", "--lib", "--offline", "--no-run"]);
    repo.write("leaf/delay.txt", if publish { "ready" } else { "silent" });
    let ready = repo.directory.path().join("target/delay.txt.ready");
    let mut options = repo.options();
    options.build_budget = Duration::from_millis(1000);
    let mut calls = 0;
    let verdict = crate::gate::gate_with(&options, |root, command, allowance| {
        calls += 1;
        assert_eq!(allowance, options.build_budget);
        let bound = if publish { FIXTURE_WAIT } else { Duration::from_secs(3) };
        let mut output = shell_until_ready(root, command, &ready, "build readiness", bound)?;
        assert!(output.timed_out);
        output.elapsed_ms = allowance.as_millis() as u64;
        Ok(output)
    });
    assert_eq!(calls, 1);
    if !publish {
        let reasons: Vec<_> = verdict.failures.iter().map(|f| f.reason.as_str()).collect();
        assert!(
            reasons.iter().any(|reason| reason.contains("build readiness was not published")),
            "{reasons:?}"
        );
        println!("{reasons:?}");
        assert!(!verdict.passed);
        assert!(repo.directory.path().join("target/build-ran").is_file());
        assert_eq!(repo.receipts(), 0);
        return;
    }
    let unit = "row-000";
    let failure = verdict.failures.iter().find(|failure| failure.unit == unit).unwrap();
    let elapsed = (verdict.cost.build_seconds * 1000.0).round() as u64;
    println!("{}", failure.reason);
    assert!(!verdict.passed);
    assert!(verdict.build_budget_exceeded);
    assert_eq!(failure.command, "cargo test -p leaf --lib --no-run");
    assert_eq!(
        failure.reason.lines().next().unwrap(),
        format!("budget-exceeded: shared build budget of 1000 ms exhausted after {elapsed} ms of build time while building {unit}; test result unavailable; increase --build-budget-ms or reduce this build"),
    );
    assert!(failure.reason.contains("Compiling leaf"), "{}", failure.reason);
    assert_eq!(elapsed, 1000);
    assert_eq!(verdict.cost.test_seconds, 0.0);
    assert_eq!(verdict.not_started.len(), 1);
    assert_eq!(verdict.not_started[0].unit, "row-001");
    assert_eq!(repo.receipts(), 0);
}

#[test]
fn a_wall_bound_stop_retains_the_childs_last_line() {
    let repo = Repo::new();
    let check =
        "(printf 'checking dispatcher fixtures\\n' && touch target/unit-ready && sleep 30) & wait";
    table(&repo, &[(check, 200)]);
    let ready = repo.directory.path().join("target/unit-ready");
    let mut options = repo.options();
    options.budget = Duration::from_secs(300);
    let verdict = crate::gate::gate_with(&options, |root, command, allowance| {
        let deadline = Instant::now() + FIXTURE_WAIT;
        let short_bound = Duration::from_millis(10);
        let mut ready_since = None;
        let mut output = process::shell_until(root, command, || {
            Instant::now() >= deadline
                || ready.is_file()
                    && ready_since.get_or_insert_with(Instant::now).elapsed() >= short_bound
        })?;
        assert!(output.timed_out && ready_since.is_some(), "{}", output.log);
        // Charge the real stop as a per-unit overrun without waiting for the full allowance.
        output.elapsed_ms = allowance.as_millis() as u64 + 1;
        Ok(output)
    });
    assert!(!verdict.passed && repo.receipts() == 0, "{verdict:?}");
    assert_eq!(verdict.failures.len(), 1, "{verdict:?}");
    let failure = &verdict.failures[0];
    assert_eq!(failure.command, check);
    let explains_stop = |reason: &str| {
        reason.starts_with("unit-budget-exceeded:")
            && reason.contains("processor figure excludes children still running")
            && reason.lines().any(|line| line == "checking dispatcher fixtures")
    };
    println!("{}", failure.reason);
    assert!(explains_stop(&failure.reason), "{}", failure.reason);
    let seed = failure.reason.replace("\nchecking dispatcher fixtures", "");
    assert!(!explains_stop(&seed), "a refusal without the child output passed");
}

#[test]
fn hard_processor_miss_passes_on_confirmation_and_writes_a_receipt() {
    processor_confirmation((50, 3), true);
}

#[test]
fn two_hard_processor_readings_refuse_with_both_dependency_counts() {
    processor_confirmation((6_226, 3), false);
}

#[cfg(unix)]
#[test]
#[ignore = "uses just over five seconds of processor time on one core"]
fn real_processor_overrun_is_retried_after_the_other_units() {
    const CHILD: &str = "EXACT_LOOP_FIXTURE_CONFIRMATION_CPU";
    if std::env::var_os(CHILD).is_some() {
        let cpu = || {
            let mut reading = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            assert_eq!(
                unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut reading) },
                0
            );
            reading.tv_sec as u64 * 1_000_000_000 + reading.tv_nsec as u64
        };
        let end = cpu() + 5_100_000_000;
        while cpu() < end {
            std::hint::spin_loop();
        }
        return;
    }

    let repo = Repo::new();
    let target = repo.directory.path().join("target");
    fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), target.join("runner")).unwrap();
    let check = format!(
        "printf x >> target/runs; if test ! -f target/later; then {CHILD}=1 target/runner --ignored --exact tests::budgets::real_processor_overrun_is_retried_after_the_other_units; fi"
    );
    table(&repo, &[(&check, 200), ("touch target/later", 300)]);
    let verdict = crate::gate::gate_with(&repo.options(), |root, command, allowance| {
        process::shell(root, command, Instant::now() + allowance)
    });
    assert!(verdict.passed, "{verdict:?}");
    assert_eq!(fs::read(repo.directory.path().join("target/runs")).unwrap(), b"xx");
    assert_eq!(repo.receipts(), 2);
    let miss = &verdict.budget_misses[0];
    let confirmation = miss.confirmation.as_ref().unwrap();
    assert!(miss.observed_ms > 5000 && confirmation.observed_ms <= 5000, "{miss:?}");
    println!("{}", confirmation.reason);
}

#[test]
fn identical_commands_share_one_confirmation_and_a_verdict() {
    for second_ms in [50, 6000] {
        let repo = Repo::new();
        let check = "printf x >> target/runs";
        let rows = ["leaf", "app"]
            .map(|package| format!("---\ncheck = {check:?}\ngate = true\npackage = {package:?}\npaths = ['leaf/edit.txt']\nbudget_ms = 100\n"))
            .concat();
        repo.write_units(&rows);
        repo.commit();
        repo.write("leaf/edit.txt", "changed\n");
        fs::create_dir_all(repo.directory.path().join("target")).unwrap();
        let mut calls = 0;
        let verdict = crate::gate::gate_with(&repo.options(), |root, command, allowance| {
            let mut output = process::shell(root, command, Instant::now() + allowance)?;
            calls += 1;
            output.cpu_ms = if calls == 1 { 6000 } else { second_ms };
            Ok(output)
        });
        assert_eq!(calls, 2, "{verdict:?}");
        assert_eq!(verdict.budget_misses.len(), 1);
        if second_ms == 50 {
            assert!(verdict.passed, "{verdict:?}");
            assert_eq!(verdict.passed_units.len(), 2);
            assert_eq!(repo.receipts(), 2);
        } else {
            assert!(!verdict.passed, "{verdict:?}");
            assert_eq!(verdict.failures.len(), 2);
            assert_eq!(verdict.failures[0].reason, verdict.failures[1].reason);
            assert_eq!(repo.receipts(), 0);
        }
    }
}

fn processor_confirmation((second_ms, second_files): (u64, usize), passes: bool) {
    let repo = Repo::new();
    let check = "mkdir -p target/fixture/deps; if test -f target/later; then touch target/fixture/deps/b target/fixture/deps/c; else touch target/fixture/deps/a; fi; printf x >> target/runs";
    let later = "touch target/later";
    table(&repo, &[(check, 200), (later, 300)]);
    let mut options = repo.options();
    options.budget = Duration::from_secs(300);
    let start = Instant::now();
    let verdict = crate::gate::gate_with(&options, |root, command, allowance| {
        let confirming = root.join("target/later").is_file();
        let mut output = process::shell(root, command, Instant::now() + allowance)?;
        if command == check {
            output.cpu_ms = if confirming { second_ms } else { 5_125 };
        }
        Ok(output)
    });
    println!("overruns=1 executions={} wall={:?}", verdict.cost.units_run, start.elapsed());
    assert_eq!(fs::read(repo.directory.path().join("target/runs")).unwrap(), b"xx");
    assert_eq!(verdict.passed, passes, "{verdict:?}");
    assert_eq!(verdict.cost.units_run, 3);
    assert_eq!(repo.receipts(), 1 + usize::from(passes));
    let json = serde_json::to_value(&verdict).unwrap();
    let misses = json["budget_misses"].as_array().unwrap();
    assert_eq!(misses.len(), 1, "{json}");
    let miss = &misses[0];
    assert_eq!(miss["observed_ms"], 5_125);
    assert_eq!(miss["deps_files"], 1);
    assert_eq!(miss["confirmation"]["observed_ms"], second_ms);
    assert_eq!(miss["confirmation"]["deps_files"], second_files);
    if passes {
        assert_eq!(repo.gate().cost.units_reused, 2);
    } else {
        let reason = &verdict.failures[0].reason;
        assert!(reason.starts_with("unit-budget-exceeded:"), "{reason}");
        for text in ["5125 ms", "1 files", "6226 ms", "3 files"] {
            assert!(reason.contains(text), "{reason}");
        }
        println!("{reason}");
    }
}

// The blocking unit skips `hourly::`; this fixture runs 296 commands.
mod hourly {
    use super::*;

    #[test]
    fn processor_confirmation_work_counts_only_commands_over_the_hard_bound() {
        for size in [8, 64] {
            let repo = Repo::new();
            let checks: Vec<_> =
                (0..size).map(|i| format!("printf '{i}\\n' >> target/runs")).collect();
            let rows: Vec<_> = checks.iter().map(|check| (check.as_str(), 100)).collect();
            table(&repo, &rows);
            let marker = repo.directory.path().join("target/runs");
            for (hard, seed) in [(0, false), (4, false), (0, true)] {
                let mut options = repo.options();
                options.remeasure = Some("all".into());
                if marker.exists() {
                    fs::remove_file(&marker).unwrap();
                }
                fs::create_dir_all(marker.parent().unwrap()).unwrap();
                let start = Instant::now();
                let mut work = crate::work::Work::default();
                work.seed_extra_confirmations = seed;
                let report = crate::gate::run_gate(
                    &options,
                    |root, command, allowance, _| {
                        let mut output = process::shell(root, command, Instant::now() + allowance)?;
                        if checks[..hard].iter().any(|check| check == command) {
                            output.cpu_ms = 6_000;
                        }
                        Ok(output)
                    },
                    std::rc::Rc::new(work),
                    crate::gate::Invocation::Fixture,
                );
                let executions = fs::read_to_string(&marker).unwrap();
                let count = executions.lines().count();
                println!(
                    "units={size} overruns={hard} seed={seed} executions={count} wall={:?}",
                    start.elapsed()
                );
                assert_eq!(count == size + hard, !seed);
                if seed {
                    assert_eq!(count, 2 * size);
                    continue;
                }
                for i in 0..size {
                    assert_eq!(
                        executions.lines().filter(|line| *line == i.to_string()).count(),
                        1 + usize::from(i < hard)
                    );
                }
                assert_eq!(
                    report.diagnostics.iter().any(|text| text.starts_with("machine-load:")),
                    hard > 3
                );
                let verdict = report.verdict;
                assert_eq!(verdict.passed, hard == 0, "{verdict:?}");
                assert_eq!(verdict.failures.len(), hard, "{verdict:?}");
                assert_eq!(verdict.budget_misses.len(), hard, "{verdict:?}");
            }
        }
    }
}

#[test]
fn busy_budget_misses_pass_once_and_hard_bounds_and_test_failures_refuse_receipts() {
    for (cpu, wall, success, passes) in [
        (201, 201, true, true),
        (1000, 5000, true, true),
        (6000, 120001, true, false),
        (100, 120001, true, false),
        (201, 201, false, false),
        (6000, 201, false, false),
    ] {
        let repo = Repo::new();
        table(&repo, &[("true # measured", 200)]);
        let mut options = repo.options();
        options.budget = Duration::from_secs(300);
        let mut calls = 0;
        let verdict = crate::gate::gate_with(&options, |_, _, _| {
            calls += 1;
            Ok(process::Output {
                success,
                timed_out: false,
                code: Some(if success { 0 } else { 7 }),
                log: "seeded failure".into(),
                elapsed_ms: wall,
                cpu_ms: cpu,
            })
        });
        assert_eq!(verdict.passed, passes, "{verdict:?}");
        assert_eq!(calls, 1);
        assert_eq!(repo.receipts(), usize::from(passes));
        let json = serde_json::to_value(&verdict).unwrap();
        let misses = json["budget_misses"].as_array().expect("budget misses are recorded");
        assert_eq!(misses.len(), usize::from(cpu > 200));
        if !success {
            assert!(verdict.failures[0].reason.starts_with("unit-failed:"), "{verdict:?}");
        }
        if cpu > 200 {
            assert_eq!(misses[0]["observed_ms"], cpu);
            assert_eq!(misses[0]["measured_ms"], 200);
            assert_eq!(misses[0]["budget_ms"], 200);
        }
        if passes {
            assert_eq!(repo.gate().cost.units_reused, 1);
        }
    }
}

#[test]
fn hourly_smallest_of_three_refuses_only_sustained_growth_and_never_masks_failure() {
    for (readings, fails) in
        [([201, 202, 203], true), ([201, 200, 203], false), ([0, 200, 203], true)]
    {
        let repo = Repo::new();
        table(&repo, &[("true # hourly reading", 200)]);
        let mut samples = Vec::new();
        let (record, _) = crate::hourly::hourly_with(
            repo.directory.path(),
            repo.cache.path(),
            |_, command, _| {
                let ms = if command == "true # hourly reading" {
                    let ms = readings[samples.len()];
                    samples.push(ms);
                    ms
                } else {
                    1
                };
                Ok(process::Output {
                    success: ms != 0,
                    timed_out: false,
                    code: Some(if ms == 0 { 7 } else { 0 }),
                    log: "seeded failure".into(),
                    elapsed_ms: ms,
                    cpu_ms: ms,
                })
            },
        )
        .unwrap();
        assert_eq!(record.passed, !fails, "{record:?}");
        assert_eq!(samples.len(), 3);
        assert_eq!(repo.receipts(), 0);
    }
}

#[test]
fn one_path_over_budget_is_named_hourly_relief_passes_and_wide_is_only_reported() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = 'true # own'\ngate = true\nbudget_ms = 16000\npackage = 'leaf'\n---\ncheck = 'true # dependent'\ngate = true\nbudget_ms = 15000\npackage = 'app'\nblock_on_dependency_change = true\n");
    let units = repo.units();
    let error = units.budget_report().1.join("\n");
    assert!(repo
        .gate()
        .failures
        .iter()
        .any(|f| f.reason.contains("leaf: blocking measurements sum to 31000 ms")));
    assert!(
        error.contains("leaf") && error.contains("31000 ms") && error.contains("dependent"),
        "{error}"
    );
    repo.write_units(
        &repo
            .units_text()
            .replace("block_on_dependency_change = true", "block_on_dependency_change = false"),
    );
    let units = repo.units();
    assert!(units.budget_report().1.is_empty());
    let summary = units.budget_report().0;
    assert_eq!(summary.wide_ms, 32000);
    assert_eq!(summary.count, 3);
    assert_eq!(summary.median_ms, 15000.0);
    let selected = units.select(&["leaf".into()].into(), |_| false, false, None);
    assert!(selected
        .hourly
        .iter()
        .any(|(i, reason)| units.units[*i].package.as_deref() == Some("app")
            && reason.contains("depends on changed package leaf")));
    let mut options = repo.options();
    options.all = true; // A row edit is narrow; request the wide arithmetic case explicitly.
    let wide = gate(&options);
    assert!(wide.passed && wide.widened.is_some(), "{wide:?}");
    assert_eq!(wide.checks.unwrap().budgets.unwrap().wide_ms, 32000);
    repo.write_units("---\ncheck = 'true'\ngate = true\npackage = 'leaf'\n");
    assert!(repo.gate().failures.iter().any(|f| f.reason.contains("budget_ms")));
}

#[test]
fn sleep_and_a_processor_budget_under_contention_pass() {
    let repo = Repo::new();
    table(&repo, &[("sleep 0.1", 50)]);
    let sleeper = repo.gate();
    assert!(sleeper.passed && sleeper.cost.units_run == 1, "{sleeper:?}");
    let invoked = std::cell::Cell::new(false);
    table(&repo, &[("i=0; while [ $i -lt 1000 ]; do i=$((i+1)); done", 500)]);
    let verdict = crate::gate::gate_with(&repo.options(), |root, command, remaining| {
        invoked.set(true);
        let mut competitor = crate::test_environment::command("python3");
        competitor.args([
            "-c",
            "import pathlib,sys,time; pathlib.Path(sys.argv[1]).touch(); end=time.monotonic()+1\nwhile time.monotonic()<end: pass\ntime.sleep(60)",
            "target/competitor-ready",
        ]).current_dir(root);
        let ready = root.join("target/competitor-ready");
        let mut output = None;
        let deadline = Instant::now() + FIXTURE_WAIT;
        let load = process::run_until(
            competitor,
            || {
                if ready.exists() && output.is_none() {
                    output = Some(process::shell(root, command, Instant::now() + remaining));
                    return true;
                }
                Instant::now() >= deadline
            },
            true,
        )?;
        let output = output
            .ok_or_else(|| format!("competitor readiness was not published: {}", load.log))?;
        if let Ok(o) = &output {
            println!("CONTENTION processor={} ms wall={} ms", o.cpu_ms, o.elapsed_ms);
        }
        output
    });
    assert!(verdict.passed && invoked.get(), "{verdict:?}");
}

#[test]
fn parallel_scheduling_declarations_are_refused() {
    let repo = Repo::new();
    for extra in ["parallelism = 2\n---", "---\npriority = 1", "---\nresources = ['shared']"] {
        repo.write_units(&format!(
            "{extra}\ncheck = 'true'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n"
        ));
        assert!(repo.gate().failures.iter().any(|f| f.reason.contains("unknown field")));
    }
}

#[test]
fn overlapping_non_package_paths_are_bounded_and_identical_commands_count_once() {
    let repo = Repo::new();
    repo.write("data/child/input", "input");
    let rows = "---\ncheck = 'true # parent'\ngate = true\nbudget_ms = 16000\npaths = ['data']\n---\ncheck = 'true # child'\ngate = true\nbudget_ms = 15000\npaths = ['data/child']\n";
    repo.write_units(rows);
    let errors = repo.units().budget_report().1;
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("data/child: blocking measurements sum to 31000 ms"));
    repo.write_units(
        &rows.replace("gate = true\nbudget_ms = 15000", "gate = false\nbudget_ms = 15000"),
    );
    assert!(repo.units().budget_report().1.is_empty());
    let shared = rows
        .replace("true # child", "true # parent")
        .replace("paths = ['data/child']", "paths = ['data/child']\npackage = 'leaf'");
    repo.write_units(&shared.replace("15000", "16000"));
    assert!(repo.units().budget_report().1.is_empty());
    repo.write_units(&shared);
    assert!(repo.units().budget_report().1.iter().any(|e| e.contains("identical commands")));
}

#[test]
fn compound_tests_and_build_preparation_leave_only_execution_charged() {
    let repo = Repo::new();
    for (prepare, check, expected) in [
        ("cargo build -p leaf", "true", vec!["cargo build -p leaf", "true"]),
        ("true", "cargo build -p leaf", vec!["true", "cargo build -p leaf"]),
        (
            "true",
            "cargo test -p leaf && cargo test -p app",
            vec![
                "true",
                "cargo test -p leaf --no-run && cargo test -p app --no-run",
                "cargo test -p leaf && cargo test -p app",
            ],
        ),
    ] {
        repo.write_units(&format!("---\nprepare = {prepare:?}\ncheck = {check:?}\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n"));
        repo.commit();
        repo.write("leaf/edit.txt", check);
        let mut calls = Vec::new();
        let verdict = crate::gate::gate_with(&repo.options(), |_, command, _| {
            calls.push(command.to_owned());
            let building = command.contains("cargo build") || command.contains("--no-run");
            Ok(process::Output {
                success: true,
                timed_out: false,
                code: Some(0),
                log: String::new(),
                elapsed_ms: if building { 5000 } else { 1 },
                cpu_ms: if building { 5000 } else { 1 },
            })
        });
        assert!(verdict.passed, "{verdict:?}");
        assert_eq!(calls, expected);
        assert_eq!(verdict.cost.build_seconds, 5.0);
        assert!(verdict.cost.test_seconds <= 0.002);
    }
}

#[test]
fn measurements_bound_selections_and_explicit_rows_refuse_missing_readings() {
    let repo = Repo::new();
    let rows = "---\ncheck = 'true # one'\ngate = true\nbudget_ms = 20000\nmeasured_ms = 10000\npackage = 'leaf'\n---\ncheck = 'true # two'\ngate = true\nbudget_ms = 20000\nmeasured_ms = 10000\npackage = 'leaf'\n";
    repo.write_units(rows);
    assert!(repo.units().budget_report().1.is_empty());
    repo.write_units(&rows.replace("measured_ms = 10000", "measured_ms = 16000"));
    assert!(repo.units().budget_report().1.iter().any(|e| e.contains("32000 ms")));
    repo.write_unit_fixture(&rows.replace("measured_ms = 10000\n", ""), false);
    assert!(repo.gate().failures.iter().any(|f| f.reason.contains("needs measured_ms")));
}

#[test]
fn remeasurement_ignores_only_requested_receipts_and_records_the_over_budget_seed() {
    let repo = Repo::new();
    table(&repo, &[("true # leaf", 200)]);
    repo.write_units(&repo.units_text().replace("measured_ms = 200", "measured_ms = 100"));
    let mut options = repo.options();
    let output = |ms| process::Output {
        success: true,
        timed_out: false,
        code: Some(0),
        log: String::new(),
        elapsed_ms: ms,
        cpu_ms: ms,
    };
    let run = |options: &GateOptions, ms| crate::gate::gate_with(options, |_, _, _| Ok(output(ms)));
    let clean = run(&options, 100);
    assert!(clean.passed, "{clean:?}");
    assert_eq!(run(&options, 201).cost.units_reused, 1);
    options.remeasure = Some("app".into());
    assert_eq!(run(&options, 201).cost.units_reused, 1);
    options.remeasure = Some("leaf".into());
    assert!(run(&options, 200).passed); // Exactly twice the reading remains within its budget.
    let seed = run(&options, 201);
    assert!(seed.passed && seed.not_started.is_empty(), "{seed:?}");
    let json = serde_json::to_value(seed).unwrap();
    assert_eq!(json["budget_misses"][0]["observed_ms"], 201);
}

#[test]
fn a_prepare_miss_still_runs_the_declared_check_and_failure_never_earns_a_receipt() {
    for failing_check in [false, true] {
        let repo = Repo::new();
        table(&repo, &[("true", 200)]);
        let text = repo.units_text();
        repo.write_units(&text.replace("check =", "prepare = 'true'\ncheck ="));
        let mut calls = 0;
        let verdict = crate::gate::gate_with(&repo.options(), |_, command, _| {
            calls += 1;
            assert_eq!(command, "true");
            let success = calls == 1 || !failing_check;
            Ok(process::Output {
                success,
                timed_out: false,
                code: Some(if success { 0 } else { 7 }),
                log: "seeded check failure".into(),
                elapsed_ms: 201,
                cpu_ms: 201,
            })
        });
        assert_eq!(calls, 2, "a prepare miss cannot skip the check");
        assert_eq!(verdict.passed, !failing_check, "{verdict:?}");
        assert_eq!(repo.receipts(), usize::from(!failing_check));
        assert_eq!(verdict.budget_misses[0].observed_ms, 402);
    }
}

#[test]
fn nested_copy_changes_bound_ancestors_and_reuse_the_same_projection() {
    for (parent, child) in [("[[copy]]\n", "copy.verification"), ("", "verification")] {
        let repo = Repo::new();
        repo.write_units("---\ncheck = 'true # validator'\ngate = true\nwhole_tables = true\nbudget_ms = 1000\npaths = ['loop']\n");
        let rows = format!("{parent}check = 'true # parent'\ngate = true\nbudget_ms = 16000\npackage = 'leaf'\n[[{child}]]\ncheck = 'true # child'\ngate = true\nbudget_ms = 15000\npackage = 'app'\noracle = 'before'\n");
        repo.write("copied/fixture.toml", &rows);
        repo.commit();
        repo.write("copied/fixture.toml", &rows.replace("before", "after"));
        let units = repo.units();
        let trees = crate::gate::tree_id(repo.directory.path(), None).unwrap();
        let inputs = crate::receipt::Inputs::load_with(
            repo.directory.path(),
            (&trees.0, &trees.1),
            &BTreeSet::new(),
            &Default::default(),
            Instant::now() + Duration::from_secs(30),
            "main",
            &crate::work::Work::default(),
        )
        .unwrap();
        let selection = units.select(
            &["copied/fixture.toml".into()].into(),
            |_| false,
            false,
            Some(&inputs.changed_readers(&units)),
        );
        assert_eq!(units.budget_sum(&selection.gate), 32000);
        let (report, errors) = units.budget_report();
        let at = if parent.is_empty() { "verification[0]" } else { "copy[0].verification[0]" };
        assert!(errors.iter().any(|e| e.contains(at) && e.contains("32000")), "{errors:?}");
        assert!(report.largest.contains(&(format!("copied/fixture.toml#{at}"), 32000)));
        repo.write("copied/fixture.toml", &rows.replacen("gate = true", "gate = false", 1));
        assert!(repo.units().budget_report().1.is_empty());
    }
}

#[test]
fn hourly_format_drift_refuses_growth_and_errors_but_accepts_shrinkage() {
    for (count, error, passes) in [
        (79, false, true),
        (80, false, false),
        (78, false, true),
        (0, false, true),
        (1, true, false),
    ] {
        let repo = Repo::new();
        repo.write_units("---\ncheck = 'cargo fmt --all -- --check'\ngate = false\npaths = ['.']\nmax_format_files = 79\n");
        let (record, _) = crate::hourly::hourly_with(repo.directory.path(), repo.cache.path(), |_, command, _| {
            let fmt = command == "cargo fmt --all -- --check";
            let log = if fmt { (0..count).map(|n| format!("Diff in /tmp/fixture/f{n}.rs:1:\n error => refused,\n-old\n+new\nDiff in /tmp/fixture/f{n}.rs:9:\n-old\n+new\n")).collect::<String>() } else { String::new() };
            Ok(process::Output { success: !fmt || count == 0, timed_out: false, code: Some(if fmt && count > 0 {1} else {0}), log: format!("{log}{}", if error { "error: rustfmt failed" } else { "" }), elapsed_ms: 1, cpu_ms: 1 })
        }).unwrap();
        assert_eq!(record.passed, passes, "{record:?}");
    }
}

#[test]
fn failed_record_retention_removes_the_oldest_record() {
    let repo = Repo::new();
    table(&repo, &[("exit 7", 100)]);
    let retained = repo.cache.path().join("failed-qualifications");
    let oldest = repo.gate().record.unwrap();
    let oldest = repo.cache.path().join(oldest);
    // Make the oldest unambiguous even when this filesystem has coarse timestamps.
    fs::File::options()
        .write(true)
        .open(&oldest)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
        .unwrap();
    fs::write(retained.join("unrelated.json"), "{}").unwrap();
    for _ in 0..8 {
        let latest = repo.gate().record.unwrap();
        assert!(repo.cache.path().join(latest).is_file());
    }
    let records = fs::read_dir(&retained)
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            let name = name.to_str().unwrap();
            name.starts_with("gate-") && name.ends_with(".json")
        })
        .count();
    assert_eq!(records, 8);
    assert!(!oldest.exists());
    assert!(retained.join("unrelated.json").is_file());
}

#[test]
fn a_build_at_its_allowance_keeps_its_natural_status_and_charges_overshoot() {
    let mut readings = Vec::new();
    for (compile, elapsed_ms) in [(false, 101), (true, 100), (true, 101)] {
        let repo = Repo::new();
        table(&repo, &[("cargo test -p leaf --lib", 100)]);
        if !compile {
            repo.write("leaf/src/lib.rs", "compile_error!(\"fixture compiler diagnostic\");");
        }
        let mut options = repo.options();
        options.build_budget = Duration::from_millis(100);
        let mut commands = Vec::new();
        let verdict = crate::gate::gate_with(&options, |root, command, remaining| {
            commands.push(command.to_string());
            let mut output =
                process::shell(root, command, Instant::now() + Duration::from_secs(30))?;
            if command.ends_with("--no-run") {
                assert_eq!(remaining, Duration::from_millis(100));
                assert_eq!(output.success, compile, "{}", output.log);
                assert!(!output.timed_out);
                output.elapsed_ms = elapsed_ms;
            }
            Ok(output)
        });
        let reason = verdict.failures.first().map(|f| f.reason.as_str()).unwrap_or("");
        println!("compile={compile} elapsed={elapsed_ms} passed={} {reason}", verdict.passed);
        readings.push((verdict, commands, repo.receipts()));
    }
    let [(failure, failed_commands, failed_receipts), (exact, exact_commands, exact_receipts), (over, over_commands, over_receipts)] =
        readings.as_slice()
    else {
        unreachable!()
    };
    assert!(!failure.passed);
    assert_eq!(failed_commands.len(), 1);
    assert_eq!(*failed_receipts, 0);
    assert!(failure.failures[0].reason.starts_with("unit-failed:"));
    assert!(failure.failures[0].reason.contains("fixture compiler diagnostic"));
    assert!(exact.passed, "{exact:?}");
    assert_eq!(exact_commands.len(), 2);
    assert_eq!(*exact_receipts, 1);
    assert!(!over.passed, "a successful build exceeding the allowance passed: {over:?}");
    assert_eq!(over_commands.len(), 1);
    assert_eq!(*over_receipts, 0);
    assert!(over.failures[0].reason.starts_with("budget-exceeded:"));
    for (verdict, expected) in [(failure, false), (exact, false), (over, true)] {
        assert_eq!(serde_json::to_value(verdict).unwrap()["build_budget_exceeded"], expected);
    }
}

#[test]
fn a_receipt_write_failure_is_attributed_to_the_unit_that_ran() {
    let repo = Repo::new();
    let first = "true # receipt refused";
    let second = "true # receipt saved";
    table(&repo, &[(first, 100), (second, 200)]);
    let baseline = repo.gate();
    assert!(baseline.passed && baseline.cost.units_run == 2, "{baseline:?}");
    let receipts = repo.cache.path().join("receipts");
    let blocked = receipts.join(format!("{}.json", baseline.passed_units[0].key.hash));
    for entry in fs::read_dir(&receipts).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let verdict = crate::gate::gate_with(&repo.options(), |root, command, remaining| {
        let output = process::shell(root, command, Instant::now() + remaining)?;
        if command == first {
            assert!(output.success);
            fs::create_dir(&blocked).unwrap();
        }
        Ok(output)
    });
    assert!(!verdict.passed);
    assert_eq!(failed(&verdict), ["row-000"], "{verdict:?}");
    assert!(verdict.failures[0].reason.contains("cannot write receipt"));
    assert_eq!(verdict.cost.units_run, 2);
    assert!(verdict.not_started.is_empty(), "{verdict:?}");
    assert_eq!(ran(&verdict), [("row-001", false)]);
    assert_eq!(verdict.unit_times.len(), 2);
}

#[test]
fn selection_cli_prices_and_renders_with_one_projection() {
    let repo = Repo::new();
    table(&repo, &[("true", 100)]);
    let mut units = repo.units();
    let report = crate::measure::selection_report(&mut units, None).unwrap();
    assert_eq!(report["passed"], true, "{report}");
    assert_eq!(report["selections"].as_array().unwrap().len(), 3);
    assert_eq!(units.work.counts().projection_builds, 1);
    let mut seed = repo.units();
    seed.budget_report(); // The previous CLI built the projection again for its verdict.
    let duplicate = crate::measure::selection_report(&mut seed, None).unwrap();
    assert_eq!(duplicate, report);
    assert_eq!(seed.work.counts().projection_builds, 2);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_gate_records_a_mac_processor_overrun_without_refusing_the_unit() {
    let repo = Repo::new();
    table(&repo, &[("true # measured", 200)]);
    let real = gate(&repo.options());
    assert!(real.passed, "{real:?}");
    assert_eq!(real.cost.units_run, 1);

    let row = repo.units_text();
    for assignment in ["", "platform = 'macos'\n", "platform = 'linux'\nlinux_budget_ms = 200\n"] {
        repo.write_units(&format!("{row}{assignment}"));
        for (cpu_ms, elapsed_ms, success, budget_ms, reason) in [
            (6_000, 10, true, 300_000, None),
            (6_000, 120_001, true, 300_000, Some("unit-budget-exceeded:")),
            (6_000, 101, true, 100, Some("budget-exceeded:")),
            (6_000, 10, false, 300_000, Some("unit-failed:")),
        ] {
            let cache = tempfile::tempdir().unwrap();
            let mut options = repo.options();
            options.cache = cache.path().into();
            options.budget = Duration::from_millis(budget_ms);
            let report = crate::gate::run_gate(
                &options,
                |_, _, _, _| {
                    Ok(process::Output {
                        success,
                        timed_out: false,
                        code: Some(if success { 0 } else { 7 }),
                        log: "seeded output".into(),
                        cpu_ms,
                        elapsed_ms,
                    })
                },
                fixture_commands(Default::default()),
                crate::gate::Invocation::Qualification,
            );
            let verdict = report.verdict;
            assert_eq!(verdict.passed, reason.is_none(), "{verdict:?}");
            assert_eq!(verdict.budget_misses.len(), 1, "{verdict:?}");
            assert_eq!(verdict.budget_misses[0].observed_ms, cpu_ms);
            if let Some(reason) = reason {
                assert!(verdict.failures[0].reason.starts_with(reason), "{verdict:?}");
            }
        }
    }
}
