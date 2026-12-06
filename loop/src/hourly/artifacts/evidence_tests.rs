use super::refuse_empty_tests;

const LIB: &str = "     Running unittests src/lib.rs (out/deps/leaf-0a1b2c3d4e5f6a7b)\n";
const SECOND: &str = "     Running tests/second.rs (out/deps/second-0a1b2c3d4e5f6a7b)\n";

fn passes(check: &str, log: &str) -> bool {
    let mut output = crate::process::Output {
        success: true,
        log: log.into(),
        code: Some(0),
        ..Default::default()
    };
    refuse_empty_tests(check, &mut output, true, &Default::default());
    assert_eq!(output.success, !output.log.contains("test-filter-empty"), "{}", output.log);
    output.success
}

fn run(tests: &[&str]) -> String {
    let mut log = format!("\nrunning {} tests\n", tests.len());
    for test in tests {
        log.push_str(&format!("test {test} ... ok\n"));
    }
    log + &format!("\ntest result: ok. {} passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s\n", tests.len())
}

#[test]
fn every_substring_filter_needs_its_own_passing_test() {
    let check = "cargo test -p leaf --lib -- pool::tests resident_tests::refused";
    let both = format!("{LIB}{}", run(&["pool::tests::reuse", "resident_tests::refused_plan"]));
    assert!(passes(check, &both));
    let one = format!("{LIB}{}", run(&["pool::tests::reuse", "pool::tests::evict"]));
    assert!(!passes(check, &one), "a filter that matched nothing earned a pass");
}

#[test]
fn skip_ignored_and_inline_harness_checks_need_a_pass() {
    let empty = run(&[]);
    for (check, header) in [
        ("cargo test -p leaf --lib -- --skip hourly_", LIB),
        ("cargo test -p leaf -- --skip hourly_", LIB),
        ("cargo test -p leaf --test second -- --ignored --nocapture", SECOND),
        ("cargo test -p leaf -- --ignored", SECOND),
        ("cargo test -p leaf --test=second", SECOND),
        ("cargo test -p leaf --tests", SECOND),
    ] {
        assert!(passes(check, &format!("{header}{}", run(&["kept"]))), "{check}");
        assert!(!passes(check, &format!("{header}{empty}")), "{check}: zero tests earned a pass");
    }
    for compile_only in ["cargo test -p leaf --lib --no-run", "cargo test -p leaf"] {
        assert!(passes(compile_only, "    Finished `test` profile target(s) in 0.01s\n"));
    }
}

#[test]
fn bun_counts_only_its_own_pass_lines() {
    let check = "bun test game/dev/tests/line.test.mjs";
    let printed = "x86_64-apple-darwin: unavailable on this machine; not a pass\n";
    assert!(passes(check, &format!("{printed}\n 41 pass\n 0 fail\nRan 41 tests across 1 file.\n")));
    assert!(!passes(check, &format!("{printed}\n 0 pass\n 1 skip\n")));
    assert!(!passes(check, printed), "a log without Bun's count earned a pass");
}

#[test]
fn inline_harness_names_select_their_own_summary() {
    let check = "cargo test -p leaf --test=second selected";
    let other = "     Running tests/other.rs (out/deps/other-0a1b2c3d4e5f6a7b)\n";
    assert!(passes(check, &format!("{SECOND}{}", run(&["selected"]))));
    assert!(!passes(check, &format!("{other}{}", run(&["selected"]))));
}

#[test]
fn only_explicitly_named_harnesses_need_their_own_pass() {
    let check = "cargo test -p leaf --lib --tests selected";
    let lib = run(&["selected"]);
    let empty = run(&[]);
    let doc = "   Doc-tests leaf\n";
    assert!(passes(check, &format!("{LIB}{lib}{SECOND}{empty}")), "implicit empty harness refused");
    assert!(!passes(check, &format!("{LIB}{empty}{SECOND}{lib}")), "empty named library passed");
    assert!(!passes(check, &format!("{SECOND}{lib}")), "absent named library passed");
    let documented = "cargo test -p leaf --doc selected";
    let doctest = run(&["src/lib.rs - selected (line 3)"]);
    assert!(passes(documented, &format!("{doc}{doctest}")));
    assert!(!passes(documented, &format!("{doc}{empty}")));
    let headers = [
        ("--bin leaf", "unittests src/main.rs (out/deps/leaf-0a1b2c3d4e5f6a7b)"),
        ("--bin tool-two", "unittests src/bin/tool-two.rs (out/deps/tool_two-0a1b)"),
        ("--example demo", "unittests examples/demo.rs (out/examples/demo-0a1b)"),
    ];
    for (selector, header) in headers {
        let check = format!("cargo test -p leaf --lib {selector} selected");
        let named = format!("     Running {header}\n");
        assert!(passes(&check, &format!("{LIB}{lib}{named}{lib}")), "{selector}");
        assert!(!passes(&check, &format!("{LIB}{lib}{named}{empty}")), "{selector}");
        assert!(
            !passes(&check, &format!("{LIB}{lib}{LIB}{lib}")),
            "{selector} matched the library"
        );
    }
}

#[test]
fn shell_wrapped_cargo_tests_need_the_evidence_a_bare_one_does() {
    let wrapped = "env CARGO_BUILD_JOBS=4 sh -c 'cargo test --manifest-path game/Cargo.toml -p leaf --lib missing -- --exact'";
    let steps = super::steps(wrapped).unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(
        (steps[0].assignments.as_slice(), &steps[0].words[..2]),
        (&["CARGO_BUILD_JOBS=4".to_owned()][..], &["cargo".to_owned(), "test".to_owned()][..])
    );
    assert!(super::needs_test_evidence(wrapped));
    assert!(!passes(wrapped, &format!("{LIB}{}", run(&[]))), "a wrapped empty filter passed");
    assert!(passes(wrapped, &format!("{LIB}{}", run(&["missing"]))));
    let joined = "sh -c 'cargo test -p leaf --lib && cargo test -p leaf --test second'";
    let steps = super::steps(joined).unwrap();
    let joins: Vec<_> = steps.iter().map(|step| step.joined.as_deref()).collect();
    assert_eq!(joins, [None, Some("&&")]);
    let finished = "    Finished `test` profile target(s) in 0.01s\n";
    let both = format!("{finished}{LIB}{}{finished}{SECOND}{}", run(&["a"]), run(&["b"]));
    assert!(passes(joined, &both));
    let second_empty = format!("{finished}{LIB}{}{finished}{SECOND}{}", run(&["a"]), run(&[]));
    assert!(!passes(joined, &second_empty), "the wrapped second harness ran nothing");
}

fn custom_targets() -> super::Targets {
    let target = |kind: &str, name: &str, source: &str| {
        serde_json::from_value::<crate::units::Target>(
            serde_json::json!({"kind": [kind], "name": name, "src_path": source}),
        )
        .unwrap()
    };
    let leaf = [
        target("lib", "leaf", "leaf/src/lib.rs"),
        target("bin", "publish", "leaf/src/publish.rs"),
        target("bin", "size", "leaf/examples/size.rs"),
        target("example", "stress", "leaf/tests/stress.rs"),
    ];
    super::Targets::new([("leaf", &leaf[..])])
}

#[test]
fn custom_path_binaries_and_examples_are_read_from_cargo_metadata() {
    let targets = custom_targets();
    let passes_with = |check: &str, log: &str, targets: &super::Targets| {
        let mut output =
            crate::process::Output { success: true, log: log.into(), ..Default::default() };
        refuse_empty_tests(check, &mut output, true, targets);
        output.success
    };
    let lib = format!("{LIB}{}", run(&[]));
    for (selector, header) in [
        ("--bin publish", "unittests src/publish.rs (out/deps/publish-0a1b)"),
        ("--bin size", "unittests examples/size.rs (out/deps/size-0a1b)"),
        ("--example stress", "unittests tests/stress.rs (out/examples/stress-0a1b)"),
    ] {
        let check = format!("cargo test -p leaf {selector} selected");
        let named = format!("     Running {header}\n{}", run(&["selected"]));
        assert!(passes_with(&check, &named, &targets), "{selector}");
        let empty = format!("     Running {header}\n{}", run(&[]));
        assert!(!passes_with(&check, &format!("{empty}{named}"), &targets), "{selector}");
        let library = format!("cargo test -p leaf --lib {selector} selected");
        assert!(!passes_with(&library, &format!("{lib}{named}"), &targets), "{selector}");
    }
    let publish = format!(
        "     Running unittests src/publish.rs (out/deps/publish-0a1b)\n{}",
        run(&["selected"])
    );
    let guessed = Default::default();
    assert!(!passes_with("cargo test -p leaf --bin publish selected", &publish, &guessed));
    assert!(passes_with("cargo test -p leaf --lib selected", &publish, &guessed));
    assert!(!passes_with("cargo test -p leaf --lib selected", &publish, &targets));
}

#[test]
fn named_harnesses_need_a_pass_without_a_filter() {
    let check = "cargo test -p leaf --test second --test third";
    let third = "     Running tests/third.rs (out/deps/third-0a1b2c3d4e5f6a7b)\n";
    assert!(passes(check, &format!("{SECOND}{}{third}{}", run(&["a"]), run(&["b"]))));
    let empty = format!("{SECOND}{}{third}{}", run(&["a"]), run(&[]));
    assert!(!passes(check, &empty), "a named harness with no passing test earned a pass");
    assert!(!passes(check, &format!("{SECOND}{}", run(&["a"]))), "an absent harness passed");
}

#[test]
fn printed_output_cannot_stand_for_libtest_or_bun_summaries() {
    let check = "cargo test -p leaf --test second -- --exact selected --nocapture --test-threads=1";
    let printed = "test result: FAILED. 0 passed; 1 failed; printed by the test";
    let log = format!("{SECOND}\nrunning 1 test\ntest selected ... printed line\n{printed}\nok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s\n");
    assert!(passes(check, &log), "a test's own output refused its pass");
    let failed = log.replace("\nok\n", "\nFAILED\n").replace(
        "test result: ok. 1 passed; 0 failed;",
        "test result: FAILED. 0 passed; 1 failed;",
    );
    assert!(!passes(check, &failed));
    let unfinished = log.replace("\nok\n", "\n");
    assert!(!passes(check, &unfinished), "a test with no result line earned its filter");
    let spoofed = format!("{SECOND}\nrunning 1 test\ntest other ... test result: ok. 1 passed; 0 failed;\nFAILED\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 2 filtered out\n");
    assert!(!passes(check, &spoofed), "a printed summary overturned libtest's own");

    let bun = "bun test ./a.test.mjs";
    let summary = |pass: u32| {
        format!("\n {pass} pass\n 1 skip\n 0 fail\nRan 2 tests across 1 file. [4.00ms]\n")
    };
    let own =
        format!("bun test v1.4.2 (744846f84)\n\na.test.mjs:\n0 pass\n{printed}\n{}", summary(1));
    assert!(passes(bun, &own), "a test printing 0 pass refused Bun's own count");
    assert!(!passes(bun, &format!("5 pass\n{}", summary(0))), "a printed count stood for Bun's");
    let two = "bun test ./a.test.mjs && bun test ./b.test.mjs";
    assert!(passes(two, &format!("{own}{own}")));
    assert!(!passes(two, &own), "one summary stood for two invocations");
    assert!(!passes(two, &format!("{own}{}", summary(0))));
}

#[test]
fn a_printed_failed_summary_and_count_line_stay_in_their_harness() {
    let check = "cargo test -p leaf --test second -- --exact selected --nocapture";
    let printed = "test result: FAILED. 0 passed; 1 failed; printed by the test\nrunning 1 test";
    let log = format!("{SECOND}\nrunning 1 test\ntest selected ... \n{printed}\nok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s\n");
    assert!(passes(check, &log), "a printed summary and count line refused the harness's pass");
    let failed = log.replace("\nok\n", "\nFAILED\n").replace("result: ok. 1", "result: FAILED. 0");
    assert!(!passes(check, &failed), "the printed lines hid the harness's own failure");
    // Without a header (a quiet run), a count line after a summary still begins the next run.
    let quiet = "cargo test -p leaf -- --skip hourly_";
    assert!(passes(quiet, &format!("{}{}", run(&["kept"]), run(&[]))), "quiet runs merged");
}

#[test]
fn each_bun_invocation_is_judged_by_its_last_summary() {
    let check = "bun test ./a.test.mjs";
    let header = "bun test v1.4.2 (744846f84)\n";
    let echoed = format!("{header}\na.test.mjs:\nRan 1 test across 1 file.\n\n 1 pass\n 0 fail\nRan 1 test across 1 file. [6.00ms]\n");
    assert!(passes(check, &echoed), "a test echoing Ran refused its invocation's pass");
    let echoed_header = format!(
        "{header}\na.test.mjs:\n{header}\n 1 pass\n 0 fail\nRan 1 test across 1 file. [6.00ms]\n"
    );
    assert!(passes(check, &echoed_header), "a test echoing Bun's header refused its pass");
    let two = "bun test ./a.test.mjs && bun test ./b.test.mjs";
    assert!(passes(two, &format!("{echoed}{echoed}")));
    let zero = echoed.replace(" 1 pass\n", " 0 pass\n");
    assert!(!passes(two, &format!("{echoed}{zero}")), "the second invocation passed nothing");
    assert!(!passes(two, &format!("{zero}{echoed}")), "the first invocation passed nothing");
    assert!(!passes(two, &format!("{echoed}{header}")), "an invocation without a summary");
    let echoed_last =
        format!("{header}\n 1 pass\nRan 1 test across 1 file.\nRan 1 test across 1 file.\n");
    assert!(!passes(check, &echoed_last), "a summary before a later Ran line stood for Bun's");

    // Chained blocking Bun invocations run as separate steps so a printed header stays in its step.
    let unit: crate::units::Unit =
        toml::from_str(&format!("check = {two:?}\ngate = true\n")).unwrap();
    let run_chained = |logs: &[&str]| {
        let mut ran = Vec::new();
        let output = crate::measure::reading(&Default::default(), &unit, |step, _, _| {
            let log = logs[ran.len()].to_owned();
            ran.push(step.to_owned());
            Ok(crate::process::Output { success: true, log, code: Some(0), ..Default::default() })
        })
        .unwrap();
        (ran, output)
    };
    let (ran, output) = run_chained(&[&echoed_header, &echoed_header]);
    assert_eq!(ran, ["bun test ./a.test.mjs", "bun test ./b.test.mjs"]);
    assert!(output.success, "{}", output.log);
    let (ran, output) = run_chained(&[&echoed_header, &zero]);
    assert_eq!(ran.len(), 2);
    assert!(!output.success && output.log.contains("test-filter-empty"));
    let (ran, output) = run_chained(&[&zero, &echoed_header]);
    assert_eq!(ran, ["bun test ./a.test.mjs"]);
    assert!(!output.success && output.log.contains("test-filter-empty"));
}
