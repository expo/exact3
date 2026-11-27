#![forbid(unsafe_code)]
//! The checked-in sample (one selected test in 128, in path order from the
//! first, and every test whose negative phase is runtime or resolution, at
//! the pinned commit) run over the Rust VM, so the runner is gated without
//! the checkout.
use exact_js_test262::cli::execute_one;
use exact_js_test262::meta::Meta;
use exact_js_test262::run::{judge, verdict, End, Judge, Run, Runs, State};
use exact_js_test262::rust_vm::RustVm;
use exact_js_test262::suite::{self, Dir, SAMPLE_EVERY};
use exact_js_test262::totals::Totals;
use exact_js_test262::Refused;
use std::path::Path;
use std::sync::OnceLock;

const SAMPLED: usize = 482;
const LEDGER: &str = include_str!("sample/ledger-rust-vm.txt");

/// Every run of every sample test, made once for both judges.
fn sample_runs() -> &'static [(String, Runs)] {
    static RUNS: OnceLock<Vec<(String, Runs)>> = OnceLock::new();
    RUNS.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample");
        let tests = suite::tests_in(&dir).expect("the sample directory");
        let pinned = suite::manifest();
        assert!(
            pinned.commit.starts_with("4db99ac4"),
            "the sample was drawn at 4db99ac4; redraw it with `sample`"
        );
        // 52,314 selected: 409 by position and 74 late negatives, 1 of them both,
        // a drawn test that does not fit replaced by the next that does.
        assert_eq!(SAMPLE_EVERY, 128);
        assert_eq!(tests.len(), SAMPLED, "the sample's size follows its rule");
        let files = Dir(dir);
        tests
            .into_iter()
            .map(|path| {
                let runs = execute_one(&RustVm, &files, &path);
                (path, runs)
            })
            .collect()
    })
}

fn run_sample(judge: Judge) -> Totals {
    let mut totals = Totals::default();
    for (path, runs) in sample_runs() {
        totals.add(path, &verdict(runs.clone(), judge));
    }
    assert_eq!(
        totals.counted(),
        SAMPLED,
        "every test ends in exactly one state"
    );
    totals
}

#[test]
fn sample_states_match_the_sample_ledger() {
    let totals = run_sample(judge);
    let diffs = totals.compare(LEDGER);
    assert!(
        diffs.is_empty(),
        "the sample differs from tests/sample/ledger-rust-vm.txt:\n{}\n\nThe run's ledger:\n{}",
        diffs.join("\n"),
        totals.ledger("rust-vm")
    );
}

/// A runner that accepts a negative test's error of any type.
fn any_negative_type(meta: &Meta, run: &Run) -> State {
    match (&meta.negative, &run.end) {
        (Some(_), End::Threw { .. }) | (Some(_), End::Refused(Refused::Error { .. })) => {
            State::Passed
        }
        _ => judge(meta, run),
    }
}

#[test]
fn seeded_negative_test_of_wrong_type_changes_the_totals() {
    let seeded = run_sample(any_negative_type);
    let diffs = seeded.compare(LEDGER);
    assert!(
        !diffs.is_empty(),
        "the seeded runner left the sample's totals unchanged"
    );
    let passed = |t: &Totals| t.dirs.values().map(|c| c[0]).sum::<usize>();
    let want: usize = LEDGER
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().nth(1)?.parse::<usize>().ok())
        .sum();
    assert!(
        passed(&seeded) > want,
        "the seed passes more tests: {} against {want}",
        passed(&seeded)
    );
}
