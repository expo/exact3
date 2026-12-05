#![forbid(unsafe_code)]
//! The checked-in sample (one selected test in 128, in path order from the
//! first, and every test whose negative phase is runtime or resolution, at
//! the pinned commit) run over `ibex3`, so the runner is gated without
//! the external checkout.
use exact_js_test262::cli::execute_one;
use exact_js_test262::ibex::IbexEngine;
use exact_js_test262::meta::Meta;
use exact_js_test262::run::{judge, verdict, End, Judge, Run, Runs, State};
use exact_js_test262::suite::{self, flagged, Dir, SAMPLE_EVERY};
use exact_js_test262::totals::Totals;
use exact_js_test262::Refused;
use std::path::Path;
use std::sync::OnceLock;

const SAMPLED: usize = 482;
const LEDGER: &str = include_str!("sample/ledger-ibex.txt");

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
                let runs = execute_one(&IbexEngine, &files, &path);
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
        "the sample differs from tests/sample/ledger-ibex.txt:\n{}\n\nThe run's ledger:\n{}",
        diffs.join("\n"),
        totals.ledger("ibex")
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
    let mut strict = Totals::default();
    let mut seeded = Totals::default();
    let mut mutated_any = false;
    for (path, runs) in sample_runs() {
        let mut runs = runs.clone();
        if !mutated_any {
            if let Ok(ref mut made) = runs {
                if made.meta.negative.is_some() && verdict(Ok(made.clone()), judge).passed() {
                    if let Some(ref mut neg) = made.meta.negative {
                        neg.name = "SeededWrongError".into();
                        mutated_any = true;
                    }
                }
            }
        }
        strict.add(path, &verdict(runs.clone(), judge));
        seeded.add(path, &verdict(runs, any_negative_type));
    }
    assert!(
        mutated_any,
        "sample must contain at least one passing negative test"
    );
    let diffs = strict.compare(LEDGER);
    assert!(
        !diffs.is_empty(),
        "a negative test of the wrong error type must change the totals"
    );
    let passed = |t: &Totals| t.dirs.values().map(|c| c[0] + c[1]).sum::<usize>();
    assert!(
        passed(&seeded) > passed(&strict),
        "the loose seed passes more tests: {} against {}",
        passed(&seeded),
        passed(&strict)
    );
}

/// Every checked-in file of the sample keeps the public-text rule the draw
/// applies: no tracker link, no personal account, no other engine named.
#[test]
fn the_checked_in_sample_has_no_flagged_line() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample");
    let mut stack = vec![dir.join("test"), dir.join("harness")];
    let (mut files, mut found) = (0, Vec::new());
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            files += 1;
            let text = std::fs::read_to_string(&p).unwrap();
            for (n, line) in text.lines().enumerate().filter(|(_, l)| flagged(l)) {
                found.push(format!("{}:{}: {line}", p.display(), n + 1));
            }
        }
    }
    assert!(files > SAMPLED, "{files} files read");
    assert!(found.is_empty(), "{}", found.join("\n"));
}
