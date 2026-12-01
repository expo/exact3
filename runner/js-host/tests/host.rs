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
    let module_message = format!("threw Refused: {declared_message}");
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
        line: 6,
        lines: 2,
    };
    let fetching =
        module(r#"const r = await fetch("https://api.test/items"); return await r.text();"#);
    for (body, answer) in [
        ("12345678", "12345678"),
        (
            "123456789",
            "threw Refused: a response body of 9 bytes is over 8 bytes",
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
    assert!(answer(8).starts_with("threw Refused"));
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
