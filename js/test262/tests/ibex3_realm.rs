#![forbid(unsafe_code)]
//! The `ibex3` realm's own rules (LLP 1208 Bar 2) over constructed suite
//! trees: a module's evaluation settles before it passes, the intrinsics are
//! locked down, a thrown value is named only by a callable constructor and a
//! limit reached while naming it traps, the compiler decides what is
//! rejected, and a rejection of the module graph is classified by where it
//! arose, and a test that calls a global the realm refuses is outside the
//! denominator. Each seed is the realm wrong in one way, through the same
//! path.
use exact_js_test262::cli::one;
use exact_js_test262::ibex3::{compile_with, Ibex3, Realm, Unit};
use exact_js_test262::run::{judge, State};
use exact_js_test262::suite::Dir;
use exact_js_test262::{Called, Engine, Failure, Kind, Limits, Phase, Profile, Program, Refused};
use exact_js_test262::vm_api::Thrown;
use std::path::{Path, PathBuf};

/// A suite tree with the sample's harness and one file per `(path, text)`
/// below `test/`.
fn tree(tag: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("exact-ibex3-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let harness = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample/harness");
    std::fs::create_dir_all(root.join("harness")).unwrap();
    for name in [
        "assert.js",
        "sta.js",
        "doneprintHandle.js",
        "fnGlobalObject.js",
        "resizableArrayBufferUtils.js",
    ] {
        std::fs::copy(harness.join(name), root.join("harness").join(name)).unwrap();
    }
    for (path, text) in files {
        let to = root.join("test").join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    root
}

fn state_of<E: Engine>(engine: &E, root: &Path, path: &str) -> State {
    one(
        engine,
        &Dir(root.to_path_buf()),
        &format!("test/{path}"),
        judge,
    )
}

/// How a seeded engine's realm differs from the real one.
#[derive(Clone, Copy)]
enum Seed {
    /// A module's evaluation is not read once its jobs drain.
    IgnoresEvaluation,
    /// The intrinsics are left unlocked.
    Unlocked,
}

struct Seeded(Seed);

impl Engine for Seeded {
    type Realm = Realm;
    type Unit = Unit;
    fn name(&self) -> &'static str {
        "ibex3"
    }
    fn profile(&self) -> Profile {
        Ibex3.profile()
    }
    fn compile(&self, program: &Program<'_>) -> Result<Unit, Refused> {
        let mut unit = Ibex3.compile(program)?;
        match self.0 {
            Seed::IgnoresEvaluation => unit.module = false,
            Seed::Unlocked => unit.lockdown = false,
        }
        Ok(unit)
    }
    fn instantiate(&self, unit: Unit, limits: Limits) -> Result<Realm, Failure> {
        Ibex3.instantiate(unit, limits)
    }
    fn thrown(&self, thrown: &Thrown, realm: Option<&mut Realm>) -> (Option<String>, String) {
        Ibex3.thrown(thrown, realm)
    }
}

const MODULE: &str = "/*---\nflags: [module]\n---*/\n";
const MODULE_TYPE_ERROR: &str =
    "/*---\nflags: [module]\nnegative:\n  phase: runtime\n  type: TypeError\n---*/\n";
const MODULE_LINK_ERROR: &str =
    "/*---\nflags: [module]\nnegative:\n  phase: resolution\n  type: SyntaxError\n---*/\n";
const STRICT: &str = "/*---\nflags: [onlyStrict]\n---*/\n";
const STRICT_TYPE_ERROR: &str =
    "/*---\nflags: [onlyStrict]\nnegative:\n  phase: runtime\n  type: TypeError\n---*/\n";

fn module_await_tree(tag: &str) -> PathBuf {
    tree(
        tag,
        &[
            (
                "throws-after-await.js",
                &format!("{MODULE}await Promise.resolve();\nthrow new Test262Error('after await');\n"),
            ),
            (
                "never-settles.js",
                &format!("{MODULE}await new Promise(() => {{}});\n"),
            ),
            (
                "negative-after-await.js",
                &format!("{MODULE_TYPE_ERROR}await 0;\nthrow new TypeError('after await');\n"),
            ),
            (
                "settles.js",
                &format!("{MODULE}const v = await Promise.resolve(7);\nif (v !== 7) throw new Test262Error('value');\n"),
            ),
        ],
    )
}

#[test]
fn a_modules_evaluation_must_settle_before_it_passes() {
    let root = module_await_tree("await");
    assert!(
        matches!(state_of(&Ibex3, &root, "throws-after-await.js"),
            State::Failed(why) if why.contains("Test262Error") && why.contains("after await")),
        "{:?}",
        state_of(&Ibex3, &root, "throws-after-await.js")
    );
    assert!(
        matches!(state_of(&Ibex3, &root, "never-settles.js"),
            State::Refused(code, _) if code == "ibex3.pending"),
        "{:?}",
        state_of(&Ibex3, &root, "never-settles.js")
    );
    assert_eq!(
        state_of(&Ibex3, &root, "negative-after-await.js"),
        State::Passed
    );
    assert_eq!(state_of(&Ibex3, &root, "settles.js"), State::Passed);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn seeded_realm_that_ignores_the_evaluation_is_refused() {
    let root = module_await_tree("await-seed");
    let seed = Seeded(Seed::IgnoresEvaluation);
    // Each state the check above asserts differs under the seed.
    assert_eq!(
        state_of(&seed, &root, "throws-after-await.js"),
        State::Passed
    );
    assert_eq!(state_of(&seed, &root, "never-settles.js"), State::Passed);
    assert!(matches!(
        state_of(&seed, &root, "negative-after-await.js"),
        State::Failed(why) if why.contains("completed")
    ));
    std::fs::remove_dir_all(root).unwrap();
}

fn lockdown_tree(tag: &str) -> PathBuf {
    tree(
        tag,
        &[
            (
                "extends-array.js",
                &format!("{STRICT}Array.prototype.extra = 1;\n"),
            ),
            (
                "replaces-call.js",
                &format!(
                    "{STRICT}Function.prototype.call = function () {{ throw new Test262Error('tampered'); }};\n\
                     const buffer = new ArrayBuffer(8);\n\
                     $262.detachArrayBuffer(buffer);\n\
                     if (buffer.byteLength !== 0) throw new Test262Error('not detached');\n"
                ),
            ),
            (
                "detaches.js",
                &format!(
                    "{STRICT}const buffer = new ArrayBuffer(8);\n\
                     $262.detachArrayBuffer(buffer);\n\
                     assert.sameValue(buffer.byteLength, 0);\n"
                ),
            ),
        ],
    )
}

#[test]
fn the_intrinsics_are_locked_down_before_the_test_runs() {
    let root = lockdown_tree("lockdown");
    assert!(
        matches!(state_of(&Ibex3, &root, "extends-array.js"),
            State::Failed(why) if why.starts_with("threw TypeError")),
        "{:?}",
        state_of(&Ibex3, &root, "extends-array.js")
    );
    assert!(matches!(
        state_of(&Ibex3, &root, "replaces-call.js"),
        State::Failed(why) if why.starts_with("threw TypeError")
    ));
    // The harness and the host object run under the lockdown.
    assert_eq!(state_of(&Ibex3, &root, "detaches.js"), State::Passed);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn seeded_unlocked_realm_is_refused_and_the_host_keeps_its_own_call() {
    let root = lockdown_tree("lockdown-seed");
    let seed = Seeded(Seed::Unlocked);
    assert_eq!(state_of(&seed, &root, "extends-array.js"), State::Passed);
    // Unlocked, a test can replace `Function.prototype.call`; the host
    // object detaches with the one it captured.
    assert_eq!(state_of(&seed, &root, "replaces-call.js"), State::Passed);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_thrown_value_is_named_only_by_a_callable_constructor() {
    let root = tree(
        "describe",
        &[
            (
                "plain-constructor.js",
                &format!(
                    "{STRICT_TYPE_ERROR}throw {{ constructor: {{ name: 'TypeError' }}, name: 'TypeError' }};\n"
                ),
            ),
            (
                "no-constructor.js",
                &format!(
                    "{STRICT_TYPE_ERROR}const e = Object.create(null);\ne.name = 'TypeError';\nthrow e;\n"
                ),
            ),
            (
                "error.js",
                &format!("{STRICT_TYPE_ERROR}throw new TypeError('real');\n"),
            ),
        ],
    );
    for path in ["plain-constructor.js", "no-constructor.js"] {
        let state = state_of(&Ibex3, &root, path);
        assert!(
            matches!(&state, State::Failed(why) if why.contains("threw unnamed")),
            "{path}: {state:?}"
        );
    }
    assert_eq!(state_of(&Ibex3, &root, "error.js"), State::Passed);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_limit_reached_while_naming_a_thrown_value_traps() {
    let root = tree(
        "describe-limit",
        &[(
            "looping-constructor.js",
            &format!("{STRICT_TYPE_ERROR}throw {{ get constructor() {{ while (true) {{}} }} }};\n"),
        )],
    );
    assert_eq!(
        state_of(&Ibex3, &root, "looping-constructor.js"),
        State::Trapped("fuel limit".into())
    );
    std::fs::remove_dir_all(root).unwrap();
}

fn no_fixture(_: &str, _: &str) -> Option<String> {
    None
}

/// A text with an early error the front end reports.
const EARLY_ERROR: &str = "\"use strict\";\nlet let = 1;\n";

fn script(text: &str) -> Program<'_> {
    Program {
        text,
        prelude_len: 0,
        kind: Kind::Script { strict: true },
        path: "test/early.js",
        fixture: &no_fixture,
    }
}

#[test]
fn the_compiler_decides_a_rejection_and_the_front_end_only_places_it() {
    let accepted = compile_with(&script(EARLY_ERROR), |_, _| Ok(vec![1, 2, 3]));
    assert!(accepted.is_ok(), "{:?}", accepted.err());
    let rejected = compile_with(&script(EARLY_ERROR), |_, _| Err("rejected".into()));
    assert!(
        matches!(
            rejected,
            Err(Refused::Error { phase: Phase::Parse, ref name, at: Some(at), .. })
                if name == "SyntaxError" && at > 14
        ),
        "{:?}",
        rejected.err()
    );
    // A rejection the front end cannot place is the engine's refusal.
    let plain = compile_with(&script("\"use strict\";\n1;\n"), |_, _| {
        Err("rejected".into())
    });
    assert!(matches!(plain, Err(Refused::Unsupported { ref code, .. }) if code == "ibex3.compile"));
}

#[test]
fn a_graph_rejection_is_classified_by_where_it_arose() {
    let dir = "language/graph";
    let root = tree(
        "graph",
        &[
            (
                &format!("{dir}/missing.js"),
                &format!("{MODULE_LINK_ERROR}import './SyntaxError_FIXTURE.js';\n"),
            ),
            (
                &format!("{dir}/dynamic.js"),
                &format!(
                    "{MODULE_LINK_ERROR}import './ok_FIXTURE.js';\nimport('./syntax-error_FIXTURE.js').catch(() => {{}});\n"
                ),
            ),
            (
                &format!("{dir}/two-hop.js"),
                &format!(
                    "{MODULE_LINK_ERROR}import './ok_FIXTURE.js';\nimport('./outer_FIXTURE.js').catch(() => {{}});\n"
                ),
            ),
            (
                &format!("{dir}/outer_FIXTURE.js"),
                "import './syntax-error_FIXTURE.js';\n",
            ),
            (&format!("{dir}/ok_FIXTURE.js"), "export const ok = 1;\n"),
            (
                &format!("{dir}/syntax-error_FIXTURE.js"),
                "export let = ;\n",
            ),
            (
                &format!("{dir}/json-untyped.js"),
                &format!("{MODULE}import value from './data_FIXTURE.json';\n"),
            ),
            (
                &format!("{dir}/json-typed.js"),
                &format!(
                    "{MODULE}import value from './data_FIXTURE.json' with {{ type: 'json' }};\nassert.sameValue(value.a, 1);\n"
                ),
            ),
            (&format!("{dir}/data_FIXTURE.json"), "{ \"a\": 1 }\n"),
            (
                &format!("{dir}/json-invalid.js"),
                &format!(
                    "{MODULE_LINK_ERROR}import value from './json-invalid_FIXTURE.json' with {{ type: 'json' }};\n"
                ),
            ),
            (&format!("{dir}/json-invalid_FIXTURE.json"), "{ \"a\": }\n"),
            (
                &format!("{dir}/static-syntax-error.js"),
                &format!("{MODULE_LINK_ERROR}import './syntax-error_FIXTURE.js';\n"),
            ),
        ],
    );
    let state = |name: &str| state_of(&Ibex3, &root, &format!("{dir}/{name}"));
    // A missing fixture whose name holds `SyntaxError` is unresolved.
    assert!(
        matches!(state("missing.js"), State::Refused(code, why)
            if code == "ibex3.resolve" && why.contains("no fixture")),
        "{:?}",
        state("missing.js")
    );
    // A dynamic import's broken fixture is never the graph's link error.
    let dynamic = state("dynamic.js");
    assert!(
        matches!(&dynamic, State::Refused(code, _) if code == "ibex3.compile"),
        "{dynamic:?}"
    );
    // Nor is a broken fixture a dynamically imported module imports
    // statically: it is off the static graph too.
    let two_hop = state("two-hop.js");
    assert!(
        matches!(&two_hop, State::Refused(code, _) if code == "ibex3.compile"),
        "{two_hop:?}"
    );
    assert!(
        matches!(state("json-untyped.js"), State::Refused(code, why)
            if code == "ibex3.resolve" && why.contains("without type")),
        "{:?}",
        state("json-untyped.js")
    );
    assert_eq!(state("json-typed.js"), State::Passed);
    assert_eq!(state("json-invalid.js"), State::Passed);
    assert_eq!(state("static-syntax-error.js"), State::Passed);
    std::fs::remove_dir_all(root).unwrap();
}

/// Which part of the denominator rule a seed drops.
#[derive(Clone, Copy, PartialEq)]
enum Drops {
    /// The profile names no refused call, so no text is scanned; the realm
    /// still reports the builtins it entered.
    Scan,
    /// The realm's report of a refused builtin it entered is ignored; the
    /// scan stays.
    Report,
    /// Both: every test that calls one is counted.
    Both,
}

/// `Ibex3`'s realm and compiler with part of the denominator rule dropped:
/// a seed of that rule.
struct CountsRefusedCalls(Drops);

impl Engine for CountsRefusedCalls {
    type Realm = Realm;
    type Unit = Unit;
    fn name(&self) -> &'static str {
        "ibex3"
    }
    fn profile(&self) -> Profile {
        match self.0 {
            Drops::Report => Ibex3.profile(),
            Drops::Scan | Drops::Both => Profile {
                refused_calls: &[],
                ..Ibex3.profile()
            },
        }
    }
    fn called(&self, realm: &Realm) -> Option<Called> {
        match self.0 {
            Drops::Scan => Ibex3.called(realm),
            Drops::Report | Drops::Both => None,
        }
    }
    fn compile(&self, program: &Program<'_>) -> Result<Unit, Refused> {
        Ibex3.compile(program)
    }
    fn instantiate(&self, unit: Unit, limits: Limits) -> Result<Realm, Failure> {
        Ibex3.instantiate(unit, limits)
    }
    fn thrown(&self, thrown: &Thrown, realm: Option<&mut Realm>) -> (Option<String>, String) {
        Ibex3.thrown(thrown, realm)
    }
}

const PARSE_SYNTAX_ERROR: &str =
    "/*---\nflags: [onlyStrict]\nnegative:\n  phase: parse\n  type: SyntaxError\n---*/\n";
const RUNTIME_SYNTAX_ERROR: &str =
    "/*---\nflags: [onlyStrict]\nnegative:\n  phase: runtime\n  type: SyntaxError\n---*/\n";

fn refused_calls_tree(tag: &str) -> PathBuf {
    tree(
        tag,
        &[
            (
                "direct-eval.js",
                &format!("{STRICT}assert.sameValue(eval('1'), 1);\n"),
            ),
            (
                "indirect-eval.js",
                &format!("{STRICT}assert.sameValue((0, eval)('1'), 1);\n"),
            ),
            (
                "new-function.js",
                &format!("{STRICT}assert.sameValue(new Function('return 1')(), 1);\n"),
            ),
            (
                "module-function.js",
                &format!("{MODULE}assert.sameValue(Function('return 1')(), 1);\n"),
            ),
            (
                "runtime-negative.js",
                &format!("{RUNTIME_SYNTAX_ERROR}eval('var public = 1;');\n"),
            ),
            (
                "parse-negative.js",
                &format!("{PARSE_SYNTAX_ERROR}$DONOTEVALUATE();\neval('1');\nlet a = 1;\nlet a = 2;\n"),
            ),
            (
                "shadowed.js",
                &format!(
                    "{STRICT}const Function = function () {{ return 2; }};\nassert.sameValue(Function(), 2);\n"
                ),
            ),
            (
                "names-only.js",
                &format!(
                    "{STRICT}assert.sameValue(typeof eval, 'function');\nassert.sameValue(Function.prototype.constructor, Function);\n"
                ),
            ),
        ],
    )
}

#[test]
fn a_test_that_calls_a_refused_global_is_outside_the_denominator() {
    let root = refused_calls_tree("refused-calls");
    let state = |name: &str| state_of(&Ibex3, &root, name);
    for (name, called) in [
        ("direct-eval.js", "eval"),
        ("indirect-eval.js", "eval"),
        ("new-function.js", "Function"),
        ("module-function.js", "Function"),
        ("runtime-negative.js", "eval"),
    ] {
        assert_eq!(
            state(name),
            State::Unsupported(format!("calls {called}")),
            "{name}"
        );
    }
    // A parse-negative test is the compiler's to judge (its redeclaration
    // is an early error only the compiler's semantic check raises, so the
    // scan reads the call); a shadowed name or a reference that is not a
    // call runs.
    assert_eq!(state("parse-negative.js"), State::Passed);
    assert_eq!(state("shadowed.js"), State::Passed);
    assert_eq!(state("names-only.js"), State::Passed);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn seeded_profile_that_counts_refused_calls_is_refused() {
    let root = refused_calls_tree("refused-calls-seed");
    let state = |name: &str| state_of(&CountsRefusedCalls(Drops::Both), &root, name);
    // Counted, each call fails on the realm's refusal, and a runtime
    // negative test would read the refusal as its own error.
    for name in [
        "direct-eval.js",
        "indirect-eval.js",
        "new-function.js",
        "module-function.js",
    ] {
        assert!(
            matches!(state(name), State::Failed(why) if why.contains("TypeError")),
            "{name}: {:?}",
            state(name)
        );
    }
    assert!(matches!(
        state("runtime-negative.js"),
        State::Failed(why) if why.contains("expected SyntaxError, threw TypeError")
    ));
    std::fs::remove_dir_all(root).unwrap();
}

/// Tests that reach a refused builtin by a route the scan does not read, and
/// catch its refusal, so each would pass were the call not seen.
const ROUTES: [(&str, &str, &str); 7] = [
    (
        "member-eval.js",
        "assert.throws(TypeError, () => globalThis.eval('null.x'));",
        "eval",
    ),
    (
        "reflect-eval.js",
        "assert.throws(TypeError, () => Reflect.apply(eval, undefined, ['1']));",
        "eval",
    ),
    (
        "call-function.js",
        "assert.throws(TypeError, () => Function.call(undefined, 'return 1'));",
        "Function",
    ),
    (
        "function-constructor.js",
        "assert.throws(TypeError, () => new (function () {}).constructor('return 1'));",
        "Function",
    ),
    (
        "generator-function.js",
        "const G = Object.getPrototypeOf(function* () {}).constructor;\n\
         assert.throws(TypeError, () => G('yield 1'));",
        "Function",
    ),
    (
        "async-function.js",
        "const A = Object.getPrototypeOf(async function () {}).constructor;\n\
         assert.throws(TypeError, () => A('await 1'));",
        "Function",
    ),
    (
        "caught-in-module.js",
        "try { globalThis.eval('1'); } catch (e) {}",
        "eval",
    ),
];

fn routes_tree(tag: &str) -> PathBuf {
    let mut files: Vec<(String, String)> = ROUTES
        .iter()
        .map(|(name, body, _)| {
            let head = if name.ends_with("-in-module.js") {
                MODULE
            } else {
                STRICT
            };
            (name.to_string(), format!("{head}{body}\n"))
        })
        .collect();
    // The harness calls `Function` while it loads, before the test runs.
    files.push((
        "harness-call.js".into(),
        "/*---\nflags: [onlyStrict]\nincludes: [fnGlobalObject.js]\n---*/\nassert.sameValue(1, 1);\n"
            .into(),
    ));
    // The harness enters `Function` while it loads and catches the refusal;
    // the test then enters `eval` itself.
    files.push((
        "after-harness-call.js".into(),
        "/*---\nflags: [onlyStrict]\nincludes: [resizableArrayBufferUtils.js]\n---*/\n\
         assert.throws(TypeError, () => globalThis.eval('1'));\n"
            .into(),
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    tree(tag, &files)
}

/// A refused builtin the test enters is seen however it is reached, even
/// when the test catches its refusal: the test is outside the denominator.
/// One the harness enters while it loads is the harness's.
#[test]
fn a_refused_builtin_entered_by_any_route_is_outside_the_denominator() {
    let root = routes_tree("refused-routes");
    for (name, _, called) in ROUTES {
        let expected = State::Unsupported(format!("calls {called}"));
        assert_eq!(state_of(&Ibex3, &root, name), expected, "{name}");
        // With no text scanned, the realm's report alone decides.
        let scanless = state_of(&CountsRefusedCalls(Drops::Scan), &root, name);
        assert_eq!(scanless, expected, "{name}, unscanned");
    }
    assert!(matches!(
        state_of(&Ibex3, &root, "harness-call.js"),
        State::Failed(why) if why.starts_with("harness: TypeError")
    ));
    // An entry by the harness first does not hide the test's own later.
    assert_eq!(
        state_of(&Ibex3, &root, "after-harness-call.js"),
        State::Unsupported("calls eval".into())
    );
    std::fs::remove_dir_all(root).unwrap();
}

/// The scan reads the calls the refused-calls tree makes; the realm's report
/// alone puts each outside the denominator too.
#[test]
fn the_realms_report_alone_finds_each_scanned_call() {
    let root = refused_calls_tree("refused-calls-unscanned");
    for (name, called) in [
        ("direct-eval.js", "eval"),
        ("indirect-eval.js", "eval"),
        ("new-function.js", "Function"),
        ("module-function.js", "Function"),
        ("runtime-negative.js", "eval"),
    ] {
        assert_eq!(
            state_of(&CountsRefusedCalls(Drops::Scan), &root, name),
            State::Unsupported(format!("calls {called}")),
            "{name}"
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// Ignoring the realm's report, each route's caught refusal is counted as a
/// pass: the false pass the report exists to refuse.
#[test]
fn seeded_engine_that_ignores_the_realms_report_is_refused() {
    let root = routes_tree("refused-routes-seed");
    for (name, _, _) in ROUTES {
        assert_eq!(
            state_of(&CountsRefusedCalls(Drops::Report), &root, name),
            State::Passed,
            "{name}"
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// The test's own entry to a refused builtin decides before a refusal of the
/// run: a module that enters `eval`, catches it and leaves its evaluation
/// pending is outside the denominator. A getter the realm runs while naming
/// a thrown value is not the test's call: the test still fails.
#[test]
fn the_tests_own_call_decides_and_naming_a_thrown_value_does_not() {
    let root = tree(
        "called-precedence",
        &[
            (
                "pending-after-eval.js",
                &format!(
                    "{MODULE}try {{ globalThis.eval('0'); }} catch (e) {{}}\n\
                     await new Promise(() => {{}});\n"
                ),
            ),
            (
                "getter-calls-eval.js",
                &format!(
                    "{STRICT}throw {{ get constructor() {{ \
                     try {{ globalThis.eval('0'); }} catch (e) {{}} return Object; }} }};\n"
                ),
            ),
        ],
    );
    assert_eq!(
        state_of(&Ibex3, &root, "pending-after-eval.js"),
        State::Unsupported("calls eval".into())
    );
    // Without the realm's report the same run is refused as pending.
    let unreported = state_of(
        &CountsRefusedCalls(Drops::Report),
        &root,
        "pending-after-eval.js",
    );
    assert!(
        matches!(&unreported, State::Refused(code, _) if code == "ibex3.pending"),
        "{unreported:?}"
    );
    let state = state_of(&Ibex3, &root, "getter-calls-eval.js");
    assert!(
        matches!(&state, State::Failed(why) if why.starts_with("threw Object")),
        "{state:?}"
    );
    std::fs::remove_dir_all(root).unwrap();
}
