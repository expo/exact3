#![forbid(unsafe_code)]
//! The suite's rules through the Rust VM over constructed suite trees: what
//! the harness or the wrapper raises is never the test's, and a file the
//! suite wants run in both modes is at best `passed-strict`.
use exact_js_test262::cli::one;
use exact_js_test262::run::{judge, State};
use exact_js_test262::rust_vm::RustVm;
use exact_js_test262::suite::Dir;
use std::path::PathBuf;

/// A suite tree with `assert` as the harness's `assert.js`, an empty
/// `sta.js` and one test per `(name, text)`.
fn tree(tag: &str, assert: &str, tests: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("exact-test262-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("harness")).unwrap();
    std::fs::create_dir_all(root.join("test")).unwrap();
    std::fs::write(root.join("harness/assert.js"), assert).unwrap();
    std::fs::write(root.join("harness/sta.js"), "").unwrap();
    for (name, text) in tests {
        std::fs::write(root.join("test").join(name), text).unwrap();
    }
    root
}

fn state(root: &std::path::Path, name: &str) -> State {
    one(
        &RustVm,
        &Dir(root.to_path_buf()),
        &format!("test/{name}"),
        judge,
    )
}

#[test]
fn seeded_normalization_preserves_canonical_order_and_utf16() {
    let source = r#"/*---
flags: [onlyStrict]
---*/
function check(input, form, expected) {
    if (input.normalize(form) !== expected) throw Error('normalization');
}
for (const n of [8, 64]) {
    const marks = '\u0315'.repeat(n) + '\u0300'.repeat(n);
    check('q' + marks, 'NFD', 'q' + '\u0300'.repeat(n) + '\u0315'.repeat(n));
}
check('\u00e9', 'NFD', 'e\u0301');
check('e\u0301', undefined, '\u00e9');
check('\u1100\u1161\u11a8', 'NFC', '\uac01');
check('\ufb03\u00a0', 'NFKC', 'ffi ');
check('\ud800e\u0301\udc00', 'NFC', '\ud800\u00e9\udc00');
"#;
    let seed = source.replace(
        "'q' + '\\u0300'.repeat(n) + '\\u0315'.repeat(n)",
        "'q' + marks",
    );
    assert_ne!(source, seed);
    let root = tree(
        "normalization",
        "",
        &[("pass.js", source), ("seed.js", &seed)],
    );
    assert_eq!(state(&root, "pass.js"), State::Passed);
    assert!(
        matches!(state(&root, "seed.js"), State::Failed(reason) if reason.contains("normalization"))
    );
    std::fs::remove_dir_all(root).unwrap();
}

const RUNTIME_REF: &str =
    "/*---\nflags: [onlyStrict]\nnegative:\n  phase: runtime\n  type: ReferenceError\n---*/\nthrow new ReferenceError('test');\n";
const PARSE: &str =
    "/*---\nflags: [onlyStrict]\nnegative:\n  phase: parse\n  type: SyntaxError\n---*/\n";

#[test]
fn an_error_of_the_expected_type_from_the_harness_is_a_failure() {
    let good = tree(
        "harness-good",
        "function ok() {}\n",
        &[("a.js", RUNTIME_REF)],
    );
    assert_eq!(state(&good, "a.js"), State::Passed);
    let throws = tree(
        "harness-throws",
        "throw new ReferenceError('harness');\n",
        &[("a.js", RUNTIME_REF)],
    );
    assert!(
        matches!(state(&throws, "a.js"), State::Failed(d) if d.starts_with("harness: ")),
        "{:?}",
        state(&throws, "a.js")
    );
    let bad_syntax = format!("{PARSE}var ok = 1;\n");
    let broken = tree("harness-syntax", "var 1x;\n", &[("p.js", &bad_syntax)]);
    assert!(
        matches!(state(&broken, "p.js"), State::Failed(d) if d.contains("outside")),
        "{:?}",
        state(&broken, "p.js")
    );
    for root in [good, throws, broken] {
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_script_is_judged_as_a_script_and_not_as_its_wrapper() {
    // A top-level `return` is a script's early error; inside the wrapper's
    // function it would be legal.
    let ret = format!("{PARSE}return;\n");
    // `await` names a binding in a script; only the module wrapper refuses it.
    let wait = format!("{PARSE}var await = 1;\n");
    let root = tree("script-goal", "", &[("ret.js", &ret), ("wait.js", &wait)]);
    assert_eq!(state(&root, "ret.js"), State::Passed);
    assert!(
        matches!(state(&root, "wait.js"), State::Refused(code, _) if code == "wrapper.syntax"),
        "{:?}",
        state(&root, "wait.js")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_file_asking_for_both_modes_passes_strict_only() {
    let both = "/*---\n---*/\nvar x = 1;\n";
    let strict = "/*---\nflags: [onlyStrict]\n---*/\nvar x = 1;\n";
    let sloppy = "/*---\nflags: [noStrict]\n---*/\nvar x = 1;\n";
    let root = tree(
        "modes",
        "",
        &[
            ("both.js", both),
            ("strict.js", strict),
            ("sloppy.js", sloppy),
        ],
    );
    assert_eq!(state(&root, "both.js"), State::PassedStrict);
    assert_eq!(state(&root, "strict.js"), State::Passed);
    assert_eq!(
        state(&root, "sloppy.js"),
        State::Unsupported("sloppy mode".into())
    );
    std::fs::remove_dir_all(root).unwrap();
}
