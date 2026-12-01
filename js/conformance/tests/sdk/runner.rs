#[allow(dead_code)]
pub mod platform_cases;
pub mod trace;

use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::{compile_graph_for_schedule_11, compile_graph_with_provenance, Provenance};
use exact_js_intl::EN;
use exact_js_normalize::Unicode18;
use exact_js_regexp::{RegExp, REGEXP_WITH_PROPERTIES};
use exact_js_structured_clone::StructuredClone;
use exact_js_syntax::{analyze, modules, Diagnostic, Mode};
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{platform::HostEntry, *};
use exact_js_vm_api::{EncodedSnapshot, TurnOutcome};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use trace::Trace;

const BELL: &str = "export function silence(request) {}";
const BELL_ENTRY: HostEntry<'static> = HostEntry {
    module: "@fixture/bell",
    name: "silence",
    operation: trace::SILENCE,
    arguments: 1,
    asynchronous: true,
};
const LIMITS: Limits = Limits {
    heap_bytes: 64 << 20,
    call_fuel: 32_000_000,
    task_fuel: 32_000_000,
    snapshot_holder_bytes: 128 << 20,
};

#[derive(Clone, Copy)]
pub enum Schedule {
    Current,
    Eleven,
}

impl Schedule {
    pub fn artifact(
        self,
        module: &exact_js_syntax::hir::Module,
    ) -> exact_js_syntax::Result<bytecode::BytecodeArtifact> {
        match self {
            Self::Current => exact_js_compile::compile_artifact(module),
            Self::Eleven => exact_js_compile::compile_artifact_for_schedule_11(module),
        }
    }

    fn ledger(self) -> &'static str {
        match self {
            Self::Current => include_str!("ledger.tsv"),
            Self::Eleven => include_str!("ledger-11.tsv"),
        }
    }
}

#[derive(Deserialize)]
struct Matrix {
    bundle: Vec<Fixture>,
}

#[derive(Deserialize)]
pub struct Fixture {
    pub name: String,
    #[serde(default)]
    pub sha256: String,
    pub operation: String,
    pub answer: String,
    #[serde(skip)]
    pub trace: String,
    /// Fuel readings only: no checkpoint is taken.
    #[serde(skip)]
    pub measure_only: bool,
    /// A platform module replaced by a seeded variant.
    #[serde(skip)]
    pub seeded_unit: Option<(&'static str, String)>,
}

#[derive(Default)]
pub struct Reading {
    pub stage: &'static str,
    pub units: u32,
    pub fuel: u64,
    pub setup_fuel: u64,
    pub bytes: usize,
    pub stop: String,
    pub checkpoint: String,
    pub answer: String,
    pub digest: String,
    pub operations: Vec<u32>,
}

impl Reading {
    fn line(&self, name: &str) -> String {
        format!(
            "{name}\t{}\t{}\t{}\t{}\t{}\t{:?}\n",
            self.stage,
            unit_names(self.units),
            self.fuel,
            self.bytes,
            self.checkpoint,
            self.stop
        )
    }

    fn meter(&mut self, realm: &Realm) {
        self.fuel = realm.fuel_spent();
        self.bytes = realm.charged_bytes();
    }
}

fn unit_names(bits: u32) -> String {
    [
        BuiltinUnit::Core,
        BuiltinUnit::RegExp,
        BuiltinUnit::TypedArrays,
        BuiltinUnit::Proxy,
        BuiltinUnit::Intl,
        BuiltinUnit::BigInt,
        BuiltinUnit::WeakRef,
        BuiltinUnit::Normalize,
        BuiltinUnit::StructuredClone,
        BuiltinUnit::RegExpProperties,
        BuiltinUnit::Console,
        BuiltinUnit::Fetch,
        BuiltinUnit::Url,
        BuiltinUnit::TextEncoding,
        BuiltinUnit::Timers,
        BuiltinUnit::WebSocket,
    ]
    .into_iter()
    .filter(|u| bits & *u as u32 != 0)
    .map(|u| format!("{u:?}"))
    .collect::<Vec<_>>()
    .join(",")
}

fn realm(units: u32) -> Realm {
    let has = |u: BuiltinUnit| units & u as u32 != 0;
    let inputs = SessionInputs::default();
    let mut realm = match (has(BuiltinUnit::TypedArrays), has(BuiltinUnit::BigInt)) {
        (true, true) => Realm::with_builtins(LIMITS, inputs, &BigIntTypedArrays),
        (true, false) => Realm::with_builtins(LIMITS, inputs, &TypedArrays),
        (false, _) => Realm::new(LIMITS, inputs),
    };
    if has(BuiltinUnit::BigInt) {
        realm = realm.with_bigint_provider(&BigInts);
    }
    if has(BuiltinUnit::Normalize) {
        realm = realm.with_normalizer(&Unicode18);
    }
    if has(BuiltinUnit::StructuredClone) {
        realm = realm.with_structured_clone(&StructuredClone);
    }
    if has(BuiltinUnit::Intl) {
        realm = realm.with_intl(&EN);
    }
    if has(BuiltinUnit::RegExp) {
        realm = realm.with_regexp(if has(BuiltinUnit::RegExpProperties) {
            &REGEXP_WITH_PROPERTIES
        } else {
            &RegExp
        });
    }
    realm.with_throw_sites()
}

fn diagnostics(errors: &[Diagnostic], source: &str) -> String {
    let first = &errors[0];
    let original = source
        .get(first.start_offset as usize..first.end_offset as usize)
        .unwrap_or("");
    format!(
        "{} @ {}..{}: {} ({:?})",
        first.code,
        first.start_offset,
        first.end_offset,
        first.message,
        original.chars().take(60).collect::<String>()
    )
}

fn failure(
    realm: &mut Realm,
    e: Failure,
    graph: &modules::Graph,
    provenance: &Provenance,
) -> String {
    let Failure::Thrown(error) = e else {
        return format!("{e:?}");
    };
    let stack = error
        .handle
        .as_ref()
        .and_then(|handle| realm.thrown_stack(handle).ok().flatten());
    let thrown = error
        .handle
        .as_ref()
        .and_then(|handle| realm.throw_site(handle).ok().flatten());
    let stack = stack
        .as_deref()
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|line| {
            let text = line
                .trim_start()
                .strip_prefix("at function ")?
                .strip_suffix(')')?;
            let (function, pc) = text.split_once(" (pc ")?;
            Some((function.parse::<u32>().ok()?, pc.parse::<u32>().ok()?))
        });
    let locations: Vec<_> = thrown
        .into_iter()
        .chain(stack)
        .filter_map(|(function, pc)| {
            let (part, span) = provenance.position(function as usize, pc as usize)?;
            Some((&graph.parts[part].name, span))
        })
        .collect();
    let location = locations
        .iter()
        .find(|(name, _)| name.as_str() == "bundle.mjs")
        .or_else(|| locations.first());
    match location {
        Some((name, span)) => format!(
            "throw @ {name}:{}..{}: {}",
            span.start, span.end, error.text
        ),
        None => format!("throw @ unknown: {}", error.text),
    }
}

struct Checkpoint {
    during: bool,
    before: bool,
    fork: Result<Realm, Refusal>,
    image: EncodedSnapshot,
    trace: Trace,
}

impl Checkpoint {
    fn take(realm: &Realm, trace: &Trace, before: bool, during: bool) -> Result<Self, String> {
        let snapshot = realm.snapshot().map_err(|e| e.message)?;
        Ok(Self {
            before,
            during,
            image: Realm::encode_snapshot(&snapshot),
            fork: Realm::fork(&snapshot),
            trace: trace.clone(),
        })
    }
}

struct Outcome {
    answer: Option<Value>,
    fuel: u64,
    bytes: usize,
    digest: [u8; 32],
    trace: Trace,
}

fn stale(turn: &TurnOutcome) -> bool {
    matches!(&turn.failed, Some(Failure::Refused(refusal)) if refusal.code == "StaleCompletion")
}

/// Delivers every queued reply, one per turn, then each request the realm
/// still holds exactly once, refusing a second delivery and an unknown
/// request as stale. When `points` is given, the realm is checkpointed at
/// every turn boundary on the way.
fn finish_from(
    realm: &mut Realm,
    host: &mut Trace,
    id: Option<CallId>,
    mut answer: Option<Value>,
    mut points: Option<&mut Vec<Checkpoint>>,
    describe: &dyn Fn(&mut Realm, Failure) -> String,
) -> Result<Outcome, String> {
    loop {
        if let Some(points) = points.as_deref_mut() {
            points.push(Checkpoint::take(realm, host, false, answer.is_none())?);
        }
        let Some((request, completion)) = host.reply() else {
            break;
        };
        let turn = realm.deliver(realm.generation(), request, completion, host);
        if let Some(reason) = host.refusal() {
            return Err(reason.to_owned());
        }
        if let Some(failure) = turn.failed {
            return Err(describe(realm, failure));
        }
        if let Some((_, result)) = turn.settled.into_iter().find(|(call, _)| Some(*call) == id) {
            answer = Some(result.map_err(|e| describe(realm, e))?);
        }
    }
    if answer.is_none() {
        return Err("FixturePending: call is pending with no recorded completion".into());
    }
    for request in host.outstanding() {
        let turn = realm.deliver(
            realm.generation(),
            request,
            Completion::Ok(HostValue::Null),
            host,
        );
        if let Some(failure) = turn.failed {
            return Err(format!(
                "outstanding request {}: {}",
                request.0,
                describe(realm, failure)
            ));
        }
        if let Some(reason) = host.refusal() {
            return Err(reason.to_owned());
        }
        let again = realm.deliver(
            realm.generation(),
            request,
            Completion::Ok(HostValue::Null),
            host,
        );
        if !stale(&again) {
            return Err(format!(
                "request {} accepted a second completion",
                request.0
            ));
        }
    }
    let unknown = realm.deliver(
        realm.generation(),
        RequestId(u64::MAX),
        Completion::Ok(HostValue::Null),
        host,
    );
    if !stale(&unknown) {
        return Err("an unknown request accepted a completion".into());
    }
    host.finish()?;
    let image = Realm::encode_snapshot(&realm.snapshot().map_err(|e| e.message)?);
    Ok(Outcome {
        answer,
        fuel: realm.fuel_spent(),
        bytes: realm.charged_bytes(),
        digest: image.digest,
        trace: host.clone(),
    })
}

fn replay_checkpoint(
    realm: &Realm,
    point: Checkpoint,
    index: usize,
    id: Option<CallId>,
    answer: Option<&Value>,
    describe: &dyn Fn(&mut Realm, Failure) -> String,
) -> Result<Vec<(String, Outcome)>, String> {
    let replays = [
        ("fork", point.fork),
        (
            "restore",
            realm.restore_in_session(&point.image, LIMITS, None),
        ),
    ];
    let mut outcomes = Vec::new();
    for (kind, replay) in replays {
        let kind = format!("{kind} at boundary {index}");
        let mut replay = replay.map_err(|e| format!("{kind}: {}: {}", e.code, e.message))?;
        let reopened = Realm::encode_snapshot(&replay.snapshot().map_err(|e| e.message)?);
        if reopened.bytes != point.image.bytes || reopened.digest != point.image.digest {
            return Err(format!("{kind} changed the checkpoint image"));
        }
        let mut trace = point.trace.clone();
        let (call_id, settled) = if point.before {
            match replay.start_call("runFixture", &[], &[], &Shape::String, &mut trace) {
                CallOutcome::Settled(Ok(value)) => (None, Some(value)),
                CallOutcome::Pending(id) => (Some(id), None),
                CallOutcome::Settled(Err(e)) => {
                    return Err(format!("{kind}: {}", describe(&mut replay, e)));
                }
            }
        } else {
            (id, answer.filter(|_| !point.during).cloned())
        };
        let outcome = finish_from(&mut replay, &mut trace, call_id, settled, None, describe)
            .map_err(|e| format!("{kind}: {e}"))?;
        outcomes.push((kind, outcome));
    }
    Ok(outcomes)
}

fn compare_outcomes(kind: &str, outcome: &Outcome, original: &Outcome) -> Result<(), String> {
    if outcome.answer != original.answer
        || outcome.fuel != original.fuel
        || outcome.bytes != original.bytes
        || outcome.digest != original.digest
    {
        return Err(format!(
            "{kind} changed the answer, fuel, bytes or final image"
        ));
    }
    if !original.trace.same_records(&outcome.trace) {
        return Err(format!("{kind} changed the host trace"));
    }
    Ok(())
}

pub fn run(fixture: &Fixture, source: &str) -> Reading {
    run_for(fixture, source, Schedule::Current)
}

fn run_for(fixture: &Fixture, source: &str, schedule: Schedule) -> Reading {
    let mut row = Reading {
        stage: "input",
        checkpoint: "-".into(),
        ..Default::default()
    };
    row.stop = execute(fixture, source, &mut row, schedule)
        .err()
        .unwrap_or_default();
    if row.stop.starts_with("e6.strict-member")
        || row.stop.starts_with("e6.shared-memory")
        || row
            .stop
            .contains(": EvalError: Dynamic code generation is disabled")
    {
        row.stop = format!("by design: {}", row.stop);
    }
    row
}

fn execute(
    fixture: &Fixture,
    source: &str,
    row: &mut Reading,
    schedule: Schedule,
) -> Result<(), String> {
    let options = exact_js_syntax::Options {
        platform_units: platform::UNITS,
        ..Default::default()
    };
    let bundle = analyze(source, Mode::Module, &options).map_err(|e| diagnostics(&e, source))?;
    row.stage = "parsed";
    let operation = &fixture.operation;
    let wrapper = format!(
        r#"
        import * as sdk from "./bundle.mjs";
        async function fixtureOperation() {{ {operation} }}
        export function ready() {{}}
        export async function runFixture() {{
            return JSON.stringify(await fixtureOperation());
        }}
    "#
    );
    let fixture_units = analyze(&wrapper, Mode::Module, &options)
        .map_err(|e| diagnostics(&e, &wrapper))?
        .required_units;
    let units: Vec<_> =
        exact_js_platform::selected(bundle.required_units | fixture_units).collect();
    let imports: String = units
        .iter()
        .map(|unit| format!("import {:?};\n", unit.module))
        .collect();
    let wrapper = imports + &wrapper;
    let graph = modules::link("fixture.mjs", &wrapper, &options, |from, path| {
        match (from, path) {
            ("fixture.mjs", "./bundle.mjs") => Some(modules::Source {
                name: "bundle.mjs".into(),
                text: source.into(),
            }),
            ("bundle.mjs", "@fixture/bell") => Some(modules::Source {
                name: path.into(),
                text: BELL.into(),
            }),
            (from, module) if from == "fixture.mjs" || from.starts_with("exact:") => units
                .iter()
                .find(|unit| unit.module == module)
                .map(|unit| modules::Source {
                    name: unit.module.into(),
                    text: match &fixture.seeded_unit {
                        Some((module, text)) if *module == unit.module => text.clone(),
                        _ => unit.source.into(),
                    },
                }),
            _ => None,
        }
    })
    .map_err(|e| diagnostics(&e, &wrapper))?;
    let mut entries: Vec<_> = units
        .iter()
        .flat_map(|unit| unit.entries.iter().copied())
        .collect();
    if graph
        .parts
        .iter()
        .any(|part| part.name == BELL_ENTRY.module)
    {
        entries.push(BELL_ENTRY);
    }
    let compile = match schedule {
        Schedule::Current => compile_graph_with_provenance,
        Schedule::Eleven => compile_graph_for_schedule_11,
    };
    let (artifact, provenance) = compile(&graph, &entries).map_err(|e| diagnostics(&e, source))?;
    row.stage = "compiled";
    let mut realm = realm(artifact.required_units);
    let code = verify_with_units(&artifact.encode(), artifact.required_units)
        .map_err(|e| format!("{}: {}", e.code, e.message))?;
    realm.load(code).map_err(|e| format!("{e:?}"))?;
    row.stage = "linked";
    row.units = artifact.required_units;
    let mut trace = Trace::new(&fixture.trace);
    let describe = |realm: &mut Realm, e: Failure| failure(realm, e, &graph, &provenance);
    match realm.start_call("ready", &[], &[], &Shape::Unit, &mut trace) {
        CallOutcome::Settled(Err(e)) => return Err(describe(&mut realm, e)),
        CallOutcome::Settled(Ok(_)) => {}
        CallOutcome::Pending(id) => {
            finish_from(&mut realm, &mut trace, Some(id), None, None, &describe)?;
        }
    }
    row.meter(&realm);
    if let Some(reason) = trace.refusal() {
        return Err(reason.to_owned());
    }
    row.stage = "evaluated";
    row.setup_fuel = row.fuel;
    let mut points = vec![];
    let check_ready = row.units & BuiltinUnit::Intl as u32 != 0 && !fixture.measure_only;
    // Check the ready image while it is the only image held. The budget
    // also bounds the large namespace while its next turn is exercised.
    let ready = if check_ready {
        let point = Checkpoint::take(&realm, &trace, true, false)?;
        replay_checkpoint(&realm, point, 0, None, None, &describe)?
    } else {
        vec![]
    };
    let (id, answer) = match realm.start_call("runFixture", &[], &[], &Shape::String, &mut trace) {
        CallOutcome::Settled(Err(e)) => {
            row.meter(&realm);
            row.operations = trace.operations().collect();
            return Err(trace
                .refusal()
                .map(str::to_owned)
                .unwrap_or_else(|| describe(&mut realm, e)));
        }
        CallOutcome::Settled(Ok(answer)) => (None, Some(answer)),
        CallOutcome::Pending(id) => (Some(id), None),
    };
    if let Some(reason) = trace.refusal() {
        row.meter(&realm);
        return Err(reason.to_owned());
    }
    let checkpoints = (!fixture.measure_only).then_some(&mut points);
    let original = finish_from(&mut realm, &mut trace, id, answer, checkpoints, &describe);
    row.meter(&realm);
    row.operations = trace.operations().collect();
    let original = original?;
    row.stage = "ran";
    let answer = original.answer.clone().unwrap();
    row.answer = answer.text().into();
    if row.answer != fixture.answer {
        return Err(format!(
            "answer: expected {:?}, got {:?}",
            fixture.answer, row.answer
        ));
    }
    let during = points.iter().filter(|point| point.during).count();
    row.checkpoint = format!("{during} during, {} after", points.len() - during);
    if check_ready {
        row.checkpoint.insert_str(0, "1 before, ");
    }
    for (kind, outcome) in ready {
        compare_outcomes(&kind, &outcome, &original)?;
    }
    for (index, point) in points.into_iter().enumerate() {
        let index = index + usize::from(check_ready);
        for (kind, outcome) in
            replay_checkpoint(&realm, point, index, id, Some(&answer), &describe)?
        {
            compare_outcomes(&kind, &outcome, &original)?;
        }
    }
    row.digest = original
        .digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    row.stage = "equal";
    Ok(())
}

fn matrix() -> Matrix {
    let mut matrix: Matrix = toml::from_str(include_str!("../../matrix.toml")).unwrap();
    for fixture in &mut matrix.bundle {
        fixture.trace = trace::recorded(&fixture.name).into();
    }
    matrix
}

fn pinned(fixture: &Fixture, source: &str, schedule: Schedule) -> Reading {
    assert_eq!(
        format!("{:x}", Sha256::digest(source.as_bytes())),
        fixture.sha256,
        "{} digest",
        fixture.name
    );
    run_for(fixture, source, schedule)
}

pub fn ledger(bundles: &Path, schedule: Schedule) -> String {
    matrix()
        .bundle
        .iter()
        .map(|fixture| {
            let path = bundles.join(format!("{}.mjs", fixture.name));
            let source =
                fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            pinned(fixture, &source, schedule).line(&fixture.name)
        })
        .collect()
}

#[allow(dead_code)]
pub fn replay(read: impl Fn(&str) -> String, schedule: Schedule) -> String {
    let by_name: std::collections::BTreeMap<_, _> = matrix()
        .bundle
        .into_iter()
        .map(|f| (f.name.clone(), f))
        .collect();
    schedule
        .ledger()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (name, stage) = (fields.next()?, fields.next()?);
            (stage == "equal").then_some(name)
        })
        .map(|name| {
            let row = pinned(&by_name[name], &read(name), schedule);
            assert_eq!(row.stage, "equal", "{name}: {}", row.stop);
            let budget = Limits::default().call_fuel;
            assert!(
                row.setup_fuel <= budget,
                "{name}: initialization spent {} fuel, default call budget {budget}",
                row.setup_fuel
            );
            format!(
                "{name}\t{}\t{}\t{}\t{}\n",
                row.answer, row.fuel, row.bytes, row.digest
            )
        })
        .collect()
}

pub fn check(actual: &str, expected: &str) -> Result<(), String> {
    if actual == expected {
        return Ok(());
    }
    let expected: Vec<_> = expected.lines().collect();
    let actual: Vec<_> = actual.lines().collect();
    let mut changes = Vec::new();
    for index in 0..actual.len().max(expected.len()) {
        if actual.get(index) != expected.get(index) {
            changes.push(format!(
                "{}: expected {:?}, got {:?}",
                index + 1,
                expected.get(index),
                actual.get(index)
            ));
        }
    }
    Err(changes.join("\n"))
}

pub fn seeded() {
    let mut fixture = Fixture {
        name: "seed".into(),
        sha256: String::new(),
        operation: "return sdk.n;".into(),
        answer: "1".into(),
        trace: String::new(),
        measure_only: false,
        seeded_unit: None,
    };
    let source = r#"export const n = 1; export const text = 'exact:fetch: function request() {}';"#;
    let good = run(&fixture, source);
    assert_eq!(good.stage, "equal", "{}", good.stop);
    assert_eq!(good.units & platform::UNITS, 0);
    fixture.answer = "2".into();
    let wrong = run(&fixture, source);
    assert_eq!(wrong.stage, "ran", "{}", wrong.stop);
    assert!(wrong.stop.starts_with("answer:"));
    assert!(check(&wrong.line("seed"), &good.line("seed")).is_err());
    assert!(check(&good.line("seed"), &wrong.line("seed")).is_err());
    let mut host = Trace::new("");
    host.post(RequestId(1), trace::SILENCE, vec![]);
    assert!(host.finish().unwrap_err().starts_with("unrecorded request"));
}
