//! One test file, run by the suite's rules over one engine, ending in exactly
//! one [`State`].
use crate::meta::{self, Meta};
use crate::{Engine, Failure, JsRealm, Kind, Limits, Phase, Program, Refused};
use exact_js_value::Shape;
use exact_js_vm_api::{CallOutcome, Host, HostArg, HostValue, LimitKind, RequestId};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// The line the runner prints between the harness and the test, so a failure
/// before it is attributed to the harness.
pub const HARNESS_LOADED: &str = "Test262:HarnessLoaded";

/// The end of one test file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Passed,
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
    pub const NAMES: [&'static str; 6] = [
        "passed",
        "failed",
        "refused",
        "trapped",
        "timed-out",
        "unsupported",
    ];
    pub fn index(&self) -> usize {
        match self {
            State::Passed => 0,
            State::Failed(_) => 1,
            State::Refused(..) => 2,
            State::Trapped(_) => 3,
            State::TimedOut => 4,
            State::Unsupported(_) => 5,
        }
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

/// What one run produced: how it ended and what it printed, when the realm
/// could still answer `printed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub end: End,
    pub printed: Option<String>,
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

/// The runs a test file asks for, or the state it ends in without one.
pub type Runs = Result<(Meta, Vec<Run>), State>;

/// The file's state: the first run that does not pass, by `judge`.
pub fn verdict(runs: Runs, judge: Judge) -> State {
    match runs {
        Err(state) => state,
        Ok((meta, runs)) => runs
            .iter()
            .map(|r| judge(&meta, r))
            .find(|s| *s != State::Passed)
            .unwrap_or(State::Passed),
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
    if !profile.sloppy {
        kinds.retain(|k| *k != Kind::Script { strict: false });
        if kinds.is_empty() {
            return Err(State::Unsupported("sloppy mode".into()));
        }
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
        let mut run = run_program(engine, files, path, &text, kind);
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
    Ok((meta, runs))
}

/// Compile and run one program text in a fresh realm.
pub fn run_program<E: Engine>(
    engine: &E,
    files: &dyn Files,
    path: &str,
    text: &str,
    kind: Kind,
) -> Run {
    let fixture = |spec: &str| files.fixture(path, spec);
    let program = Program {
        text,
        kind,
        path,
        fixture: &fixture,
    };
    let mut printed = None;
    let end = catch_unwind(AssertUnwindSafe(|| {
        let unit = match engine.compile(&program) {
            Ok(u) => u,
            Err(r) => return End::Refused(r),
        };
        let mut realm = match engine.instantiate(unit, LIMITS) {
            Ok(r) => r,
            Err(f) => return failure(engine, f),
        };
        let mut host = Refusing;
        let end = match realm.start_call("run", &[], &[], &Shape::Unit, &mut host) {
            CallOutcome::Settled(Ok(_)) => End::Completed,
            CallOutcome::Settled(Err(f)) => failure(engine, f),
            CallOutcome::Pending(_) => End::Trapped("run left pending".into()),
        };
        if !matches!(end, End::Trapped(_)) && !realm.is_retired() {
            let turn = realm.step_task(&mut host);
            if let Some(f) = turn.failed {
                return failure(engine, f);
            }
            if let CallOutcome::Settled(Ok(v)) =
                realm.start_call("printed", &[], &[], &Shape::String, &mut host)
            {
                printed = Some(v.as_str().unwrap_or_default().to_string());
            }
        }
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
    Run { end, printed }
}

fn failure<E: Engine>(engine: &E, f: Failure) -> End {
    match f {
        Failure::Thrown(text) => {
            let (name, message) = engine.thrown(&text);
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
pub fn judge(meta: &Meta, run: &Run) -> State {
    let expected = meta.negative.as_ref();
    // Unread output makes no claim about the harness.
    let harness_loaded = meta.flag("raw")
        || run
            .printed
            .as_ref()
            .is_none_or(|p| p.lines().any(|l| l == HARNESS_LOADED));
    match &run.end {
        End::Refused(Refused::Unsupported { code, detail, .. }) => {
            State::Refused(code.clone(), detail.clone())
        }
        End::RunRefused(code, detail) => State::Refused(code.clone(), detail.clone()),
        End::Trapped(why) => State::Trapped(why.clone()),
        End::Refused(Refused::Error {
            phase,
            name,
            detail,
        }) => match expected {
            Some(n) if n.phase == *phase && n.name == *name => State::Passed,
            _ => State::Failed(format!("{phase:?} {name}: {detail}")),
        },
        _ if expected.is_some_and(|n| n.phase != Phase::Runtime) => {
            let n = expected.unwrap();
            State::Failed(format!("expected {:?} {}, compiled", n.phase, n.name))
        }
        End::Threw { name, message } => {
            let thrown = format!("{}: {message}", name.as_deref().unwrap_or("unnamed"));
            match expected {
                Some(n) if name.as_deref() == Some(n.name.as_str()) => State::Passed,
                _ if !harness_loaded => State::Failed(format!("harness: {thrown}")),
                Some(n) => State::Failed(format!("expected {}, threw {thrown}", n.name)),
                None => State::Failed(format!("threw {thrown}")),
            }
        }
        End::Completed => match expected {
            Some(n) => State::Failed(format!("expected runtime {}, completed", n.name)),
            None if meta.flag("async") => async_state(run.printed.as_deref().unwrap_or("")),
            None => State::Passed,
        },
    }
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
