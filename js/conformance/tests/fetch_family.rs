#![forbid(unsafe_code)]
//! The drawn family of programs over the fetch family of globals
//! (`family.mjs`): each program is built and started through the bridge,
//! run against the scripted host, and must log what the reference logged
//! and send what it sent. Every turn boundary is checkpointed; a fork and
//! a restore from each must finish with the unbroken run's log, host
//! record, fuel, bytes and final image.
#[path = "family/host.rs"]
mod host;
#[path = "family/hostile.rs"]
mod hostile;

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
/// holds the marker is left out of the comparison; here such a line ends
/// with the held text, or with none held there is no such line.
const INTENDED: &[(&str, Option<&str>, &str)] = &[
    (
        " phase ",
        Some(" phase true 2"),
        "the reference clears currentTarget and eventPhase when the first \
         listener of a dispatch returns; here every listener of a dispatch \
         reads the target and the at-target phase",
    ),
    (
        " across a release ",
        Some(" rejected TypeError/TypeError: Invalid state: Releasing reader"),
        "the reference holds a chunk that has arrived in the stream's queue, \
         and a read made in the job that releases its reader takes it; here \
         a body stays with the host until a read completes, a turn later, so \
         that read is still waiting at the release and is rejected as one is",
    ),
    (
        "a later listener",
        None,
        "the reference follows a signal by an abort listener, so a listener \
         added earlier that stops the event keeps the fetch from being \
         cancelled and a Request's own signal from firing; here both follow \
         the signal's own steps, which no listener stops. Such a program is \
         held to the reference's record of its twin, the same program \
         without the stop, less the listener the stop silences",
    ),
    (
        "late in the adding dispatch",
        None,
        "the reference runs a listener added during a dispatch in that \
         dispatch; here a dispatch runs the listeners present when it began",
    ),
];

/// The kind of a hostile draw, held to its law and to no recorded log.
const HOSTILE: &str = "hostile";

/// The law of a hostile draw: the program ran to its last line, and that
/// line names no promise still pending.
fn settled(outcome: &Outcome) -> Result<(), String> {
    let log: Vec<String> = serde_json::from_str(&outcome.log).map_err(|e| e.to_string())?;
    match log.last().map(String::as_str) {
        Some("unsettled ") => Ok(()),
        Some(line) if line.starts_with("unsettled ") => Err(format!("never settled: {line}")),
        other => Err(format!("the program did not reach its end: {other:?}")),
    }
}

/// The third difference: a listener that throws. The reference reports
/// the exception to its uncaught handler and the program runs on. Here the
/// dispatch finishes, and the exception then fails the turn with it.
const REPORT: &str = "report";

fn manifest() -> Manifest<'static> {
    let mut manifest = Manifest {
        units: platform::AUTHOR_UNITS
            | BuiltinUnit::RegExp as u32
            | BuiltinUnit::TypedArrays as u32,
        ..Default::default()
    };
    manifest.providers.regexp = Some(&exact_js_regexp::RegExp);
    manifest.providers.typed = Some(&exact_js_typed_arrays::TypedArrays);
    manifest
}

/// The recorder reads a program's log after the jobs its last statement
/// left have run; here the program waits the same jobs out.
const FLUSH: &str = "for (let job = 0; job < 64; ++job) await undefined;";

fn source(program: &Json) -> Source {
    Source {
        name: "family.ts".into(),
        text: format!(
            "export async function run() {{\n{}\n{}\n{FLUSH}\nreturn JSON.stringify(out);\n}}\n",
            program["prelude"].as_str().unwrap(),
            program["body"].as_str().unwrap()
        ),
    }
}

#[derive(Debug, PartialEq)]
struct Outcome {
    log: String,
    records: Vec<Json>,
    replaced: Vec<&'static str>,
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
        replaced: host.replaced.clone(),
        fuel: realm.fuel_spent(),
        bytes: realm.charged_bytes(),
        digest: R::encode_snapshot(&snapshot).digest,
    })
}

/// The first difference between this run and the reference's record.
fn compare(program: &Json, outcome: &Outcome) -> Result<(), String> {
    if program["kind"] == HOSTILE {
        return settled(outcome);
    }
    let ours: Vec<String> = serde_json::from_str(&outcome.log).map_err(|e| e.to_string())?;
    let program = program.get("twin").unwrap_or(program);
    let reference: Vec<&str> = program["log"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    for (marker, held, _) in INTENDED {
        let strays = |line: &&String| match held {
            Some(held) => line.contains(marker) && !line.ends_with(held),
            None => line.contains(marker),
        };
        if let Some(line) = ours.iter().find(strays) {
            return Err(format!("log: {line:?} is not held to {held:?}"));
        }
    }
    let kept = |line: &&str| !INTENDED.iter().any(|(marker, _, _)| line.contains(marker));
    let ours: Vec<&str> = ours.iter().map(String::as_str).filter(kept).collect();
    let reference: Vec<&str> = reference.into_iter().filter(kept).collect();
    if let Some(at) =
        (0..ours.len().max(reference.len())).find(|&i| ours.get(i) != reference.get(i))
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

/// A program's run: the turn boundaries it was forked and restored at, or
/// none for a program that ends at a listener's exception.
fn run(program: &Json) -> Result<Option<usize>, String> {
    let reported = program["host"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["op"] == REPORT);
    let outcome = replayed(program, None).map(|live| live.0);
    match (reported, outcome) {
        (None, outcome) => outcome.map(Some),
        (Some(report), Err(failure)) => {
            let text = report["text"].as_str().unwrap();
            let message = text.split_once(": ").map_or(text, |parts| parts.1);
            if failure
                .split_once(": ")
                .is_some_and(|parts| parts.1.ends_with(message))
            {
                Ok(None)
            } else {
                Err(format!("a listener threw {text:?}; here {failure}"))
            }
        }
        (Some(_), Ok(_)) => Err("a listener threw and the run did not fail".into()),
    }
}

/// Runs a program live, compares it, and replays it from every boundary.
/// `tampered` is a boundary whose replay is handed a host that has
/// recorded something the live run's host did not: a seed for the check.
fn replayed(program: &Json, tampered: Option<usize>) -> Result<(usize, Outcome), String> {
    let manifest = manifest();
    let mut host = Script::new(&program["script"]);
    host.late = program["late"] == true;
    host.both = program["both"] == true;
    host.cancelled = program.get("cancelled").cloned();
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
            if tampered == Some(index) {
                host.records.push(Json::Null);
            }
            let outcome = drive(&mut replay, &mut host, call, point.log.clone(), None)
                .map_err(|e| format!("{at}: {e}"))?;
            if outcome != live {
                return Err(format!(
                    "{at} changed the log, the host's record, fuel, bytes or the final image"
                ));
            }
        }
    }
    Ok((boundaries, live))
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
    let results: Vec<(String, Result<Option<usize>, String>)> = std::thread::scope(|scope| {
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
    let (mut equal, mut ended, mut boundaries) = (0, 0, 0);
    for (name, result) in &results {
        match result {
            Ok(Some(n)) => {
                equal += 1;
                boundaries += n;
            }
            Ok(None) => ended += 1,
            Err(failure) => {
                let kind = name.split('-').next().unwrap().to_owned();
                differing
                    .entry((kind, class(failure)))
                    .or_default()
                    .push(format!("{name}: {failure}"));
            }
        }
    }
    println!(
        "{} programs\t{equal} equal\t{ended} ended at a listener's exception\t{} differing\t{boundaries} turn boundaries forked and restored",
        results.len(),
        results.len() - equal - ended
    );
    let mut report = String::new();
    for ((kind, class), list) in &differing {
        report.push_str(&format!("{}\t{kind}\t{class}\n\t{}\n", list.len(), list[0]));
    }
    assert!(differing.is_empty(), "\n{report}");
    assert_eq!(results.len(), 480);
}

/// Runs each program on eight threads, in order.
fn each<T: Send>(programs: &[Json], run: impl Fn(&Json) -> T + Sync) -> Vec<T> {
    std::thread::scope(|scope| {
        let workers: Vec<_> = programs
            .chunks(programs.len().div_ceil(8))
            .map(|part| scope.spawn(|| part.iter().map(&run).collect::<Vec<_>>()))
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect()
    })
}

/// Every hostile draw settles each promise its program holds and fails no
/// turn, live and from a fork and a restore at every turn boundary; and
/// the draws put a cancel against a queued completion of each request.
#[test]
fn every_reply_a_host_may_send_settles_every_promise_and_fails_no_turn() {
    let programs = hostile::draw();
    let results = each(&programs, |program| replayed(program, None));
    let mut failing: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut replaced: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut held, mut boundaries) = (0, 0);
    for (program, result) in programs.iter().zip(&results) {
        match result {
            Ok((n, live)) => {
                held += 1;
                boundaries += n;
                for kind in &live.replaced {
                    *replaced.entry(kind).or_default() += 1;
                }
            }
            Err(failure) => {
                let shape = program["shape"].as_str().unwrap().to_owned();
                failing
                    .entry((shape, class(failure)))
                    .or_default()
                    .push(format!("{}: {failure}", program["name"]));
            }
        }
    }
    println!(
        "{} hostile draws\t{held} hold the law\t{} break it\t{boundaries} turn boundaries forked and restored\tqueued completions a cancel replaced: {replaced:?}",
        programs.len(),
        programs.len() - held
    );
    let mut report = String::new();
    for ((shape, class), list) in &failing {
        report.push_str(&format!(
            "{}\t{shape}\t{class}\n\t{}\n",
            list.len(),
            list[0]
        ));
    }
    assert!(failing.is_empty(), "\n{report}");
    assert_eq!(programs.len(), 704);
    for kind in ["head", "read", "write"] {
        assert!(
            replaced.get(kind).copied().unwrap_or(0) >= 4,
            "{kind}: {replaced:?}"
        );
    }
}

/// The seed: a host that delivers the completion it had queued and the
/// cancel's null as well, which the contract forbids. The engine refuses
/// the second as stale and the turn fails, at each request of a fetch.
#[test]
fn seeded_host_that_keeps_a_queued_completion_past_a_cancel_fails_the_turn() {
    let mut programs = hostile::draw();
    programs.retain(|program| !program["name"].as_str().unwrap().contains("socket"));
    let live = each(&programs, |program| replayed(program, None));
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut seeded = vec![];
    for (program, live) in programs.iter().zip(live) {
        let (_, live) = live.unwrap_or_else(|e| panic!("{}: {e}", program["name"]));
        if let Some(kind) = live.replaced.first() {
            *seen.entry(kind).or_default() += 1;
            let mut program = program.clone();
            program["both"] = Json::Bool(true);
            seeded.push(program);
        }
    }
    println!(
        "{} draws put a cancel against a queued completion: {seen:?}",
        seeded.len()
    );
    for failure in each(&seeded, |program| replayed(program, None).map(|_| ()).err()) {
        let failure = failure.expect("the seeded host was accepted");
        assert!(failure.contains("StaleCompletion"), "{failure}");
    }
    for kind in ["head", "read", "write"] {
        assert!(
            seen.get(kind).copied().unwrap_or(0) >= 2,
            "{kind}: {seen:?}"
        );
    }
}

/// A binary frame for a socket that takes blobs is refused by name: the
/// turn that delivers it fails with the fix, and the socket listens on.
#[test]
fn a_binary_frame_for_a_socket_that_takes_blobs_fails_its_turn_by_name() {
    let program = serde_json::json!({
        "prelude": "const out = []; const sleep = ms => new Promise(done => setTimeout(done, ms)); const bytes = new Uint8Array(1);",
        "body": "const ws = new WebSocket('wss://fixture.invalid/s');\nws.onmessage = e => out.push(typeof e.data);\nws.onclose = e => out.push('closed ' + e.code);\nawait sleep(50);",
        "script": [{"at": 5, "socket": 1, "open": true}, {"at": 15, "socket": 1, "binary": "0102"},
            {"at": 25, "socket": 1, "text": "after"}, {"at": 35, "socket": 1, "close": [1000, ""]}],
    });
    let manifest = manifest();
    let mut host = Script::new(&program["script"]);
    let started = exact_js_authoring::start(
        &manifest,
        &source(&program),
        |_, _| None,
        LIMITS,
        SessionInputs::default(),
        &mut host,
    )
    .unwrap_or_else(|errors| panic!("{errors:?}"));
    let mut realm = started.realm;
    let CallOutcome::Pending(call) = realm.start_call("run", &[], &[], &Shape::String, &mut host)
    else {
        panic!("the program did not wait")
    };
    let (mut failures, mut log) = (vec![], None);
    while let Some((request, completion)) = host.next() {
        let turn = realm.deliver(realm.generation(), request, completion, &mut host);
        failures.extend(turn.failed.map(thrown));
        for (id, result) in turn.settled {
            if id == call {
                log = Some(result.map_err(thrown).unwrap().text().to_owned());
            }
        }
    }
    assert_eq!(host.refusal, None);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains(r#"set binaryType = "arraybuffer""#),
        "{failures:?}"
    );
    assert_eq!(log.as_deref(), Some(r#"["string","closed 1000"]"#));
}

/// The first program of a kind that `wanted` picks.
fn first(programs: &[Json], kind: &str, wanted: impl Fn(&Json) -> bool) -> Json {
    programs
        .iter()
        .find(|program| program["kind"] == kind && wanted(program))
        .unwrap_or_else(|| panic!("no {kind} program to seed"))
        .clone()
}

fn sends(program: &Json, op: &str) -> bool {
    let records = program["host"].as_array().unwrap();
    records.iter().any(|record| record["op"] == op)
}

fn refused(program: &Json, with: &str) {
    let failure = run(program)
        .err()
        .unwrap_or_else(|| panic!("{}: the seeded record was accepted", program["name"]));
    assert!(failure.contains(with), "{}: {failure}", program["name"]);
}

/// Each seed changes a record out of band, so that it says something the
/// modules do not do; the check must refuse it, and say where.
#[test]
fn seeded_changes_to_a_record_are_refused() {
    let programs = family();
    let plain = |program: &Json| !sends(program, REPORT);
    // A log line the program does not write, in each kind.
    for kind in ["events", "abort", "request", "response", "fetch", "socket"] {
        let mut program = first(&programs, kind, plain);
        let log = program["log"].as_array_mut().unwrap();
        let last = log.len() - 1;
        log[last] = Json::String("seeded".into());
        refused(&program, "reference Some(\"seeded\")");
    }
    // An abort that reaches the host: without its cancel, with its cancel
    // a record late, and where no cancel was sent.
    let mut program = first(&programs, "fetch", |p| sends(p, "fetch.cancel"));
    let records = program["host"].as_array_mut().unwrap();
    let at = records
        .iter()
        .position(|r| r["op"] == "fetch.cancel")
        .unwrap();
    let cancel = records.remove(at);
    refused(&program, "host record");
    let mut program = first(&programs, "fetch", |p| {
        !sends(p, "fetch.cancel") && p["body"].as_str().unwrap().contains("abort(")
    });
    program["host"].as_array_mut().unwrap().push(cancel);
    refused(&program, "host record");
    // A request body: its bytes, and a chunk of a streamed one.
    let mut program = first(&programs, "fetch", |p| {
        p["host"][0]["body"]
            .as_str()
            .is_some_and(|body| body != "stream" && !body.is_empty())
    });
    program["host"][0]["body"] = Json::String("00".into());
    refused(&program, "host record 0");
    let mut program = first(&programs, "fetch", |p| sends(p, "fetch.write"));
    let records = program["host"].as_array_mut().unwrap();
    let at = records
        .iter()
        .position(|r| r["op"] == "fetch.write")
        .unwrap();
    records[at]["hex"] = Json::String("00".into());
    refused(&program, &format!("host record {at}"));
    // A reply that arrives a step later than the reference had it.
    let mut program = first(&programs, "fetch", |p| {
        let log = p["log"].as_array().unwrap();
        !p["body"].as_str().unwrap().contains("AbortController")
            && log
                .iter()
                .any(|line| line.as_str().unwrap().starts_with("resolved"))
    });
    for event in program["script"].as_array_mut().unwrap() {
        event["at"] = Json::from(event["at"].as_u64().unwrap() + 10);
    }
    refused(&program, "log line");
    // A socket frame: the bytes received and the bytes sent.
    let binary = |p: &Json| {
        p["script"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["binary"].as_str().is_some_and(|hex| !hex.is_empty()))
    };
    let mut program = first(&programs, "socket", binary);
    for event in program["script"].as_array_mut().unwrap() {
        if event.get("binary").is_some() {
            event["binary"] = Json::String("aa".into());
        }
    }
    refused(&program, "log line");
    let mut program = first(&programs, "socket", |p| sends(p, "socket.send"));
    let records = program["host"].as_array_mut().unwrap();
    let at = records
        .iter()
        .position(|r| r["op"] == "socket.send")
        .unwrap();
    records.remove(at);
    refused(&program, &format!("host record {at}"));
    // A listener's exception: one the reference did not report, and one it
    // reported that is not thrown here.
    let mut program = first(&programs, "events", |p| sends(p, REPORT));
    program["host"] = Json::Array(vec![]);
    refused(&program, "L");
    let mut program = first(&programs, "events", plain);
    program["host"] = serde_json::json!([{"op": REPORT, "text": "Error/Error: seeded"}]);
    refused(&program, "a listener threw \"Error/Error: seeded\"");
    // A replay that does not end as the unbroken run did.
    let program = first(&programs, "fetch", |p| sends(p, "fetch.cancel"));
    assert_eq!(replayed(&program, None).map(|live| live.0 > 2), Ok(true));
    let failure = replayed(&program, Some(1)).err().unwrap();
    assert!(
        failure.starts_with("fork at boundary 1 changed"),
        "{failure}"
    );
}

/// The family reaches every host operation of a fetch and of a socket, the
/// abandoned connection among them.
#[test]
fn the_family_sends_every_operation_of_a_fetch_and_a_socket() {
    let programs = family();
    for op in [
        "fetch",
        "fetch.write",
        "fetch.cancel",
        "socket.open",
        "socket.send",
        "socket.close",
        "socket.abandon",
    ] {
        let count = programs.iter().filter(|program| sends(program, op)).count();
        assert!(count >= 4, "{op}: {count} programs");
    }
}

/// Pay for what you use: a program links the adapters of the globals it
/// names and of no others, whatever the manifest grants.
#[test]
fn a_program_links_only_the_adapters_it_uses() {
    use BuiltinUnit::*;
    let manifest = manifest();
    let text = Fetch as u32 | FetchText as u32;
    let bodies = Fetch as u32 | Bodies as u32;
    let signals = Abort as u32 | Events as u32;
    let listened = WebSocket as u32 | SocketEvents as u32 | Events as u32;
    let family = text | bodies | signals | listened | Streams as u32 | Request as u32;
    for (body, links) in [
        ("return 1;", 0),
        ("return String(new URL('https://fixture.invalid/a').href.length);", 0),
        // A member named for a body, in a program that holds none.
        ("const held: any = {}; return String(held.body) + String(held.clone);", 0),
        (
            "fetch('https://fixture.invalid/a').then(reply => reply.text()); return 1;",
            text,
        ),
        (
            "fetch('https://fixture.invalid/a', {method: 'POST', body: 'x'}).then(reply => reply.json()); return 1;",
            text,
        ),
        (
            "fetch('https://fixture.invalid/a', {method: 'POST', body: JSON.stringify([1])}); return 1;",
            text,
        ),
        (
            "const bytes = new Uint8Array(2); fetch('https://fixture.invalid/a', {method: 'POST', body: bytes}); return 1;",
            bodies,
        ),
        (
            "fetch('https://fixture.invalid/a').then(reply => reply.body); return 1;",
            bodies | Streams as u32,
        ),
        (
            "fetch('https://fixture.invalid/a').then(reply => reply.arrayBuffer()); return 1;",
            bodies | Streams as u32,
        ),
        (
            "fetch('https://fixture.invalid/a', {signal: AbortSignal.timeout(5)}); return 1;",
            bodies | signals,
        ),
        ("return String(new EventTarget() instanceof EventTarget);", Events as u32),
        ("return String(new AbortController().signal.aborted);", signals),
        ("return String(new ReadableStream().locked);", Streams as u32),
        (
            "return new Request('https://fixture.invalid/a').method;",
            Request as u32 | bodies | signals,
        ),
        (
            "const socket = new WebSocket('wss://fixture.invalid/s'); socket.onmessage = () => {}; return String(socket.readyState);",
            WebSocket as u32,
        ),
        (
            "const socket = new WebSocket('wss://fixture.invalid/s'); socket.addEventListener('open', () => {}); return '';",
            listened,
        ),
        (
            "const socket = new WebSocket('wss://fixture.invalid/s'); socket.binaryType = 'arraybuffer'; return '';",
            listened,
        ),
    ] {
        let source = Source {
            name: "uses.ts".into(),
            text: format!("export function run() {{ {body} }}"),
        };
        let mut host = Script::new(&serde_json::json!([]));
        let started = exact_js_authoring::start(
            &manifest,
            &source,
            |_, _| None,
            LIMITS,
            SessionInputs::default(),
            &mut host,
        )
        .unwrap_or_else(|errors| panic!("{body}: {errors:?}"));
        assert_eq!(started.realm.required_units() & family, links, "{body}");
    }
}
