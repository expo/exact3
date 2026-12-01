#![forbid(unsafe_code)]
//! The drawn family of programs over the fetch family of globals
//! (`family.mjs`): each program is built and started through the bridge,
//! run against the scripted host, and must log what the reference logged
//! and send what it sent. Every turn boundary is checkpointed; a fork and
//! a restore from each must finish with the unbroken run's log, host
//! record, fuel, bytes and final image.
#[path = "family/host.rs"]
mod host;

use exact_js_bridge::Manifest;
use exact_js_syntax::modules::Source;
use exact_js_vm_api::*;
use host::Script;
use serde_json::Value as Json;
use std::collections::BTreeMap;

const LIMITS: Limits = Limits {
    heap_bytes: 64 << 20,
    call_fuel: 16_000_000,
    task_fuel: 1_000_000,
    snapshot_holder_bytes: 64 << 20,
};

/// Where the reference and this platform differ by intent. A log line that
/// holds the marker is left out of the comparison and held to `ours`.
const INTENDED: &[(&str, &str, &str)] = &[(
    " phase ",
    " phase true 2",
    "the reference clears currentTarget and eventPhase when the first \
     listener of a dispatch returns; here every listener of a dispatch \
     reads the target and the at-target phase",
)];

fn manifest() -> Manifest<'static> {
    let mut manifest = Manifest {
        units: platform::AUTHOR_UNITS | BuiltinUnit::RegExp as u32 | BuiltinUnit::TypedArrays as u32,
        ..Default::default()
    };
    manifest.providers.regexp = Some(&exact_js_regexp::RegExp);
    manifest.providers.typed = Some(&exact_js_typed_arrays::TypedArrays);
    manifest
}

fn source(program: &Json) -> Source {
    Source {
        name: "family.ts".into(),
        text: format!(
            "export async function run() {{\n{}\n{}\nreturn JSON.stringify(out);\n}}\n",
            program["prelude"].as_str().unwrap(),
            program["body"].as_str().unwrap()
        ),
    }
}

#[derive(Debug, PartialEq)]
struct Outcome {
    log: String,
    records: Vec<Json>,
    fuel: u64,
    bytes: usize,
    digest: [u8; 32],
}

struct Point<R> {
    fork: Result<R, Refusal>,
    image: EncodedSnapshot,
    host: Script,
    log: Option<String>,
}

fn thrown(failure: Failure) -> String {
    match failure {
        Failure::Thrown(thrown) => thrown.text,
        other => format!("{other:?}"),
    }
}

/// Delivers what the script and the clock hold, one completion a turn, to
/// their end. With `points`, checkpoints at every turn boundary.
fn drive<R: JsRealm>(
    realm: &mut R,
    host: &mut Script,
    call: Option<CallId>,
    mut log: Option<String>,
    mut points: Option<&mut Vec<Point<R>>>,
) -> Result<Outcome, String> {
    loop {
        if let Some(points) = points.as_deref_mut() {
            let snapshot = realm.snapshot().map_err(|e| e.message)?;
            points.push(Point {
                fork: R::fork(&snapshot),
                image: R::encode_snapshot(&snapshot),
                host: host.clone(),
                log: log.clone(),
            });
        }
        let Some((request, completion)) = host.next() else {
            break;
        };
        let turn = realm.deliver(realm.generation(), request, completion, host);
        if let Some(reason) = &host.refusal {
            return Err(format!("host: {reason}"));
        }
        if let Some(failure) = turn.failed {
            return Err(format!("turn: {}", thrown(failure)));
        }
        for (id, result) in turn.settled {
            if Some(id) == call {
                log = Some(result.map_err(thrown)?.text().to_owned());
            }
        }
    }
    let log = log.ok_or("pending when the script and the clock ran out")?;
    let snapshot = realm.snapshot().map_err(|e| e.message)?;
    Ok(Outcome {
        log,
        records: host.records.clone(),
        fuel: realm.fuel_spent(),
        bytes: realm.charged_bytes(),
        digest: R::encode_snapshot(&snapshot).digest,
    })
}

/// The first difference between this run and the reference's record.
fn compare(program: &Json, outcome: &Outcome) -> Result<(), String> {
    let ours: Vec<String> = serde_json::from_str(&outcome.log).map_err(|e| e.to_string())?;
    let reference: Vec<&str> = program["log"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    for (marker, held, _) in INTENDED {
        if let Some(line) = ours
            .iter()
            .find(|line| line.contains(marker) && !line.ends_with(held))
        {
            return Err(format!("log: {line:?} is not held to {held:?}"));
        }
    }
    let kept = |line: &&str| !INTENDED.iter().any(|(marker, _, _)| line.contains(marker));
    let ours: Vec<&str> = ours.iter().map(String::as_str).filter(kept).collect();
    let reference: Vec<&str> = reference.into_iter().filter(kept).collect();
    if let Some(at) = (0..ours.len().max(reference.len())).find(|&i| ours.get(i) != reference.get(i))
    {
        return Err(format!(
            "log line {at}: reference {:?}, here {:?}",
            reference.get(at),
            ours.get(at)
        ));
    }
    let sent = program["host"].as_array().unwrap();
    if let Some(at) =
        (0..sent.len().max(outcome.records.len())).find(|&i| sent.get(i) != outcome.records.get(i))
    {
        return Err(format!(
            "host record {at}: reference {:?}, here {:?}",
            sent.get(at).map(Json::to_string),
            outcome.records.get(at).map(Json::to_string)
        ));
    }
    Ok(())
}

fn run(program: &Json) -> Result<usize, String> {
    let manifest = manifest();
    let mut host = Script::new(&program["script"]);
    let started = exact_js_authoring::start(
        &manifest,
        &source(program),
        |_, _| None,
        LIMITS,
        SessionInputs::default(),
        &mut host,
    )
    .map_err(|errors| {
        let all: Vec<_> = errors
            .iter()
            .map(|e| format!("{}: {}", e.code, e.message))
            .collect();
        format!("build: {}", all.join("; "))
    })?;
    let mut realm = started.realm;
    let (call, log) = match realm.start_call("run", &[], &[], &Shape::String, &mut host) {
        CallOutcome::Pending(id) => (Some(id), None),
        CallOutcome::Settled(Ok(value)) => (None, Some(value.text().to_owned())),
        CallOutcome::Settled(Err(failure)) => return Err(format!("call: {}", thrown(failure))),
    };
    if let Some(reason) = &host.refusal {
        return Err(format!("host: {reason}"));
    }
    let mut points = vec![];
    let live = drive(&mut realm, &mut host, call, log, Some(&mut points))?;
    compare(program, &live)?;
    let boundaries = points.len();
    for (index, point) in points.into_iter().enumerate() {
        let replays = [
            ("fork", point.fork),
            ("restore", manifest.restore_checkpoint(&point.image, LIMITS)),
        ];
        for (kind, replay) in replays {
            let at = format!("{kind} at boundary {index}");
            let mut replay = replay.map_err(|e| format!("{at}: {}: {}", e.code, e.message))?;
            let mut host = point.host.clone();
            let outcome = drive(&mut replay, &mut host, call, point.log.clone(), None)
                .map_err(|e| format!("{at}: {e}"))?;
            if outcome != live {
                return Err(format!(
                    "{at} changed the log, the host's record, fuel, bytes or the final image"
                ));
            }
        }
    }
    Ok(boundaries)
}

fn family() -> Vec<Json> {
    include_str!("../traces/family.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A failure with its digits and quoted text removed, to count like ones.
fn class(failure: &str) -> String {
    let mut text: String = failure
        .chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect();
    text.truncate(110);
    text
}

#[test]
fn every_program_of_the_family_logs_and_sends_what_the_reference_did() {
    let programs = family();
    let results: Vec<(String, Result<usize, String>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = programs
            .chunks(programs.len().div_ceil(8))
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|program| (program["name"].as_str().unwrap().to_owned(), run(program)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    });
    let mut differing: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut boundaries = 0;
    for (name, result) in &results {
        match result {
            Ok(n) => boundaries += n,
            Err(failure) => {
                let kind = name.split('-').next().unwrap().to_owned();
                differing
                    .entry((kind, class(failure)))
                    .or_default()
                    .push(format!("{name}: {failure}"));
            }
        }
    }
    let equal = results.iter().filter(|(_, result)| result.is_ok()).count();
    println!(
        "{} programs\t{equal} equal\t{} differing\t{boundaries} turn boundaries forked and restored",
        results.len(),
        results.len() - equal
    );
    let mut report = String::new();
    for ((kind, class), list) in &differing {
        report.push_str(&format!("{}\t{kind}\t{class}\n\t{}\n", list.len(), list[0]));
    }
    assert!(differing.is_empty(), "\n{report}");
    assert_eq!(results.len(), 416);
}
