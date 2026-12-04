#![forbid(unsafe_code)]
//! The suite's rules through `ibex3` over constructed suite trees: what
//! the harness raises is never the test's, scripts are parsed as real scripts,
//! hardened-profile exclusions (`Temporal`, `eval`, `Function`, sloppy mode)
//! classify as unsupported, and a file the suite wants run in both modes is at
//! best `passed-strict`.
use exact_js_test262::cli::one;
use exact_js_test262::ibex::IbexEngine;
use exact_js_test262::run::{judge, State};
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
        let p = root.join("test").join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, text).unwrap();
    }
    root
}

fn state(root: &std::path::Path, name: &str) -> State {
    one(
        &IbexEngine,
        &Dir(root.to_path_buf()),
        &format!("test/{name}"),
        judge,
    )
}

#[test]
fn hardened_profile_classifies_temporal_eval_function_and_locks_down_intrinsics() {
    let temporal = "/*---\nfeatures: [Temporal]\n---*/\nTemporal.Now.instant();\n";
    let eval_runtime = "/*---\nflags: [onlyStrict]\n---*/\neval('1 + 1');\n";
    let eval_negative_type = "/*---\nflags: [onlyStrict]\nnegative:\n  phase: runtime\n  type: TypeError\n---*/\neval('1 + 1');\n";
    let fn_ctor = "/*---\nflags: [onlyStrict]\n---*/\nnew Function('return 1')();\n";
    let lockdown = "/*---\nflags: [onlyStrict]\n---*/\nlet refused = false;\ntry { Object.prototype.polluted = 1; } catch (e) { refused = e instanceof TypeError; }\nif (!refused) throw new Error('lockdown');\n";
    let root = tree(
        "hardened",
        "",
        &[
            ("temporal.js", temporal),
            ("eval_rt.js", eval_runtime),
            ("eval_neg.js", eval_negative_type),
            ("fn_ctor.js", fn_ctor),
            ("lockdown.js", lockdown),
            ("language/eval-code/direct/a.js", "/*---\n---*/\n1;\n"),
        ],
    );
    assert_eq!(
        state(&root, "temporal.js"),
        State::Unsupported("Temporal".into())
    );
    assert_eq!(
        state(&root, "eval_rt.js"),
        State::Unsupported("eval-disabled".into())
    );
    // Disabled eval must be Unsupported, never falsely passing a negative TypeError test.
    assert_eq!(
        state(&root, "eval_neg.js"),
        State::Unsupported("eval-disabled".into())
    );
    assert_eq!(
        state(&root, "fn_ctor.js"),
        State::Unsupported("Function-disabled".into())
    );
    assert_eq!(
        state(&root, "language/eval-code/direct/a.js"),
        State::Unsupported("eval-disabled".into())
    );
    assert_eq!(state(&root, "lockdown.js"), State::Passed);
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
fn a_script_is_judged_as_a_script_and_not_as_a_module() {
    // A top-level `return` is a script's early error.
    let ret = format!("{PARSE}return;\n");
    // `await` is a valid identifier in a strict script (unlike in a module).
    let wait = "/*---\nflags: [onlyStrict]\n---*/\nvar await = 1;\nif (await !== 1) throw new Error('await');\n";
    let root = tree("script-goal", "", &[("ret.js", &ret), ("wait.js", wait)]);
    assert_eq!(state(&root, "ret.js"), State::Passed);
    assert_eq!(state(&root, "wait.js"), State::Passed);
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

#[test]
fn a_module_error_is_classified_by_its_constructor_not_its_name() {
    let module = |body: &str| {
        format!(
            "/*---\nflags: [module]\nnegative:\n  phase: runtime\n  type: TypeError\n---*/\nimport './empty_FIXTURE.js';\n{body}\n"
        )
    };
    let real = module("throw new TypeError('real');");
    let labelled = module("throw { name: 'TypeError', message: 'labelled' };");
    let root = tree(
        "module-identity",
        "function ok() {}\n",
        &[
            ("real.js", &real),
            ("labelled.js", &labelled),
            ("empty_FIXTURE.js", "export {};\n"),
        ],
    );
    assert_eq!(state(&root, "real.js"), State::Passed);
    assert!(
        matches!(state(&root, "labelled.js"), State::Failed(_)),
        "{:?}",
        state(&root, "labelled.js")
    );
    std::fs::remove_dir_all(root).unwrap();
}
