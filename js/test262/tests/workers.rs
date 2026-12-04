#![forbid(unsafe_code)]
//! The worker pool: a crash or a timeout ends that test in its own state and
//! the worker is replaced; the real worker agrees with the in-process run.
use exact_js_test262::cli::{one, run_workers, TIMEOUT};
use exact_js_test262::ibex::IbexEngine;
use exact_js_test262::run::{judge, State};
use exact_js_test262::suite::{self, Dir};
use std::path::Path;
use std::time::Duration;

/// A worker that follows each line's name: `crash` exits, `hang` sleeps,
/// `stray` writes a line of its own before its answer, `lag` answers for
/// another test; every other test passes.
const FAKE: &str = "#!/bin/sh
while read -r path; do
  case \"$path\" in
    *crash*) exit 3 ;;
    *hang*) sleep 30 ;;
    *stray*) echo passed; printf '%s\\tpassed\\n' \"$path\" ;;
    *lag*) printf 'a\\tpassed\\n' ;;
    *) printf '%s\\tpassed\\n' \"$path\" ;;
  esac
done
";

#[test]
fn a_crash_or_a_timeout_ends_one_test_and_the_worker_is_replaced() {
    let dir = std::env::temp_dir().join(format!("exact-test262-fake-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("worker.sh");
    std::fs::write(&exe, FAKE).unwrap();
    std::process::Command::new("chmod")
        .arg("+x")
        .arg(&exe)
        .status()
        .unwrap();
    let tests: Vec<String> = ["a", "crash", "b", "hang", "c", "stray", "d", "lag", "e"]
        .map(String::from)
        .into();
    for jobs in [1, 2] {
        let states = run_workers(&exe, &dir, &tests, jobs, Duration::from_millis(300)).unwrap();
        assert_eq!(states.len(), tests.len());
        assert_eq!(states[0], State::Passed);
        assert!(
            matches!(&states[1], State::Trapped(d) if d.starts_with("crash: ")),
            "{states:?}"
        );
        assert_eq!(states[2], State::Passed);
        assert_eq!(states[3], State::TimedOut);
        assert_eq!(states[4], State::Passed);
        // A line that does not name its test is a trap for that test, and the
        // test after it is answered by a fresh worker.
        for i in [5, 7] {
            assert!(
                matches!(&states[i], State::Trapped(d) if d.starts_with("worker answered")),
                "{states:?}"
            );
        }
        assert_eq!(states[6], State::Passed);
        assert_eq!(states[8], State::Passed);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_real_worker_agrees_with_the_in_process_run() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample");
    let tests: Vec<String> = suite::tests_in(&root)
        .unwrap()
        .into_iter()
        .step_by(24)
        .collect();
    let exe = Path::new(env!("CARGO_BIN_EXE_test262-ibex"));
    let states = run_workers(exe, &root, &tests, 2, TIMEOUT).unwrap();
    let files = Dir(root.clone());
    let local: Vec<State> = tests
        .iter()
        .map(|t| one(&IbexEngine, &files, t, judge))
        .collect();
    assert_eq!(states, local);
    assert!(states.iter().any(|s| !s.passed()) && states.iter().any(State::passed));
}
