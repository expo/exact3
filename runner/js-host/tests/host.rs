//! The product host's grants, bounds, retirement and table (LLP 1189 §5.12
//! H3 to H5).
mod support;
use exact_js_vm_api::{
    platform::Operation, CallOutcome, Completion, Failure, Host, HostArg, JsRealm, LimitKind,
    Limits, RequestId, Shape,
};
use exact_runner::{FailureKind, Outcome};
use exact_runner_js_host::{answers, Bounds, ModuleHost, ModuleTurns, Work};
use support::*;

/// The app's own lines; its declared source adds `net.fetch https://api.test`.
const MODULE_GRANTS: &str = "net.websocket wss://feed.test";

const DECLARED: &str = r#"shape Ack
  id: string

source save(title: string) as shape Ack
  url "https://api.test/items"
  method "POST"
  body json

component App
  mutation saved as shape Ack
  action add
    send saved = save("t")
  view
    text "x"
"#;

/// What the executor answers a request its scope does not admit, on every
/// host (`host/web/http-body.js`): the runner reads it as any failure.
const OUTSIDE_FETCH: &str = "outside the app's grants (net.fetch)";

fn app_grants() -> String {
    let plan = contract::compile(DECLARED).unwrap();
    exact_runner::grants::with_declared(MODULE_GRANTS, &plan)
}

/// `body` run as a data module's export `run`, with every completion the
/// host makes ready delivered, and the work it handed out.
fn drive(turns: &mut ModuleTurns<Engine>) -> (String, Vec<Work>) {
    let mut answer = match turns.start_call(0, "run", &[], &[], &Shape::String) {
        CallOutcome::Settled(answer) => Some(text(&answer)),
        CallOutcome::Pending(_) => None,
    };
    let mut work = turns.host.take_work();
    while let Some(turn) = turns.step() {
        if let Some((_, settled)) = turn.settled.first() {
            answer = Some(text(settled));
        }
        work.extend(turns.host.take_work());
    }
    (answer.unwrap_or_else(|| "pending".into()), work)
}

fn module(body: &str) -> String {
    format!("export async function run() {{ try {{ {body} }} catch (e) {{ return \"threw \" + String(e); }} }}")
}

/// Whether a module asking for `url` is refused with the executor's
/// diagnostic and hands the runner nothing, and the declared source's
/// request, read by the runner, fails with the same words.
fn refused_as_declared(grants: &str, url: &str) -> Result<(), String> {
    let program = module(&format!("await fetch({url:?}); return \"sent\";"));
    let mut turns = start(
        &compile(&program),
        grants,
        Bounds::default(),
        Limits::default(),
    );
    let (answer, work) = drive(&mut turns);
    if !work.is_empty() {
        return Err(format!("{url}: handed the runner {work:?}"));
    }
    let plan = contract::compile(DECLARED).unwrap();
    let declared = exact_runner::runner::declared_request(
        &plan,
        "save",
        &[exact_js_vm_api::Value::str("t")],
        |_| None,
    )
    .map_err(|e| format!("{e:?}"))?;
    let scope = declared.grants.as_deref();
    if exact_runner::grants::admitting(grants, scope, url).is_some() {
        return Err(format!("the declared source's scope admits {url}"));
    }
    let executor = Outcome::Failed {
        kind: FailureKind::Refused,
        message: OUTSIDE_FETCH.into(),
    };
    let ty = plan.sources[0].ty;
    let read = exact_runner::runner::decode_source_reply(&plan, ty, "save", executor);
    let Err(exact_runner::DataError::Failed(_, declared_message, _)) = read else {
        return Err(format!("the declared source read {read:?}"));
    };
    let module_message = format!("threw FetchError: {declared_message}");
    (answer == module_message).then_some(()).ok_or_else(|| {
        format!("{url}: the module answered {answer:?}, a declared source {declared_message:?}")
    })
}

#[test]
fn an_origin_outside_the_apps_grants_is_refused_as_a_declared_sources_is() {
    let grants = app_grants();
    for url in [
        "https://other.test/x",
        "https://api.test.evil.test/x",
        "http://api.test/items",
        "https://api.test:8443/items",
        "https://evil.test/?https://api.test",
    ] {
        refused_as_declared(&grants, url).unwrap();
    }
    // A granted origin goes out under the line that admits it, so the
    // executor checks every hop as it checks a declared source's.
    let program = module(
        r#"const r = await fetch("https://api.test/items", {method: "POST", body: "x"}); return "status " + r.status;"#,
    );
    let mut turns = start(
        &compile(&program),
        &grants,
        Bounds::default(),
        Limits::default(),
    );
    let (_, work) = drive(&mut turns);
    let [Work::Run { request, .. }] = &work[..] else {
        panic!("{work:?}")
    };
    assert_eq!(
        request.grants.as_deref(),
        Some("net.fetch https://api.test")
    );
    assert_eq!(request.url, "https://api.test/items");
    assert_eq!(request.method, "POST");
    assert_eq!(request.body, b"x");
    assert!(
        request.is_ordered(),
        "the lane a declared source's request takes"
    );
}

#[test]
fn seeded_a_host_granted_the_other_origin_sends_it_and_is_refused() {
    let wider = format!("{}\nnet.fetch https://other.test", app_grants());
    let error = refused_as_declared(&wider, "https://other.test/x").unwrap_err();
    assert!(error.contains("handed the runner"), "{error}");
}

#[test]
fn a_socket_outside_the_apps_grants_is_refused_and_one_inside_carries_its_line() {
    let program = module(
        r#"return await new Promise(resolve => {
            const socket = new WebSocket("wss://other.test/x");
            socket.onerror = event => resolve(event.message);
        });"#,
    );
    let mut turns = start(
        &compile(&program),
        &app_grants(),
        Bounds::default(),
        Limits::default(),
    );
    let (answer, work) = drive(&mut turns);
    assert_eq!(answer, "Refused: outside the app's grants (net.websocket)");
    assert!(work.is_empty(), "{work:?}");
    let program = module(r#"new WebSocket("wss://feed.test/live"); return "asked";"#);
    let mut turns = start(
        &compile(&program),
        &app_grants(),
        Bounds::default(),
        Limits::default(),
    );
    let (_, work) = drive(&mut turns);
    let [Work::Run { request, .. }] = &work[..] else {
        panic!("{work:?}")
    };
    assert!(request.socket && request.stream);
    assert_eq!(
        request.grants.as_deref(),
        Some("net.websocket wss://feed.test")
    );
}

/// A body or frame over its bound is refused by name; one at its bound is
/// copied whole.
#[test]
fn every_reply_is_bounded_before_it_enters_the_heap() {
    let bounds = Bounds {
        body: 8,
        frame: 4,
        line: 20,
        lines: 2,
        ..Bounds::default()
    };
    let fetching =
        module(r#"const r = await fetch("https://api.test/items"); return await r.text();"#);
    for (body, answer) in [
        ("12345678", "12345678"),
        (
            "123456789",
            "threw FetchError: a response body of 9 bytes is over 8 bytes",
        ),
    ] {
        let mut turns = start(
            &compile(&fetching),
            &app_grants(),
            bounds,
            Limits::default(),
        );
        let (_, work) = drive(&mut turns);
        let [Work::Run { token, .. }] = work[..] else {
            panic!("{work:?}")
        };
        turns
            .host
            .arrived(0, token, response(200, &[], body))
            .unwrap();
        assert_eq!(drive_on(&mut turns), answer);
    }
    let socket = module(
        r#"return await new Promise(resolve => {
            const socket = new WebSocket("wss://feed.test/live");
            socket.onmessage = event => resolve("frame " + event.data);
            socket.onerror = event => resolve(event.message);
        });"#,
    );
    for (frame, answer, stopped) in [
        ("1234", "frame 1234", false),
        ("12345", "Refused: a frame of 5 bytes is over 4 bytes", true),
    ] {
        let mut turns = start(&compile(&socket), &app_grants(), bounds, Limits::default());
        let (_, work) = drive(&mut turns);
        let [Work::Run { token, .. }] = work[..] else {
            panic!("{work:?}")
        };
        turns.host.arrived(0, token, message("open", "")).unwrap();
        turns.host.arrived(0, token, message("", frame)).unwrap();
        assert_eq!(drive_on(&mut turns), answer);
        let cancelled = turns.host.take_work().contains(&Work::Cancel { token });
        assert_eq!(cancelled, stopped, "{frame}");
    }
    let logging = module(
        r#"console.log("é".repeat(4)); console.warn("b"); console.error("c"); return "logged";"#,
    );
    let mut turns = start(&compile(&logging), &app_grants(), bounds, Limits::default());
    drive(&mut turns);
    assert_eq!(
        turns.host.take_logs(),
        ["console.warn: b", "console.error: c"]
    );
    let logging = module(r#"console.log("é".repeat(4)); return "logged";"#);
    let mut turns = start(&compile(&logging), &app_grants(), bounds, Limits::default());
    drive(&mut turns);
    assert_eq!(turns.host.take_logs(), ["console.log: ééé"]);
    // The stated bounds are the runner's.
    let stated = Bounds::default();
    assert_eq!(stated.body, exact_runner::request::MODULE_BODY_BYTES);
    assert_eq!(stated.body, exact_runner::MAX_HOST_WORK_BYTES);
    assert_eq!(stated.frame, exact_runner::request::MODULE_FRAME_BYTES);
    assert_eq!(stated.line, exact_runner::request::MODULE_LINE_BYTES);
    assert_eq!(stated.lines, exact_runner::JOURNAL_RING);
}

fn drive_on(turns: &mut ModuleTurns<Engine>) -> String {
    let mut answer = "pending".to_string();
    while let Some(turn) = turns.step() {
        if let Some((_, settled)) = turn.settled.first() {
            answer = text(settled);
        }
    }
    answer
}

/// A module that asks for a fetch, a socket and two timers, then exhausts
/// its fuel or its heap in a later turn.
const ASKS: &str = r#"
    fetch("https://api.test/items").then(() => {}, () => {});
    new WebSocket("wss://feed.test/live");
    setTimeout(() => {}, 50);
    setTimeout(() => { BURN }, 1);
    return "asked";
"#;

/// After a turn retires the realm, nothing of its own is with the runner:
/// every token it held is cancelled, nothing is handed out, and an outcome
/// for any of them is refused. With `driven` false the realm is stepped
/// without the driver's retirement, the seed this check must refuse.
fn retired_leaves_nothing(
    burn: &str,
    limits: Limits,
    kind: LimitKind,
    driven: bool,
) -> Result<(), String> {
    let program = module(&ASKS.replace("BURN", burn));
    let mut turns = start(&compile(&program), &app_grants(), Bounds::default(), limits);
    let (answer, handed) = drive(&mut turns);
    assert_eq!(answer, "asked");
    let tokens: Vec<u64> = (handed.iter())
        .map(|w| match w {
            Work::Run { token, .. } | Work::Send { token, .. } | Work::Cancel { token } => *token,
        })
        .collect();
    assert_eq!(tokens.len(), 4, "{handed:?}");
    let timer = tokens[3];
    turns
        .host
        .arrived(1, timer, Outcome::Storage(Vec::new()))
        .unwrap();
    let turn = if driven {
        turns.step().unwrap()
    } else {
        let (time, request, completion) = turns.host.next().unwrap();
        turns.realm.set_clock_ms(turns.host.clock(time)).unwrap();
        let generation = turns.realm.generation();
        turns
            .realm
            .deliver(generation, request, completion, &mut turns.host)
    };
    if !turns.realm.is_retired() {
        return Err(format!("the realm survived: {turn:?}"));
    }
    if turn.failed != Some(Failure::Limit(kind)) {
        return Err(format!("retired by {:?}, not {kind:?}", turn.failed));
    }
    let left = turns.host.outstanding();
    if !left.is_empty() {
        return Err(format!("still held: {left:?}"));
    }
    let work = turns.host.take_work();
    let cancelled: Vec<u64> = (work.iter())
        .filter_map(|w| match w {
            Work::Cancel { token } => Some(*token),
            _ => None,
        })
        .collect();
    if cancelled != tokens[..3] || work.len() != 3 {
        return Err(format!("cancelled {work:?}, held {tokens:?}"));
    }
    for token in &tokens {
        if turns
            .host
            .arrived(2, *token, response(200, &[], "late"))
            .is_ok()
        {
            return Err(format!("an outcome for {token} was taken after retirement"));
        }
    }
    Ok(())
}

#[test]
fn a_retired_realm_leaves_no_request_socket_or_timer_with_the_runner() {
    let fuel = Limits {
        call_fuel: 2_000_000,
        ..Limits::default()
    };
    retired_leaves_nothing("for (;;) {}", fuel, LimitKind::Fuel, true).unwrap();
    let heap = Limits {
        heap_bytes: 8 << 20,
        ..Limits::default()
    };
    retired_leaves_nothing(
        "const all = []; for (;;) all.push(new Uint8Array(1 << 20));",
        heap,
        LimitKind::Heap,
        true,
    )
    .unwrap();
}

#[test]
fn seeded_a_realm_retired_behind_the_drivers_back_is_refused() {
    let fuel = Limits {
        call_fuel: 2_000_000,
        ..Limits::default()
    };
    let error = retired_leaves_nothing("for (;;) {}", fuel, LimitKind::Fuel, false).unwrap_err();
    assert!(error.starts_with("still held"), "{error}");
}

/// Every operation a platform unit declares is a row of the host's table,
/// posted as declared; and one the host does not know is refused by its
/// number, whichever way it is called.
#[test]
fn each_declared_operation_is_one_row_and_an_unknown_one_is_refused_by_number() {
    let mut rows = 0;
    for unit in exact_js_platform::UNITS {
        for entry in unit.entries {
            assert_eq!(
                answers(entry.operation),
                Some(entry.asynchronous),
                "{}",
                entry.name
            );
            rows += 1;
        }
    }
    assert_eq!(rows, 8);
    assert_eq!(answers(Operation::SocketReceive as u32 + 1), None);
    let mut host = ModuleHost::new("", Bounds::default(), 1).unwrap();
    host.post(RequestId(7), 264, vec![HostArg::Number(1.)]);
    let (_, request, completion) = host.next().unwrap();
    assert_eq!(request, RequestId(7));
    assert_eq!(
        completion,
        Completion::Err {
            code: "Refused".into(),
            message: "unknown host operation 264".into()
        }
    );
    assert_eq!(
        host.call_sync(999, vec![]),
        Err("unknown host operation 999".into())
    );
    assert_eq!(
        host.call_sync(Operation::Fetch as u32, vec![]),
        Err("host operation 257 is posted".into())
    );
}

#[test]
fn seeded_a_wider_bound_copies_what_the_stated_one_refuses() {
    let fetching =
        module(r#"const r = await fetch("https://api.test/items"); return await r.text();"#);
    let answer = |body: usize| {
        let bounds = Bounds {
            body,
            ..Bounds::default()
        };
        let mut turns = start(
            &compile(&fetching),
            &app_grants(),
            bounds,
            Limits::default(),
        );
        let (_, work) = drive(&mut turns);
        let [Work::Run { token, .. }] = work[..] else {
            panic!("{work:?}")
        };
        turns
            .host
            .arrived(0, token, response(200, &[], "123456789"))
            .unwrap();
        drive_on(&mut turns)
    };
    assert!(answer(8).starts_with("threw FetchError"));
    assert_eq!(answer(9), "123456789");
}

fn token_of(work: &[Work]) -> u64 {
    match work {
        [Work::Run { token, .. }] => *token,
        _ => panic!("{work:?}"),
    }
}

#[test]
fn retirement_keeps_a_cancel_queued_in_its_own_turn() {
    let program = module(
        r#"const t1 = setTimeout(() => {}, 50);
        setTimeout(() => { clearTimeout(t1); for (;;) {} }, 1);
        return "asked";"#,
    );
    let fuel = Limits {
        call_fuel: 2_000_000,
        ..Limits::default()
    };
    let mut turns = start(&compile(&program), &app_grants(), Bounds::default(), fuel);
    let (_, handed) = drive(&mut turns);
    let tokens: Vec<u64> = (handed.iter())
        .map(|w| match w {
            Work::Run { token, .. } => *token,
            other => panic!("{other:?}"),
        })
        .collect();
    let [t1, t2] = tokens[..] else {
        panic!("{handed:?}")
    };
    turns
        .host
        .arrived(1, t2, Outcome::Storage(Vec::new()))
        .unwrap();
    let turn = turns.step().unwrap();
    assert_eq!(turn.failed, Some(Failure::Limit(LimitKind::Fuel)));
    let work = turns.host.take_work();
    assert_eq!(
        work,
        [Work::Cancel { token: t1 }],
        "the cleared timer's cancel"
    );
}

#[test]
fn a_second_retirement_changes_nothing() {
    let fetching = module(r#"await fetch("https://api.test/items"); return "sent";"#);
    let mut turns = start(
        &compile(&fetching),
        &app_grants(),
        Bounds::default(),
        Limits::default(),
    );
    let (_, work) = drive(&mut turns);
    let token = token_of(&work);
    turns.host.retire();
    turns.host.retire();
    assert_eq!(turns.host.take_work(), [Work::Cancel { token }]);
}

/// A host for `app_grants()` in generation `generation`.
fn host_in(generation: u32) -> ModuleHost {
    ModuleHost::new(&app_grants(), Bounds::default(), generation).unwrap()
}

#[test]
fn a_retired_realms_late_reply_settles_nothing_in_the_next_realm() {
    let fetching =
        module(r#"const r = await fetch("https://api.test/items"); return await r.text();"#);
    let bytes = compile(&fetching);
    let mut first = start(&bytes, &app_grants(), Bounds::default(), Limits::default());
    first.host = host_in(1);
    let (_, work) = drive(&mut first);
    let late = token_of(&work);
    first.host.retire();
    let mut next = start(&bytes, &app_grants(), Bounds::default(), Limits::default());
    next.host = host_in(2);
    let (_, work) = drive(&mut next);
    let own = token_of(&work);
    let taken = next.host.arrived(0, late, response(200, &[], "first"));
    assert!(
        taken.is_err(),
        "the next realm took the retired one's reply"
    );
    next.host
        .arrived(0, own, response(200, &[], "next"))
        .unwrap();
    assert_eq!(drive_on(&mut next), "next");
}

/// `module(body)` with one fetch answered by `reply`: its answer.
fn fetched(body: &str, bounds: Bounds, reply: Outcome) -> String {
    let mut turns = start(
        &compile(&module(body)),
        &app_grants(),
        bounds,
        Limits::default(),
    );
    let (_, work) = drive(&mut turns);
    turns.host.arrived(0, token_of(&work), reply).unwrap();
    drive_on(&mut turns)
}

const TEXT: &str = r#"const r = await fetch("https://api.test/items"); return await r.text();"#;

#[test]
fn a_body_that_is_not_utf8_is_refused_whole() {
    let bounds = Bounds {
        body: 8,
        ..Bounds::default()
    };
    let reply = Outcome::Response(exact_runner::Response {
        status: 200,
        headers: vec![],
        body: vec![0xff; 8],
    });
    let answer = fetched(TEXT, bounds, reply);
    assert_eq!(answer, "threw FetchError: a response body is not UTF-8");
}

#[test]
fn response_headers_are_bounded_by_count_and_by_bytes() {
    let many: Vec<(String, String)> = (0..300).map(|i| (format!("x-{i}"), "v".into())).collect();
    let long = vec![("x-long".to_owned(), "v".repeat(70 << 10))];
    for headers in [many, long] {
        let reply = Outcome::Response(exact_runner::Response {
            status: 200,
            headers,
            body: Vec::new(),
        });
        let answer = fetched(TEXT, Bounds::default(), reply);
        assert!(
            answer.starts_with("threw FetchError: a response's headers"),
            "{answer}"
        );
    }
}

#[test]
fn frames_waiting_between_turns_are_bounded_and_the_socket_fails_by_name() {
    let program = module(
        r#"return await new Promise(resolve => {
            let n = 0;
            const socket = new WebSocket("wss://feed.test/live");
            socket.onmessage = () => { if (++n === 5) resolve("5 frames"); };
            socket.onerror = event => resolve(n + " frames, " + event.message);
        });"#,
    );
    let mut turns = start(
        &compile(&program),
        &app_grants(),
        Bounds::default(),
        Limits::default(),
    );
    let (_, work) = drive(&mut turns);
    let token = token_of(&work);
    turns.host.arrived(0, token, message("open", "")).unwrap();
    let frame = "x".repeat(exact_runner::request::MODULE_FRAME_BYTES);
    for _ in 0..5 {
        turns.host.arrived(0, token, message("", &frame)).unwrap();
    }
    assert_eq!(
        drive_on(&mut turns),
        "4 frames, Refused: QuotaExceededError: frames waiting on socket 1 exceed 4194304 bytes"
    );
    assert_eq!(turns.host.take_work(), [Work::Cancel { token }]);
}

#[test]
fn a_console_line_is_held_to_its_bound_with_its_mark() {
    let bounds = Bounds {
        line: 16,
        ..Bounds::default()
    };
    let logging = module(r#"console.log("x".repeat(16), "y"); return "logged";"#);
    let mut turns = start(&compile(&logging), &app_grants(), bounds, Limits::default());
    drive(&mut turns);
    assert_eq!(turns.host.take_logs(), ["console.log: xxx"]);
}

/// A host for `app_grants()` with socket 1 open.
fn open_socket() -> (ModuleHost, u64) {
    let mut host = host_in(1);
    let args = vec![
        HostArg::Number(1.),
        HostArg::String("wss://feed.test/live".into()),
    ];
    host.post(RequestId(1), Operation::SocketOpen as u32, args);
    let token = token_of(&host.take_work());
    host.arrived(0, token, message("open", "")).unwrap();
    assert!(host.next().is_some());
    (host, token)
}

fn close_args(code: f64, reason: &str) -> Vec<HostArg> {
    vec![
        HostArg::Number(1.),
        HostArg::Number(code),
        HostArg::String(reason.into()),
    ]
}

#[test]
fn an_outgoing_frame_and_close_are_held_to_the_runners_limits_before_work_is_made() {
    let (mut host, _) = open_socket();
    let frame = |n: usize| vec![HostArg::Number(1.), HostArg::String("x".repeat(n))];
    let max = exact_runner::request::MODULE_FRAME_BYTES;
    let send = host.call_sync(Operation::SocketSend as u32, frame(max + 1));
    assert_eq!(
        send,
        Err(format!("a frame of {} bytes is over {max} bytes", max + 1))
    );
    let half = host.call_sync(Operation::SocketSend as u32, frame(max / 2 + 1));
    assert!(half.is_ok());
    let over = host.call_sync(Operation::SocketSend as u32, frame(max / 2 + 1));
    assert_eq!(
        over,
        Err("QuotaExceededError: socket buffer exceeds 1 MiB".into())
    );
    assert_eq!(
        host.take_work().len(),
        1,
        "only the frame within the bounds"
    );
    for (code, reason, why) in [
        (
            1000.,
            "x".repeat(124),
            "SyntaxError: socket close reason exceeds 123 UTF-8 bytes",
        ),
        (
            1001.,
            String::new(),
            "InvalidAccessError: invalid socket close code",
        ),
    ] {
        host.post(
            RequestId(2),
            Operation::SocketClose as u32,
            close_args(code, &reason),
        );
        assert!(host.take_work().is_empty(), "{why}");
        let Some((_, _, Completion::Err { message, .. })) = host.next() else {
            panic!("{why}: not refused")
        };
        assert_eq!(message, why);
    }
}

#[test]
fn a_realms_outstanding_requests_timers_and_sockets_are_bounded() {
    let mut host = host_in(1);
    for id in 1..=1025 {
        let args = vec![HostArg::Number(id as f64), HostArg::Number(1e6)];
        host.post(RequestId(id), Operation::TimerSchedule as u32, args);
    }
    assert_eq!(host.take_work().len(), 1024);
    let Some((_, request, Completion::Err { message, .. })) = host.next() else {
        panic!("the 1025th timer was not refused")
    };
    assert_eq!(request, RequestId(1025));
    assert_eq!(
        message,
        "a realm holds at most 1024 requests, timers and sockets with the runner"
    );
}

#[test]
fn a_bound_may_narrow_the_stated_one_never_widen_it() {
    let stated = Bounds::default();
    for wider in [
        Bounds {
            body: stated.body + 1,
            ..stated
        },
        Bounds {
            lines: stated.lines + 1,
            ..stated
        },
        Bounds {
            held: stated.held + 1,
            ..stated
        },
    ] {
        assert!(ModuleHost::new("", wider, 1).is_err(), "{wider:?}");
    }
}

/// `body` run with socket 1 opened at 0, then each of `outcomes` arriving
/// after the turns it opened ran.
fn socket_answer(body: &str, outcomes: Vec<Outcome>) -> String {
    let mut turns = start(
        &compile(&module(body)),
        &app_grants(),
        Bounds::default(),
        Limits::default(),
    );
    let (_, work) = drive(&mut turns);
    let token = token_of(&work);
    turns.host.arrived(0, token, message("open", "")).unwrap();
    let mut answer = drive_on(&mut turns);
    for outcome in outcomes {
        turns.host.take_work();
        turns.host.arrived(1, token, outcome).unwrap();
        let next = drive_on(&mut turns);
        if next != "pending" {
            answer = next;
        }
    }
    answer
}

#[test]
fn a_remote_close_reports_closed_and_runs_onclose() {
    let answer = socket_answer(
        r#"return await new Promise(resolve => {
            const socket = new WebSocket("wss://feed.test/live");
            socket.onclose = e => resolve(`closed ${e.code} ${e.reason} ${e.wasClean} ${socket.readyState}`);
        });"#,
        vec![Outcome::Closed {
            code: 1001,
            reason: "restart".into(),
            was_clean: true,
        }],
    );
    assert_eq!(answer, "closed 1001 restart true 3");
}

#[test]
fn a_failed_local_close_reports_the_failure() {
    let answer = socket_answer(
        r#"return await new Promise(resolve => {
            const socket = new WebSocket("wss://feed.test/live");
            socket.onopen = () => socket.close(1000, "bye");
            socket.onclose = e => resolve("closed clean " + e.wasClean);
            socket.onerror = e => resolve("error " + e.message);
        });"#,
        vec![Outcome::Failed {
            kind: FailureKind::Network,
            message: "down".into(),
        }],
    );
    assert_eq!(answer, "error Network: down");
}

#[test]
fn a_second_close_does_not_overwrite_a_pending_one() {
    let (mut host, token) = open_socket();
    host.post(
        RequestId(2),
        Operation::SocketClose as u32,
        close_args(1000., "a"),
    );
    host.post(
        RequestId(3),
        Operation::SocketClose as u32,
        close_args(1000., "b"),
    );
    let refused = host.next();
    assert!(
        matches!(refused, Some((_, RequestId(3), Completion::Err { .. }))),
        "{refused:?}"
    );
    let closed = Outcome::Closed {
        code: 1000,
        reason: "a".into(),
        was_clean: true,
    };
    host.arrived(1, token, closed).unwrap();
    let done = host.next();
    assert!(
        matches!(done, Some((_, RequestId(2), Completion::Ok(_)))),
        "{done:?}"
    );
}

#[test]
fn a_closed_socket_is_forgotten() {
    let (mut host, token) = open_socket();
    host.post(
        RequestId(2),
        Operation::SocketClose as u32,
        close_args(1000., ""),
    );
    let closed = Outcome::Closed {
        code: 1000,
        reason: String::new(),
        was_clean: true,
    };
    host.arrived(1, token, closed).unwrap();
    let receive = vec![HostArg::Number(1.)];
    host.post(
        RequestId(3),
        Operation::SocketReceive as u32,
        receive.clone(),
    );
    host.post(RequestId(4), Operation::SocketReceive as u32, receive);
    let mut answers = Vec::new();
    while let Some((_, request, completion)) = host.next() {
        answers.push((request.0, format!("{request:?} {completion:?}")));
    }
    answers.sort();
    let answers: Vec<String> = answers.into_iter().map(|(_, a)| a).collect();
    assert_eq!(
        answers[1..],
        [
            "RequestId(3) Ok(Null)",
            "RequestId(4) Err { code: \"Refused\", message: \"no socket 1\" }"
        ],
        "{answers:?}"
    );
}

#[test]
fn a_network_failure_keeps_the_class_a_declared_sources_road_exposes() {
    let body = r#"try { await fetch("https://api.test/items"); return "sent"; }
        catch (e) { return `${e.name} ${e.kind} ${e.message} ${e instanceof Error}`; }"#;
    let failure = Outcome::Failed {
        kind: FailureKind::Network,
        message: "down".into(),
    };
    let answer = fetched(body, Bounds::default(), failure);
    assert_eq!(answer, "FetchError Network down true");
}
