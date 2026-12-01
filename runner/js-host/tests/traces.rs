//! The recorded platform traces replayed through the product host (LLP 1189
//! §5.12): each case of `js/conformance/platform.toml` sends, through the
//! runner's requests, socket operations, continuations and logs, what node
//! sent, line by line, and answers what node answered; node's timer programs
//! answer as node's real timers did on the runner's clock.
mod support;
use exact_js_vm_api::{CallOutcome, Limits, Shape};
use exact_runner::{Console, Outcome, SocketOp};
use exact_runner_js_host::{Bounds, Work};
use serde::Deserialize;
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, VecDeque};
use support::*;

#[derive(Deserialize)]
struct Cases {
    case: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    answer: String,
    operation: String,
}

#[derive(Deserialize)]
struct Reference {
    cases: Vec<String>,
    answers: Vec<String>,
}

const GRANTS: &str = "net.fetch https://fixture.invalid\nnet.websocket wss://fixture.invalid";

fn trace(name: &str) -> &'static str {
    match name {
        "fetch" => include_str!("../../../js/conformance/traces/platform-fetch.jsonl"),
        "console" => include_str!("../../../js/conformance/traces/platform-console.jsonl"),
        "url" => include_str!("../../../js/conformance/traces/platform-url.jsonl"),
        "utf8" => include_str!("../../../js/conformance/traces/platform-utf8.jsonl"),
        "timers" => include_str!("../../../js/conformance/traces/platform-timers.jsonl"),
        "socket" => include_str!("../../../js/conformance/traces/platform-socket.jsonl"),
        "socket-idle" => include_str!("../../../js/conformance/traces/platform-socket-idle.jsonl"),
        "timers-hostile" => {
            include_str!("../../../js/conformance/traces/platform-timers-hostile.jsonl")
        }
        other => panic!("no trace for {other}"),
    }
}

/// What one replay compared, and every difference it found.
#[derive(Debug, Default)]
struct Reading {
    compared: usize,
    differing: Vec<String>,
}

/// The runner, faked at its seams, answering from a trace: each request
/// the host hands it is compared with the trace's next line and answered
/// with that line's reply. On a clock (no lines) a timer's continuation is
/// held until the clock reaches it.
struct Replay {
    lines: VecDeque<Json>,
    now: i64,
    held: Vec<(i64, u64)>,
    timers: BTreeMap<u64, Json>,
    sockets: BTreeMap<u64, Json>,
    arriving: VecDeque<(u64, Outcome)>,
    reading: Reading,
}

impl Replay {
    fn new(text: &str) -> Self {
        Self {
            lines: text
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect(),
            now: 0,
            held: Vec::new(),
            timers: BTreeMap::new(),
            sockets: BTreeMap::new(),
            arriving: VecDeque::new(),
            reading: Reading::default(),
        }
    }

    /// The trace's next line, compared with what was sent; its reply.
    fn compare(&mut self, sent: Json) -> Json {
        self.reading.compared += 1;
        let Some(mut line) = self.lines.pop_front() else {
            self.reading.differing.push(format!("unrecorded {sent}"));
            return Json::Null;
        };
        let reply = line.as_object_mut().and_then(|l| l.remove("reply"));
        if line != sent {
            self.reading
                .differing
                .push(format!("sent {sent}, recorded {line}"));
        }
        reply.unwrap_or(Json::Null)
    }

    fn frames(&mut self, token: u64, reply: &Json) {
        for frame in reply["messages"].as_array().into_iter().flatten() {
            let text = frame.as_str().unwrap_or_default();
            self.arriving.push_back((token, message("", text)));
        }
    }

    /// `work` as the runner would take it; `id` is the identity the module
    /// gave the timer or socket it runs, as the host holds it.
    fn work(&mut self, work: Work, clock: bool, id: Option<u64>) {
        match work {
            Work::Run { token, request } if request.continuation.is_some() => {
                let due = request.due_ms.unwrap() as i64;
                if clock {
                    self.held.push((due, token));
                    return;
                }
                let id = json!(id);
                let sent = json!({"op": "timer.schedule", "id": id, "delay": due - self.now});
                self.timers.insert(token, id);
                if self.compare(sent)["fire"] == json!(true) {
                    self.held.push((due, token));
                }
            }
            Work::Run { token, request } if request.socket => {
                let socket = json!(id);
                self.sockets.insert(token, socket.clone());
                let sent = json!({"op": "socket.open", "socket": socket, "url": request.url});
                let reply = self.compare(sent);
                self.arriving.push_back((token, message("open", "")));
                self.frames(token, &reply);
            }
            Work::Run { token, request } => {
                let body = (!request.body.is_empty())
                    .then(|| String::from_utf8(request.body.clone()).unwrap());
                let sent = json!({"op": "fetch", "method": request.method, "url": request.url,
                    "headers": request.headers, "body": body});
                let reply = self.compare(sent);
                let headers: Vec<(String, String)> =
                    serde_json::from_value(reply["headers"].clone()).unwrap_or_default();
                let headers: Vec<_> = (headers.iter())
                    .map(|(n, v)| (n.as_str(), v.as_str()))
                    .collect();
                let status = reply["status"].as_u64().unwrap_or(0) as u16;
                let body = reply["body"].as_str().unwrap_or_default();
                self.arriving
                    .push_back((token, response(status, &headers, body)));
            }
            Work::Send { token, op } => {
                let socket = self.sockets.get(&token).cloned().unwrap_or(Json::Null);
                match op {
                    SocketOp::Text(text) => {
                        let sent = json!({"op": "socket.send", "socket": socket, "text": text});
                        let reply = self.compare(sent);
                        self.frames(token, &reply);
                    }
                    SocketOp::Close { code, reason } => {
                        let sent = json!({"op": "socket.close", "socket": socket,
                            "code": code, "reason": reason});
                        self.compare(sent);
                        let closed = Outcome::Closed {
                            code,
                            reason,
                            was_clean: true,
                        };
                        self.arriving.push_back((token, closed));
                    }
                    other => (self.reading.differing).push(format!("sent {other:?}")),
                }
            }
            Work::Cancel { token } => {
                self.held.retain(|(_, t)| *t != token);
                if !clock {
                    let id = self.timers.get(&token).cloned().unwrap_or(Json::Null);
                    self.compare(json!({"op": "timer.cancel", "id": id}));
                }
            }
        }
    }

    fn log(&mut self, line: &str) {
        let (method, text) = line.split_once(": ").unwrap();
        let level = method.strip_prefix("console.").unwrap();
        assert_eq!(Console::named(level).unwrap().mark(text), line);
        self.compare(json!({"op": "console", "level": level, "text": text}));
    }
}

/// `operation` run through the product host against `trace`, or on the
/// runner's clock when `trace` is `None`; the answer is compared with
/// `answer`.
fn replay(operation: &str, answer: &str, trace: Option<&str>) -> Reading {
    let source = format!(
        "async function operation() {{ {operation} }}\nexport async function run() {{ return JSON.stringify(await operation()); }}"
    );
    let mut turns = start(
        &compile(&source),
        GRANTS,
        Bounds::default(),
        Limits::default(),
    );
    let clock = trace.is_none();
    let mut replay = Replay::new(trace.unwrap_or_default());
    let mut answered = match turns.start_call(0, "run", &[], &[], &Shape::String) {
        CallOutcome::Settled(answer) => Some(text(&answer)),
        CallOutcome::Pending(_) => None,
    };
    loop {
        for work in turns.host.take_work() {
            let id = match &work {
                Work::Run { token, .. } => turns.host.identity(*token),
                _ => None,
            };
            replay.work(work, clock, id);
        }
        for line in turns.host.take_logs() {
            replay.log(&line);
        }
        while let Some((token, outcome)) = replay.arriving.pop_front() {
            if let Err(why) = turns.host.arrived(replay.now, token, outcome) {
                replay.reading.differing.push(why);
            }
        }
        if let Some(turn) = turns.step() {
            if let Some(failed) = turn.failed {
                replay.reading.differing.push(format!("{failed:?}"));
            }
            if let Some((_, answer)) = turn.settled.first() {
                answered = Some(text(answer));
            }
            continue;
        }
        let Some(due) = replay.held.iter().map(|(due, _)| *due).min() else {
            break;
        };
        // The runner's clock reaches the earliest timer and hands out every
        // continuation due by then, in the order it kept them.
        replay.now = replay.now.max(due);
        let now = replay.now;
        let (due, kept) = replay.held.drain(..).partition(|(d, _)| *d <= now);
        replay.held = kept;
        for (_, token) in due {
            replay
                .arriving
                .push_back((token, Outcome::Storage(Vec::new())));
        }
    }
    let mut reading = replay.reading;
    if let Some(line) = replay.lines.front() {
        reading.differing.push(format!("unsent {line}"));
    }
    reading.compared += 1;
    if answered.as_deref() != Some(answer) {
        reading
            .differing
            .push(format!("answered {answered:?}, node {answer}"));
    }
    reading
}

fn cases() -> Vec<Case> {
    let cases: Cases =
        toml::from_str(include_str!("../../../js/conformance/platform.toml")).unwrap();
    cases.case
}

#[test]
fn the_recorded_platform_traces_replay_through_the_product_host() {
    let (mut compared, mut differing) = (0, Vec::new());
    for case in cases() {
        let reading = replay(&case.operation, &case.answer, Some(trace(&case.name)));
        compared += reading.compared;
        differing.extend(
            reading
                .differing
                .into_iter()
                .map(|d| format!("{}: {d}", case.name)),
        );
    }
    println!(
        "platform traces: {compared} compared, {} differing",
        differing.len()
    );
    assert!(differing.is_empty(), "{differing:#?}");
    assert_eq!(compared, 18);
}

#[test]
fn node_timer_programs_answer_as_node_on_the_runners_clock() {
    let reference: Reference = serde_json::from_str(include_str!(
        "../../../js/conformance/traces/reference-timers.json"
    ))
    .unwrap();
    let mut differing = Vec::new();
    for (case, answer) in reference.cases.iter().zip(&reference.answers) {
        differing.extend(replay(&format!("return {case};"), answer, None).differing);
    }
    println!(
        "node timer programs: {} compared, {} differing",
        reference.cases.len(),
        differing.len()
    );
    assert!(differing.is_empty(), "{differing:#?}");
}

/// The observations LLP 1189 §5.12 H1 decides by, each with node 24's
/// answer and, where the host differs, the host's: all agree but the last,
/// where node raises a delay under 1 ms to 1.
const OBSERVED: [(&str, &str, Option<&str>); 7] = [
    (
        r#"setTimeout(log, 0, "t"); Promise.resolve().then(() => log("p")); queueMicrotask(() => log("q"));"#,
        "p,q,t",
        None,
    ),
    (
        r#"setTimeout(() => { log("a"); Promise.resolve().then(() => log("a.p")); }, 10); setTimeout(log, 10, "b");"#,
        "a,a.p,b",
        None,
    ),
    (
        r#"let b; setTimeout(() => { log("a"); clearTimeout(b); }, 10); b = setTimeout(log, 10, "b"); setTimeout(log, 10, "c");"#,
        "a,c",
        None,
    ),
    (
        r#"setTimeout(log, 0, "a"); setTimeout(log, 0, "b"); setTimeout(log, 0, "c");"#,
        "a,b,c",
        None,
    ),
    (
        r#"setTimeout(() => { log("a"); setTimeout(log, 0, "c"); }, 10); setTimeout(log, 10, "b");"#,
        "a,b,c",
        None,
    ),
    (
        r#"setTimeout(async () => { log("a"); await null; log("a.await"); }, 5); setTimeout(log, 5, "b");"#,
        "a,a.await,b",
        None,
    ),
    (
        r#"setTimeout(log, 1, "one"); setTimeout(log, 0, "zero");"#,
        "one,zero",
        Some("zero,one"),
    ),
];

/// Whether `body` answers as node does, or, where `ours` names the host's
/// answer, differs from node's in exactly that answer and nothing else.
fn observed(body: &str, node: &str, ours: Option<&str>) -> Result<(), String> {
    let program = format!("return await new Promise(resolve => {{ const seen = []; const log = x => seen.push(String(x)); setTimeout(() => resolve(seen.join()), 400); {body} }});");
    let node = format!("{node:?}");
    let reading = replay(&program, &node, None);
    let expected: Vec<String> = (ours.into_iter())
        .map(|ours| format!("answered Some({:?}), node {node}", format!("{ours:?}")))
        .collect();
    (reading.differing == expected)
        .then_some(())
        .ok_or_else(|| format!("{body}: {:?}, expected {expected:?}", reading.differing))
}

#[test]
fn timer_observations_answer_as_node_but_for_the_sub_millisecond_raise() {
    for (body, node, ours) in OBSERVED {
        observed(body, node, ours).unwrap();
    }
}

#[test]
fn seeded_an_observation_that_loses_a_callback_is_refused() {
    let (body, node, ours) = OBSERVED[6];
    let lost = body.replace(r#" setTimeout(log, 0, "zero");"#, "");
    assert_ne!(lost, body);
    assert!(observed(&lost, node, ours).is_err());
}

#[test]
fn seeded_a_trace_changed_in_any_line_is_refused() {
    for (name, from, to) in [
        ("fetch", "\"method\":\"POST\"", "\"method\":\"PUT\""),
        (
            "fetch",
            "[\"x-check\",\"one, two\"]",
            "[\"x-check\",\"one\"]",
        ),
        ("fetch", "\"body\":\"é\"", "\"body\":\"e\""),
        ("console", "-0 null", "0 null"),
        ("timers", "\"delay\":8", "\"delay\":9"),
        ("timers", "{\"op\":\"timer.cancel\",\"id\":1}\n", ""),
        ("socket", "\"text\":\"one\"", "\"text\":\"uno\""),
        ("socket", "\"reason\":\"two\"", "\"reason\":\"\""),
        (
            "socket-idle",
            "wss://fixture.invalid/updates",
            "wss://fixture.invalid/other",
        ),
        (
            "timers-hostile",
            "\"op\":\"timer.schedule\",\"id\":1,",
            "\"op\":\"timer.schedule\",\"id\":99,",
        ),
        (
            "socket",
            "\"op\":\"socket.open\",\"socket\":1",
            "\"op\":\"socket.open\",\"socket\":7",
        ),
    ] {
        let case = cases().into_iter().find(|c| c.name == name).unwrap();
        let original = trace(name);
        assert_eq!(original.matches(from).count(), 1, "{name}: {from}");
        let seeded = original.replace(from, to);
        let reading = replay(&case.operation, &case.answer, Some(&seeded));
        assert!(
            !reading.differing.is_empty(),
            "{name}: the seed {to:?} passed"
        );
    }
}
