//! The clock a module's turns read and the order its completions are
//! delivered in (LLP 1189 §5.12 H1, H2), whatever the order of arrivals
//! and steps.
mod support;
use exact_js_vm_api::{CallOutcome, Failure, JsRealm, Limits, Shape};
use exact_runner_js_host::{Bounds, ModuleTurns, Work};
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
