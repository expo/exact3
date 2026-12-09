//! One test file, run by the suite's rules over one engine, ending in exactly
//! one [`State`].
use crate::meta::{self, Meta};
use crate::vm_api::{CallOutcome, Host, HostArg, HostValue, LimitKind, RequestId};
use crate::{Called, Engine, Failure, JsRealm, Kind, Limits, Phase, Program, Refused};
use exact_js_value::Shape;
use oxc_allocator::Allocator;
use oxc_ast::ast::Expression;
use oxc_ast::AstKind;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// The line the runner prints between the harness and the test, so a failure
/// before it is attributed to the harness.
pub const HARNESS_LOADED: &str = "Test262:HarnessLoaded";

/// The end of one test file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Every run the suite asks of the file was made and passed.
    Passed,
    /// The file asks for a sloppy and a strict run; the engine has no sloppy
    /// mode, so only the strict run was made, and it passed.
    PassedStrict,
    /// The first difference from what the suite expects.
    Failed(String),
    /// The engine refused to compile it; the refusal's code and detail.
    Refused(String, String),
    /// A limit, a panic or a crash ended a run.
    Trapped(String),
    TimedOut,
    /// A `features` entry, or sloppy mode, the engine declares unsupported.
    Unsupported(String),
}

impl State {
    pub const NAMES: [&'static str; 7] = [
        "passed",
        "passed-strict",
        "failed",
        "refused",
        "trapped",
        "timed-out",
        "unsupported",
    ];
    pub fn index(&self) -> usize {
        match self {
            State::Passed => 0,
            State::PassedStrict => 1,
            State::Failed(_) => 2,
            State::Refused(..) => 3,
            State::Trapped(_) => 4,
            State::TimedOut => 5,
            State::Unsupported(_) => 6,
        }
    }
    /// True for both passing states.
    pub fn passed(&self) -> bool {
        matches!(self, State::Passed | State::PassedStrict)
    }
}

/// Where harness files and module fixtures are read from.
pub trait Files {
    fn harness(&self, name: &str) -> Result<String, String>;
    /// A file beside the test at `test_path`, named by a module specifier.
    fn fixture(&self, test_path: &str, specifier: &str) -> Option<String>;
}

/// How one run of a program ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Refused(Refused),
    Completed,
    Threw {
        name: Option<String>,
        message: String,
    },
    Trapped(String),
    /// A refusal from the realm at load or call time.
    RunRefused(String, String),
}

/// What one run produced: how it ended, what it printed when the realm
/// could still answer `printed`, where the test's own text begins in the
/// program text (after the harness prelude), and the last builtin the realm
/// refuses that the run entered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub end: End,
    pub printed: Option<String>,
    pub test_start: usize,
    pub called: Option<Called>,
}

/// Decides one run's state from the metadata. The suite's rule is [`judge`];
/// a seeded fault replaces it in a test.
pub type Judge = fn(&Meta, &Run) -> State;

/// The limits each run is given.
pub const LIMITS: Limits = Limits {
    heap_bytes: 64 << 20,
    call_fuel: 20_000_000,
    task_fuel: 20_000_000,
    snapshot_holder_bytes: 1 << 20,
};

/// Run the test at `path` with source `source`: one state for the file.
pub fn run_test<E: Engine>(
    engine: &E,
    files: &dyn Files,
    path: &str,
    source: &str,
    judge: Judge,
) -> State {
    verdict(execute(engine, files, path, source), judge)
}

/// The runs made of one test file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub meta: Meta,
    pub runs: Vec<Run>,
    /// The file asked for a sloppy run the engine does not make.
    pub sloppy_dropped: bool,
}

/// The runs a test file asks for, or the state it ends in without one.
pub type Runs = Result<Made, State>;

/// The file's state: the first run that does not pass, by `judge`. A file
/// with no run is not passed; a file whose sloppy run was not made is at
/// best `passed-strict`.
pub fn verdict(runs: Runs, judge: Judge) -> State {
    let made = match runs {
        Err(state) => return state,
        Ok(made) => made,
    };
    if made.runs.is_empty() {
        return State::Failed("the file asks for no run".into());
    }
    if let Some(s) = made
        .runs
        .iter()
        .map(|r| judge(&made.meta, r))
        .find(|s| *s != State::Passed)
    {
        return s;
    }
    if made.sloppy_dropped {
        State::PassedStrict
    } else {
        State::Passed
    }
}

/// Every run the suite's rules ask of `engine` for one test file: sloppy,
/// then strict, or the one run its flags name.
pub fn execute<E: Engine>(engine: &E, files: &dyn Files, path: &str, source: &str) -> Runs {
    let meta = match meta::parse(source) {
        Ok(m) => m,
        Err(e) => return Err(State::Failed(format!("metadata: {e}"))),
    };
    let profile = engine.profile();
    if let Some(prefix) = profile
        .unsupported_prefixes
        .iter()
        .find(|p| path.starts_with(**p))
    {
        return Err(State::Unsupported((*prefix).into()));
    }
    if let Some(f) = meta
        .features
        .iter()
        .find(|f| profile.unsupported.contains(&f.as_str()))
    {
        return Err(State::Unsupported(f.clone()));
    }
    let other = if profile.can_block {
        "CanBlockIsFalse"
    } else {
        "CanBlockIsTrue"
    };
    if meta.flag(other) {
        return Err(State::Unsupported(other.into()));
    }
    let raw = meta.flag("raw");
    let mut kinds = Vec::new();
    if meta.flag("module") {
        kinds.push(Kind::Module);
    } else if raw {
        kinds.push(Kind::Script {
            strict: meta::opens_strict(source),
        });
    } else {
        if !meta.flag("onlyStrict") {
            kinds.push(Kind::Script { strict: false });
        }
        if !meta.flag("noStrict") {
            kinds.push(Kind::Script { strict: true });
        }
    }
    let sloppy = Kind::Script { strict: false };
    let sloppy_dropped = !profile.sloppy && kinds.contains(&sloppy);
    if !profile.sloppy {
        kinds.retain(|k| *k != sloppy);
        if kinds.is_empty() {
            return Err(State::Unsupported("sloppy mode".into()));
        }
    }
    if let Some(name) = refused_call(&meta, source, profile.refused_calls) {
        return Err(State::Unsupported(format!("calls {name}")));
    }
    let mut prelude = String::new();
    // Where each harness file ends in the prelude, for attributing a refusal.
    let mut ends = Vec::new();
    if !raw {
        let mut names = vec!["assert.js", "sta.js"];
        if meta.flag("async") {
            names.push("doneprintHandle.js");
        }
        names.extend(meta.includes.iter().map(String::as_str));
        for name in names {
            match files.harness(name) {
                Ok(text) => {
                    prelude.push_str(&text);
                    prelude.push('\n');
                    ends.push((prelude.len(), name));
                }
                Err(e) => return Err(State::Failed(format!("harness file {name}: {e}"))),
            }
        }
        if meta.flag("async") {
            prelude.push_str("globalThis.$DONE = $DONE;\n");
        }
        prelude.push_str(&format!("print('{HARNESS_LOADED}');\n"));
    }
    let mut runs = Vec::new();
    for kind in kinds {
        let (head, text) = match (raw, kind) {
            (true, _) => (0, source.to_string()),
            (false, Kind::Script { strict: true }) => {
                (14, format!("\"use strict\";\n{prelude}{source}"))
            }
            (false, _) => (0, format!("{prelude}{source}")),
        };
        let test_start = text.len() - source.len();
        let mut run = run_program_with_prelude(engine, files, path, &text, kind, test_start);
        if let End::Refused(Refused::Unsupported {
            detail,
            at: Some(at),
            ..
        }) = &mut run.end
        {
            if let Some((_, name)) = ends.iter().find(|(end, _)| at.saturating_sub(head) < *end) {
                *detail = format!("in harness {name}: {detail}");
            }
        }
        runs.push(run);
    }
    Ok(Made {
        meta,
        runs,
        sloppy_dropped,
    })
}

/// The first of `names` the test's own text calls as a global function: a
/// call or `new` whose callee, through parentheses and a comma sequence's
/// last operand, is a reference to the global of that name that no
/// declaration in the text shadows. `None` for a test negative at parse or
/// resolution, whose state the compiler decides before anything runs, and
/// for a text that does not parse, which the engine judges.
pub fn refused_call(meta: &Meta, source: &str, names: &[&'static str]) -> Option<&'static str> {
    let judged_before_run = meta
        .negative
        .as_ref()
        .is_some_and(|n| n.phase != Phase::Runtime);
    if names.is_empty() || judged_before_run {
        return None;
    }
    let source_type = match meta.flag("module") {
        true => SourceType::mjs(),
        false => SourceType::script(),
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if !parsed.diagnostics.is_empty() {
        return None;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let scoping = semantic.scoping();
    let called = semantic.nodes().iter().find_map(|node| {
        let mut callee = match node.kind() {
            AstKind::CallExpression(call) => call.callee.without_parentheses(),
            AstKind::NewExpression(new) => new.callee.without_parentheses(),
            _ => return None,
        };
        while let Expression::SequenceExpression(sequence) = callee {
            callee = sequence.expressions.last()?.without_parentheses();
        }
        let Expression::Identifier(id) = callee else {
            return None;
        };
        let global = scoping
            .get_reference(id.reference_id())
            .symbol_id()
            .is_none();
        let name = names.iter().find(|name| **name == id.name.as_str())?;
        global.then_some(*name)
    });
    called
}

/// Compile and run one program text in a fresh realm.
pub fn run_program<E: Engine>(
    engine: &E,
    files: &dyn Files,
    path: &str,
    text: &str,
    kind: Kind,
) -> Run {
    run_program_with_prelude(engine, files, path, text, kind, 0)
}

fn run_program_with_prelude<E: Engine>(
    engine: &E,
    files: &dyn Files,
    path: &str,
    text: &str,
    kind: Kind,
    test_start: usize,
) -> Run {
    let fixture = |from: &str, spec: &str| files.fixture(from, spec);
    let program = Program {
        text,
        prelude_len: test_start,
        kind,
        path,
        fixture: &fixture,
    };
    let mut printed = None;
    let mut called = None;
    let end = catch_unwind(AssertUnwindSafe(|| {
        let unit = match engine.compile(&program) {
            Ok(u) => u,
            Err(r) => return End::Refused(r),
        };
        let images = std::env::var_os(IMAGES).is_some();
        // A realm whose images are taken may hold one as large as its heap.
        let limits = if images {
            Limits {
                snapshot_holder_bytes: LIMITS.heap_bytes,
                ..LIMITS
            }
        } else {
            LIMITS
        };
        let mut realm = match engine.instantiate(unit, limits) {
            Ok(r) => r,
            Err(f) => return failure(engine, None, f),
        };
        let end = run_realm(engine, &mut realm, limits, images, &mut printed);
        called = engine.called(&realm);
        end
    }))
    .unwrap_or_else(|p| {
        let text = p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        End::Trapped(format!("panic: {text}"))
    });
    Run {
        end,
        printed,
        test_start,
        called,
    }
}

/// The program's run in `realm`, then its task, reading the log into
/// `printed` while the realm can answer.
fn run_realm<E: Engine>(
    engine: &E,
    realm: &mut E::Realm,
    limits: Limits,
    images: bool,
    printed: &mut Option<String>,
) -> End {
    let mut host = Refusing;
    let end = match realm.start_call("run", &[], &[], &Shape::Unit, &mut host) {
        CallOutcome::Settled(Ok(_)) => End::Completed,
        CallOutcome::Settled(Err(f)) => failure(engine, Some(realm), f),
        CallOutcome::Pending(_) => End::Trapped("run left pending".into()),
    };
    if matches!(end, End::Trapped(_)) || realm.is_retired() {
        return end;
    }
    if images {
        if let Err(e) = round_trip(realm, limits) {
            return End::Trapped(format!("image after the run: {e}"));
        }
    }
    let turn = realm.step_task(&mut host);
    if images && !realm.is_retired() {
        if let Err(e) = round_trip(realm, limits) {
            return End::Trapped(format!("image after the task: {e}"));
        }
    }
    // The log is read before a task's failure is returned, so the
    // failure is attributed to the harness or the test by its marker.
    if !realm.is_retired() {
        if let CallOutcome::Settled(Ok(v)) =
            realm.start_call("printed", &[], &[], &Shape::String, &mut host)
        {
            *printed = Some(v.as_str().unwrap_or_default().to_string());
        }
    }
    match turn.failed {
        Some(f) if end == End::Completed => failure(engine, Some(realm), f),
        _ => end,
    }
}

/// With this variable set, every turn boundary a host could checkpoint (after
/// the run and after its task: a generator or iterator helper between pulls,
/// an awaited promise, a suspended module) encodes the realm, restores it and
/// encodes it again; a refusal or a different image traps the test, naming
/// the record that refused.
pub const IMAGES: &str = "EXACT_TEST262_IMAGES";

fn round_trip<R: JsRealm>(realm: &R, limits: Limits) -> Result<(), String> {
    let refusal =
        |step: &str, r: crate::vm_api::Refusal| format!("{step} {}: {}", r.code, r.message);
    let snapshot = realm.snapshot().map_err(|r| refusal("snapshot", r))?;
    let image = R::encode_snapshot(&snapshot);
    drop(snapshot);
    let restored = realm
        .restore_in_session(&image, limits, None)
        .map_err(|r| refusal("restore", r))?;
    let again = restored.snapshot().map_err(|r| refusal("re-snapshot", r))?;
    if R::encode_snapshot(&again).bytes != image.bytes {
        return Err("the restored realm encodes a different image".into());
    }
    Ok(())
}

fn failure<E: Engine>(engine: &E, mut realm: Option<&mut E::Realm>, f: Failure) -> End {
    match f {
        Failure::Thrown(thrown) => {
            let (name, message) = engine.thrown(&thrown, realm.as_deref_mut());
            if let (Some(realm), Some(handle)) = (realm, &thrown.handle) {
                let _ = realm.release_thrown(handle);
            }
            End::Threw { name, message }
        }
        Failure::Limit(LimitKind::Heap) => End::Trapped("heap limit".into()),
        Failure::Limit(LimitKind::Fuel) => End::Trapped("fuel limit".into()),
        Failure::Limit(LimitKind::WallBackstop) => End::Trapped("wall limit".into()),
        Failure::Refused(r) => End::RunRefused(r.code, r.message),
    }
}

/// The host double: no test posts a host operation, so one is refused.
struct Refusing;
impl Host for Refusing {
    fn post(&mut self, _: RequestId, op: u32, _: Vec<HostArg>) {
        panic!("test posted host operation {op}")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err(format!("test called host operation {op}"))
    }
}

/// The suite's rule for one run.
///
/// An early error passes a negative test only at its phase and type and
/// only when its position lies in the test's own text. A thrown error passes
/// a runtime-negative test only when the harness finished loading first (its
/// marker was printed); a throw before the marker, or one whose log could
/// not be read, is the harness's and fails every kind of test.
pub fn judge(meta: &Meta, run: &Run) -> State {
    let expected = meta.negative.as_ref();
    let harness_loaded = meta.flag("raw")
        || run
            .printed
            .as_ref()
            .is_some_and(|p| p.lines().any(|l| l == HARNESS_LOADED));
    let called = called_by_test(meta, run);
    match &run.end {
        End::Refused(Refused::Unsupported { code, detail, .. }) => {
            State::Refused(code.clone(), detail.clone())
        }
        End::Trapped(why) => State::Trapped(why.clone()),
        End::Refused(Refused::Error {
            phase,
            name,
            detail,
            at,
        }) => {
            let own = at.is_some_and(|at| at >= run.test_start);
            match expected {
                Some(n) if n.phase == *phase && n.name == *name && own => State::Passed,
                _ if !own => State::Failed(format!(
                    "{phase:?} {name} outside the test's text ({at:?}): {detail}"
                )),
                _ => State::Failed(format!("{phase:?} {name}: {detail}")),
            }
        }
        _ if expected.is_some_and(|n| n.phase != Phase::Runtime) => {
            let n = expected.unwrap();
            State::Failed(format!("expected {:?} {}, compiled", n.phase, n.name))
        }
        _ if called.is_some() => State::Unsupported(format!("calls {}", called.unwrap_or(""))),
        End::RunRefused(code, detail) => State::Refused(code.clone(), detail.clone()),
        End::Threw { name, message } => {
            let thrown = format!("{}: {message}", name.as_deref().unwrap_or("unnamed"));
            match expected {
                _ if !harness_loaded => State::Failed(format!("harness: {thrown}")),
                Some(n) if name.as_deref() == Some(n.name.as_str()) => State::Passed,
                Some(n) => State::Failed(format!("expected {}, threw {thrown}", n.name)),
                None => State::Failed(format!("threw {thrown}")),
            }
        }
        End::Completed if !harness_loaded => {
            State::Failed("completed without the harness's marker".into())
        }
        End::Completed => match expected {
            Some(n) => State::Failed(format!("expected runtime {}, completed", n.name)),
            None if meta.flag("async") => async_state(run.printed.as_deref().unwrap_or("")),
            None => State::Passed,
        },
    }
}

/// The refused builtin the run entered once the harness had loaded: from
/// the test's own text, or a harness function it called. Its refusal may
/// have been caught, so the run's end says nothing of the code it would
/// have run. A call while the harness loads is the harness's, judged by how
/// the run ended.
fn called_by_test(meta: &Meta, run: &Run) -> Option<&'static str> {
    let called = run.called?;
    let before = run.printed.as_deref()?.get(..called.printed)?;
    let loaded = meta.flag("raw") || before.lines().any(|l| l == HARNESS_LOADED);
    loaded.then_some(called.name)
}

fn async_state(printed: &str) -> State {
    if let Some(line) = printed
        .lines()
        .find(|l| l.starts_with("Test262:AsyncTestFailure:"))
    {
        State::Failed(line.to_string())
    } else if printed.lines().any(|l| l == "Test262:AsyncTestComplete") {
        State::Passed
    } else {
        State::Failed("async: $DONE not called".into())
    }
}
