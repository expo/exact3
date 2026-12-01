//! The clock a module's turns read and the order its completions are
//! delivered in (LLP 1189 §5.12 H1, H2), whatever the order of arrivals
//! and steps.
mod support;
use exact_js_vm_api::{CallOutcome, Failure, JsRealm, Limits, SessionInput, Shape};
use exact_runner::Outcome;
use exact_runner_js_host::{Bounds, Clocked, ModuleTurns, Work};
use support::*;

const GRANTS: &str = "net.fetch https://api.test\nnet.websocket wss://feed.test";

fn started(body: &str) -> (ModuleTurns<Engine>, Vec<u64>) {
    let program = format!("export async function run() {{ {body} }}");
    let mut turns = start(
        &compile(&program),
        GRANTS,
        Bounds::default(),
        Limits::default(),
    );
    let call = turns.start_call(0, "run", &[], &[], &Shape::String);
    assert!(matches!(call, CallOutcome::Pending(_)), "{call:?}");
    let tokens = (turns.host.take_work().iter())
        .map(|w| match w {
            Work::Run { token, .. } => *token,
            other => panic!("{other:?}"),
        })
        .collect();
    (turns, tokens)
}

/// Every turn ready, run; the answer the call settled with.
fn settle(turns: &mut ModuleTurns<Engine>) -> String {
    let mut answer = "pending".to_owned();
    while let Some(turn) = turns.step() {
        if let Some((_, settled)) = turn.settled.first() {
            answer = text(settled);
        }
    }
    answer
}

#[test]
fn a_refused_time_loses_no_reply() {
    let (mut turns, tokens) =
        started(r#"const r = await fetch("https://api.test/a"); return await r.text();"#);
    turns
        .host
        .arrived(10, tokens[0], response(200, &[], "A"))
        .unwrap();
    turns.realm.set_clock_ms(20).unwrap();
    let refused = turns.step().unwrap();
    assert!(
        matches!(refused.failed, Some(Failure::Refused(_))),
        "{refused:?}"
    );
    assert!(
        turns.host.peek().is_some(),
        "the refused time took the reply"
    );
    turns.host.clock(20);
    assert_eq!(settle(&mut turns), "A");
}

/// The record of a call whose two fetches' replies arrive at `times`.
fn record(times: [i64; 2]) -> Vec<String> {
    let (mut turns, tokens) = started(
        r#"await fetch("https://api.test/a");
        await fetch("https://api.test/b");
        return String(Date.now());"#,
    );
    let mut tokens = tokens.into_iter().collect::<Vec<_>>();
    for time in times {
        let token = tokens.pop().unwrap();
        turns
            .host
            .arrived(time, token, response(200, &[], ""))
            .unwrap();
        settle(&mut turns);
        tokens.extend(turns.host.take_work().iter().map(|w| match w {
            Work::Run { token, .. } => *token,
            other => panic!("{other:?}"),
        }));
    }
    (turns.record().iter()).map(|r| format!("{r:?}")).collect()
}

#[test]
fn the_clock_record_carries_the_turn_each_time_belongs_to() {
    let (early, late) = (record([0, 10]), record([10, 10]));
    assert_ne!(early, late, "[0,0,10] and [0,10,10] record alike");
    let clocked = |turn, ms| {
        format!(
            "{:?}",
            Clocked {
                turn,
                input: SessionInput::ClockMs(ms)
            }
        )
    };
    // Turn 0 evaluates the module, turn 1 starts the call.
    assert_eq!(early, [clocked(0, 0), clocked(3, 10)]);
    assert_eq!(late, [clocked(0, 0), clocked(2, 10)]);
}

#[test]
fn timers_due_together_fire_in_the_order_set_whatever_arrives_first() {
    let (mut turns, tokens) = started(
        r#"return await new Promise(resolve => {
            const seen = [];
            const log = x => { seen.push(x); if (seen.length === 2) resolve(seen.join()); };
            setTimeout(log, 10, "a");
            setTimeout(log, 10, "b");
        });"#,
    );
    let [a, b] = tokens[..] else {
        panic!("{tokens:?}")
    };
    let fired = Outcome::Storage(Vec::new());
    turns.host.arrived(10, b, fired.clone()).unwrap();
    let early = turns.step();
    turns.host.arrived(10, a, fired).unwrap();
    let mut answer = settle(&mut turns);
    if let Some(turn) = early {
        if let Some((_, settled)) = turn.settled.first() {
            answer = text(settled);
        }
    }
    assert_eq!(answer, "a,b");
}

#[test]
fn a_buffered_frame_is_delivered_at_its_own_arrival_time() {
    let (mut turns, tokens) = started(
        r#"return await new Promise(resolve => {
            const socket = new WebSocket("wss://feed.test/live");
            socket.onmessage = e => resolve(`${e.data} at ${Date.now()}`);
        });"#,
    );
    turns
        .host
        .arrived(1, tokens[0], message("open", ""))
        .unwrap();
    turns.host.arrived(10, tokens[0], message("", "x")).unwrap();
    assert_eq!(settle(&mut turns), "x at 10");
}
