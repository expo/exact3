#![forbid(unsafe_code)]
//! The suite's rules over constructed runs, and the parts that read the
//! suite's own texts.
use exact_js_test262::cli::{read_reply, reply};
use exact_js_test262::meta::{opens_strict, parse, Negative};
use exact_js_test262::run::{judge, verdict, End, Made, Run, State, HARNESS_LOADED};
use exact_js_test262::suite::{flagged, resolve};
use exact_js_test262::totals::{directory, reason, Totals};
use exact_js_test262::{Phase, Refused};

fn run(end: End, printed: &str) -> Run {
    Run {
        end,
        printed: Some(printed.to_string()),
        test_start: 0,
    }
}

fn threw(name: &str) -> End {
    End::Threw {
        name: Some(name.into()),
        message: "m".into(),
    }
}

const LOADED: &str = "Test262:HarnessLoaded\n";

#[test]
fn metadata_reads_flow_and_block_lists_and_negative() {
    let m = parse(
        "// c\n/*---\nesid: x\ndescription: |\n  flags: [noStrict]\nincludes: [compareArray.js, propertyHelper.js]\nflags: [onlyStrict, async]\nfeatures:\n  - Symbol\n  - 'class-fields-public'\nnegative:\n  phase: parse\n  type: SyntaxError\n---*/\n",
    )
    .unwrap();
    assert_eq!(m.includes, ["compareArray.js", "propertyHelper.js"]);
    assert_eq!(m.flags, ["onlyStrict", "async"]);
    assert_eq!(m.features, ["Symbol", "class-fields-public"]);
    assert_eq!(
        m.negative,
        Some(Negative {
            phase: Phase::Parse,
            name: "SyntaxError".into()
        })
    );
    let wrapped = parse("/*---\nfeatures: [a,\n  b]\nflags: [raw]\n---*/").unwrap();
    assert_eq!(wrapped.features, ["a", "b"]);
    assert!(wrapped.flag("raw"));
    assert!(parse("no block").is_err());
    assert!(parse("/*---\nnegative:\n  phase: later\n  type: E\n---*/").is_err());
}

#[test]
fn a_strict_directive_is_found_past_comments() {
    assert!(opens_strict("// a\n/* b */ 'use strict';"));
    assert!(opens_strict("\"use strict\"\n[0]"));
    assert!(!opens_strict("var x; 'use strict';"));
}

#[test]
fn negative_tests_pass_only_on_their_phase_and_type() {
    let m = |phase, name: &str| {
        let mut meta = parse("/*---\n---*/").unwrap();
        meta.negative = Some(Negative {
            phase,
            name: name.into(),
        });
        meta
    };
    let early = |name: &str| {
        End::Refused(Refused::Error {
            phase: Phase::Parse,
            name: name.into(),
            detail: String::new(),
            at: Some(0),
        })
    };
    assert_eq!(
        judge(
            &m(Phase::Parse, "SyntaxError"),
            &run(early("SyntaxError"), "")
        ),
        State::Passed
    );
    assert!(matches!(
        judge(
            &m(Phase::Parse, "SyntaxError"),
            &run(early("ReferenceError"), "")
        ),
        State::Failed(_)
    ));
    assert!(matches!(
        judge(
            &m(Phase::Parse, "SyntaxError"),
            &run(End::Completed, LOADED)
        ),
        State::Failed(_)
    ));
    assert!(matches!(
        judge(
            &m(Phase::Parse, "SyntaxError"),
            &run(threw("SyntaxError"), LOADED)
        ),
        State::Failed(_)
    ));
    assert!(matches!(
        judge(
            &m(Phase::Runtime, "SyntaxError"),
            &run(early("SyntaxError"), "")
        ),
        State::Failed(_)
    ));
    assert_eq!(
        judge(
            &m(Phase::Runtime, "TypeError"),
            &run(threw("TypeError"), LOADED)
        ),
        State::Passed
    );
    assert!(matches!(
        judge(
            &m(Phase::Runtime, "TypeError"),
            &run(threw("RangeError"), LOADED)
        ),
        State::Failed(_)
    ));
    assert!(matches!(
        judge(
            &m(Phase::Runtime, "TypeError"),
            &run(End::Completed, LOADED)
        ),
        State::Failed(_)
    ));
    let unnamed = End::Threw {
        name: None,
        message: "[object Object]".into(),
    };
    assert!(matches!(
        judge(&m(Phase::Runtime, "TypeError"), &run(unnamed, LOADED)),
        State::Failed(_)
    ));
    let unsupported = End::Refused(Refused::Unsupported {
        code: "c".into(),
        detail: String::new(),
        at: None,
    });
    assert_eq!(
        judge(&m(Phase::Parse, "SyntaxError"), &run(unsupported, "")),
        State::Refused("c".into(), String::new())
    );
}

#[test]
fn async_tests_pass_only_on_completion_printed() {
    let meta = parse("/*---\nflags: [async]\n---*/").unwrap();
    let done = format!("{LOADED}Test262:AsyncTestComplete\n");
    assert_eq!(judge(&meta, &run(End::Completed, &done)), State::Passed);
    let failed = format!("{LOADED}Test262:AsyncTestFailure:Test262Error: x\n");
    assert!(
        matches!(judge(&meta, &run(End::Completed, &failed)), State::Failed(d) if d.contains("AsyncTestFailure"))
    );
    let both = format!("{done}Test262:AsyncTestFailure:Error: late\n");
    assert!(matches!(
        judge(&meta, &run(End::Completed, &both)),
        State::Failed(_)
    ));
    assert!(
        matches!(judge(&meta, &run(End::Completed, LOADED)), State::Failed(d) if d.contains("$DONE"))
    );
}

#[test]
fn a_throw_before_the_harness_loaded_is_the_harness() {
    let meta = parse("/*---\n---*/").unwrap();
    assert!(
        matches!(judge(&meta, &run(threw("TypeError"), "")), State::Failed(d) if d.starts_with("harness: "))
    );
    assert!(
        matches!(judge(&meta, &run(threw("TypeError"), LOADED)), State::Failed(d) if d.starts_with("threw "))
    );
    assert_eq!(LOADED.trim_end(), HARNESS_LOADED);
    let raw = parse("/*---\nflags: [raw]\n---*/").unwrap();
    assert!(
        matches!(judge(&raw, &run(threw("TypeError"), "")), State::Failed(d) if d.starts_with("threw "))
    );
    let unread = Run {
        end: threw("TypeError"),
        printed: None,
        test_start: 0,
    };
    assert!(matches!(judge(&meta, &unread), State::Failed(d) if d.starts_with("harness: ")));
}

fn negative(phase: Phase, name: &str) -> exact_js_test262::meta::Meta {
    let mut meta = parse("/*---\n---*/").unwrap();
    meta.negative = Some(Negative {
        phase,
        name: name.into(),
    });
    meta
}

#[test]
fn a_runtime_negative_passes_only_after_the_harness_loaded() {
    let meta = negative(Phase::Runtime, "ReferenceError");
    // The expected type thrown before the marker is the harness's.
    for printed in [Some(String::new()), None] {
        let before = Run {
            end: threw("ReferenceError"),
            printed,
            test_start: 0,
        };
        assert!(
            matches!(judge(&meta, &before), State::Failed(d) if d.starts_with("harness: ")),
            "{before:?}"
        );
    }
    assert_eq!(
        judge(&meta, &run(threw("ReferenceError"), LOADED)),
        State::Passed
    );
    // A positive test that completes without the marker did not run its harness.
    let plain = parse("/*---\n---*/").unwrap();
    assert!(matches!(
        judge(&plain, &run(End::Completed, "")),
        State::Failed(_)
    ));
    assert_eq!(judge(&plain, &run(End::Completed, LOADED)), State::Passed);
}

#[test]
fn an_early_error_passes_only_inside_the_tests_own_text() {
    let meta = negative(Phase::Parse, "SyntaxError");
    let at = |at: Option<usize>| Run {
        end: End::Refused(Refused::Error {
            phase: Phase::Parse,
            name: "SyntaxError".into(),
            detail: String::new(),
            at,
        }),
        printed: None,
        test_start: 100,
    };
    assert_eq!(judge(&meta, &at(Some(100))), State::Passed);
    assert_eq!(judge(&meta, &at(Some(250))), State::Passed);
    for outside in [Some(99), Some(0), None] {
        assert!(
            matches!(judge(&meta, &at(outside)), State::Failed(d) if d.contains("outside")),
            "{outside:?}"
        );
    }
}

#[test]
fn no_run_is_not_a_pass_and_a_dropped_sloppy_run_is_passed_strict() {
    let meta = parse("/*---\n---*/").unwrap();
    let made = |runs: Vec<Run>, sloppy_dropped| {
        Ok(Made {
            meta: meta.clone(),
            runs,
            sloppy_dropped,
        })
    };
    assert!(matches!(
        verdict(made(vec![], false), judge),
        State::Failed(_)
    ));
    assert!(matches!(
        verdict(made(vec![], true), judge),
        State::Failed(_)
    ));
    let ok = || run(End::Completed, LOADED);
    assert_eq!(verdict(made(vec![ok()], false), judge), State::Passed);
    assert_eq!(verdict(made(vec![ok()], true), judge), State::PassedStrict);
    assert!(matches!(
        verdict(made(vec![run(threw("E"), LOADED)], true), judge),
        State::Failed(_)
    ));
    assert!(State::PassedStrict.passed() && State::Passed.passed());
}

#[test]
fn a_worker_reply_counts_only_for_the_test_it_names() {
    let line = reply("test/a.js", &State::Passed);
    assert_eq!(read_reply("test/a.js", &line), Ok(State::Passed));
    let strict = reply("test/a.js", &State::PassedStrict);
    assert_eq!(read_reply("test/a.js", &strict), Ok(State::PassedStrict));
    for stray in [line.as_str(), "passed", "", "test/b.js"] {
        assert!(
            matches!(read_reply("test/b.js", stray), Err(State::Trapped(_))),
            "{stray:?}"
        );
    }
}

#[test]
fn a_relative_specifier_resolves_below_the_root() {
    let t = "test/language/module-code/a.js";
    assert_eq!(
        resolve(t, "./b_FIXTURE.js").as_deref(),
        Some("test/language/module-code/b_FIXTURE.js")
    );
    assert_eq!(
        resolve(t, "../x/c_FIXTURE.js").as_deref(),
        Some("test/language/x/c_FIXTURE.js")
    );
    assert_eq!(resolve(t, "bare"), None);
    assert_eq!(resolve("a.js", "../../x.js"), None);
}

#[test]
fn totals_count_every_state_and_compare_with_a_ledger() {
    assert_eq!(
        directory("test/built-ins/Array/from/a.js"),
        "built-ins/Array"
    );
    assert_eq!(directory("test/harness/a.js"), "harness");
    assert_eq!(
        reason(&State::Refused(
            "s2.unsupported".into(),
            "x 12 'abc'".into()
        ))
        .unwrap(),
        "refused s2.unsupported: x N '…'"
    );
    let mut t = Totals::default();
    t.add("test/language/a/x.js", &State::Passed);
    t.add("test/language/a/y.js", &State::TimedOut);
    t.add("test/language/a/w.js", &State::PassedStrict);
    t.add("test/language/b/z.js", &State::Unsupported("f".into()));
    assert_eq!(t.counted(), 4);
    let ledger = t.ledger("e");
    assert!(t.compare(&ledger).is_empty());
    let fell = ledger.replace("language/a 1 1 0", "language/a 2 1 0");
    assert!(t.compare(&fell)[0].contains("passed fell"));
    let fell_strict = ledger.replace("language/a 1 1 0", "language/a 1 2 0");
    assert!(t.compare(&fell_strict)[0].contains("passed fell"));
    let rose = ledger.replace("language/a 1 1 0", "language/a 0 1 0");
    assert!(t.compare(&rose)[0].contains("changed"));
    // One passing file swapped for another in the same directory.
    let mut swapped = Totals::default();
    swapped.add("test/language/a/y.js", &State::Passed);
    swapped.add("test/language/a/x.js", &State::TimedOut);
    swapped.add("test/language/a/w.js", &State::PassedStrict);
    swapped.add("test/language/b/z.js", &State::Unsupported("f".into()));
    let diffs = swapped.compare(&ledger);
    assert_eq!(diffs.len(), 1, "{diffs:?}");
    assert!(diffs[0].contains("other files pass"), "{diffs:?}");
    // The same for the strict-only passes.
    let mut swapped = Totals::default();
    swapped.add("test/language/a/x.js", &State::Passed);
    swapped.add("test/language/a/w.js", &State::TimedOut);
    swapped.add("test/language/a/y.js", &State::PassedStrict);
    swapped.add("test/language/b/z.js", &State::Unsupported("f".into()));
    assert!(swapped.compare(&ledger)[0].contains("other files pass"));
    let missing: String = ledger
        .lines()
        .filter(|l| !l.starts_with("language/b"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(t.compare(&missing)[0].contains("not in the ledger"));
}

#[test]
fn the_sample_refuses_lines_naming_people_trackers_or_engines() {
    for bad in [
        "  Generated by https://github.com/someone/tests",
        "description: \"See bug http:bugzilla.mozilla.org/show_bug.cgi?id=1\"",
        "// see https://crbug.com/1",
        "// The V8 engine exhibited a bug",
        "// JavaScriptCore differs here",
    ] {
        assert!(flagged(bad), "{bad}");
    }
    // A private address, put together here so the file holds none.
    let private = format!("var host = '{}.{}.0.1';", 192, 168);
    assert!(flagged(&private), "{private}");
    for good in [
        "// Copyright (C) 2016 the V8 project authors.  All rights reserved.",
        " * See: https://github.com/tc39/how-we-work/blob/main/terminology.md",
        "var uri = 'http://unipro.ru/0123456789';",
        "assert.sameValue(V8x, 1);",
    ] {
        assert!(!flagged(good), "{good}");
    }
}
