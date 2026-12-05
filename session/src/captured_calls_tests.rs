use crate::api::{Answer, Commit, Input, Op, Range, Recorded};
use crate::state::State;
use crate::{Carries, Provenance, Resolved};
use exact_core_engine::{CoreEngine, DEFAULT_VIEWPORT};
use exact_engine_api::{Deadlines, Metrics, Platform, Reply, Verdict};
use exact_engine_calls::{AppSources, CallTracker, Calling, CapturedAppSources};
use exact_plan::Value;

struct Measure;

impl Platform for Measure {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: size,
            height: size,
            baseline: size,
        }
    }
}

fn plan() -> Vec<u8> {
    let mut plan = contract::compile(
        r#"shape Answer
  value: number
source read(id: number) as shape Answer
  url "https://calls.example/{id}"
component App
  state count = 0
  resource answer = read(1) as shape Answer else empty()
  action tick
    count = count + 1
  task timer mount
    after(10, tick)
  view
    text `${count}|${answer.value}`
"#,
    )
    .unwrap();
    plan.fetches.clear();
    plan.encode()
}

fn session<S: Default + CallTracker>(plan: Vec<u8>) -> State<Calling<S>>
where
    Calling<S>: Carries + Resolved + Provenance,
{
    let make = move || {
        CoreEngine::from_plan_plain(&plan, 7, Box::new(Measure), DEFAULT_VIEWPORT)
            .map(Calling::from_engine)
    };
    State::new(make().unwrap(), Box::new(make), None, "calls".into())
}

#[test]
fn state_new_accepts_every_captured_call_selection() {
    let plan = plan();
    session::<CapturedAppSources<false, false>>(plan.clone());
    session::<CapturedAppSources<false, true>>(plan.clone());
    session::<CapturedAppSources<true, false>>(plan.clone());
    session::<CapturedAppSources<true, true>>(plan);
}

fn record<E: Carries + Resolved + Provenance>(state: &mut State<E>, range: Range) -> Recorded {
    let Ok(Answer::Record(records)) = state.handle(Op::Record(range)) else {
        panic!("the session returns its record");
    };
    let [record] = records.try_into().expect("one record");
    record
}

fn answer_call<E: Carries + Resolved + Provenance>(state: &mut State<E>) -> Recorded {
    assert!(matches!(
        state.handle(Op::Open("/".into())),
        Ok(Answer::Opened(Ok(_)))
    ));
    let mut calls = state.take_asked();
    assert_eq!(calls.len(), 1);
    let call = calls.pop().unwrap();
    assert_eq!(call.source, "read");
    let reply = Reply::Called(Ok(Value::record(vec![Value::Number(42.)]).to_bytes()));
    assert!(state.called(call.epoch, call.ticket, reply.clone()));
    let recorded = record(state, Range::Last);
    assert_eq!(
        recorded.input,
        Input::Deliver {
            ticket: call.ticket,
            reply: "called".into()
        }
    );
    assert_eq!(recorded.commit, Commit::Accepted);
    assert_eq!(recorded.completed, Some(call.ticket));
    assert_eq!(recorded.writes.len(), 1);
    assert_eq!(recorded.writes[0].path, "answer");
    assert_eq!(recorded.writes[0].new, "[42]");
    assert!(!state.called(call.epoch, call.ticket, reply));
    assert_eq!(record(state, Range::Last), recorded);
    recorded
}

#[test]
fn captured_clock_and_app_reply_share_the_session_journal() {
    let plan = plan();
    let legacy = answer_call(&mut session::<AppSources>(plan.clone()));
    let mut state = session::<CapturedAppSources<true, true>>(plan);
    assert_eq!(answer_call(&mut state), legacy);

    let arm = state.engine.armed_deadline().unwrap();
    assert_eq!(
        state.engine.post_deadline(arm, arm.time.at_ms - 1.),
        Verdict::AppRefused
    );
    assert_eq!(record(&mut state, Range::Last), legacy);
    for _ in 0..2 {
        assert_eq!(
            state.engine.post_deadline(arm, arm.time.at_ms),
            Verdict::Queued
        );
    }
    assert!(matches!(
        state.handle(Op::Run),
        Ok(Answer::Verdict(Verdict::Accepted))
    ));
    let clock = record(&mut state, Range::Last);
    assert_eq!(
        clock.input,
        Input::Clock {
            by_ms: Some("10".into())
        }
    );
    assert_eq!(clock.commit, Commit::Accepted);
    assert_eq!(clock.writes.len(), 1);
    assert_eq!(clock.writes[0].path, "count");
    assert_eq!(clock.writes[0].new, "1");
    assert!(matches!(
        state.handle(Op::Run),
        Ok(Answer::Verdict(Verdict::OwnerGone))
    ));
    assert_eq!(record(&mut state, Range::Last), clock);

    assert!(matches!(
        state.handle(Op::Reopen(clock.checkpoint.clone())),
        Ok(Answer::Url(_))
    ));
    assert_eq!(record(&mut state, Range::Last), clock);
    assert_eq!(
        record(&mut state, Range::At(legacy.checkpoint.clone())),
        legacy
    );
    assert!(state.take_asked().is_empty());
}
