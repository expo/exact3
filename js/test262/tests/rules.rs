#![forbid(unsafe_code)]
//! The suite's rules over constructed runs, and the parts that read the
//! suite's own texts.
use exact_js_test262::meta::{opens_strict, parse, Negative};
use exact_js_test262::run::{judge, End, Run, State, HARNESS_LOADED};
use exact_js_test262::totals::{directory, reason, Totals};
use exact_js_test262::{Phase, Refused};

fn run(end: End, printed: &str) -> Run {
    Run {
        end,
        printed: Some(printed.to_string()),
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
    };
    assert!(matches!(judge(&meta, &unread), State::Failed(d) if d.starts_with("threw ")));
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
    t.add("test/language/b/z.js", &State::Unsupported("f".into()));
    assert_eq!(t.counted(), 3);
    let ledger = t.ledger("e");
    assert!(t.compare(&ledger).is_empty());
    let fell = ledger.replace("language/a 1 0", "language/a 2 0");
    assert!(t.compare(&fell)[0].contains("passed fell"));
    let rose = ledger.replace("language/a 1 0", "language/a 0 0");
    assert!(t.compare(&rose)[0].contains("changed"));
    let missing: String = ledger
        .lines()
        .filter(|l| !l.starts_with("language/b"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(t.compare(&missing)[0].contains("not in the ledger"));
}
