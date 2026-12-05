use super::harness::*;
use exact_engine_api::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seed {
    None,
    Session,
    Retired,
    Duplicate,
    State,
    Scene,
    Inline,
}

#[derive(Clone, Copy, Debug)]
enum Case {
    Session,
    Superseded,
    Retired,
    Duplicate,
}

fn check<E: Inspect>(
    make: impl Fn(u64) -> E,
    calls: impl Fn(&mut E) -> Vec<E::Capability>,
    reply: impl Fn(u8) -> Reply,
    case: Case,
    seed: Seed,
) -> Result<(), String> {
    let mut a = Drive::new(make(7));
    let first = calls(&mut a.e).remove(0);
    let mut other = Drive::new(make(8));
    let foreign = calls(&mut other.e).remove(0);
    // A colliding ticket must not provide authority across sessions.
    assert_eq!(E::info(&first).ticket, E::info(&foreign).ticket);
    assert_ne!(E::info(&first).session, E::info(&foreign).session);
    let mut replacement = None;
    let capability = match case {
        Case::Session => {
            if seed == Seed::Session {
                first.clone()
            } else {
                foreign
            }
        }
        Case::Superseded => {
            assert_eq!(press(&mut a.e, "change"), Verdict::Accepted);
            replacement = Some(calls(&mut a.e).remove(0));
            first.clone()
        }
        Case::Retired => {
            assert_eq!(press(&mut a.e, "hide"), Verdict::Accepted);
            first.clone()
        }
        Case::Duplicate => {
            assert_eq!(a.e.deliver(&first, reply(2)), Verdict::Accepted);
            a.capture();
            first.clone()
        }
    };
    let before = a.capture();
    let verdict = if seed == Seed::Retired {
        a.e.deliver(replacement.as_ref().unwrap(), reply(9))
    } else {
        a.e.deliver(&capability, reply(9))
    };
    if seed == Seed::State {
        assert_eq!(press(&mut a.e, "add"), Verdict::Accepted);
    }
    if seed == Seed::Scene {
        assert_eq!(
            a.e.resize(Viewport {
                width: 700.,
                height: 900.,
                font: 20.
            }),
            Verdict::Accepted
        );
    }
    let verdict = if seed == Seed::Duplicate {
        Verdict::Accepted
    } else {
        verdict
    };
    let after = a.capture();
    unchanged(&before, &after, verdict)?;
    assert_eq!(
        verdict,
        match case {
            Case::Session => Verdict::WrongSession,
            Case::Superseded | Case::Retired => Verdict::Cancelled,
            Case::Duplicate => Verdict::Consumed,
        }
    );
    // A door refusal does not spend a valid capability belonging to this session.
    if matches!(case, Case::Session) {
        assert_eq!(a.e.deliver(&first, reply(3)), Verdict::Accepted);
        assert!(a.capture().scene.header.revision > after.scene.header.revision);
    }
    a.usable();
    Ok(())
}

fn http<E: Engine>(e: &mut E) -> Vec<E::Capability> {
    e.take_work().into_iter().map(|w| w.capability).collect()
}

fn app_calls<E: Calls>(e: &mut E) -> Vec<E::Capability> {
    e.take_calls().into_iter().map(|w| w.capability).collect()
}

fn called(value: u8) -> Reply {
    Reply::Called(Ok(exact_plan::Value::record(vec![
        exact_plan::Value::Number(value as f64),
    ])
    .to_bytes()))
}

pub fn matrix() -> Vec<String> {
    let mut ran = vec![];
    for case in [
        Case::Session,
        Case::Superseded,
        Case::Retired,
        Case::Duplicate,
    ] {
        check(|s| core(SOURCE, s), http, response, case, Seed::None).unwrap();
        check(|s| calling(SOURCE, s), app_calls, called, case, Seed::None).unwrap();
        ran.push(format!("reply {case:?}: core HTTP, core app call"));
    }
    ran
}

#[test]
pub(super) fn reply_identity_matrix() {
    for line in matrix() {
        println!("{line}");
    }
}

#[test]
fn seeded_reply_admission_and_state_or_scene_writes_are_refused() {
    for (case, seed) in [
        (Case::Session, Seed::Session),
        (Case::Superseded, Seed::Retired),
        (Case::Duplicate, Seed::Duplicate),
        (Case::Session, Seed::State),
        (Case::Session, Seed::Scene),
    ] {
        assert!(
            check(|s| core(SOURCE, s), http, response, case, seed).is_err(),
            "core {case:?}/{seed:?}"
        );
        assert!(
            check(|s| calling(SOURCE, s), app_calls, called, case, seed).is_err(),
            "call {case:?}/{seed:?}"
        );
    }
}

fn issuing<E: Inspect>(
    e: E,
    calls: impl Fn(&mut E) -> Vec<E::Capability>,
    reply: impl Fn(u8) -> Reply,
    seed: Seed,
) -> Result<(), String> {
    let mut d = Drive::new(e);
    let work = calls(&mut d.e);
    assert_eq!(work.len(), 1);
    if seed == Seed::Inline {
        d.e.deliver(&work[0], reply(9));
    }
    let turns = d.e.turns(0);
    if turns.len() != 1 || turns.iter().any(|t| matches!(t.cause, Cause::Deliver(_))) {
        return Err("a reply ran before the issuing call returned to the carrier".into());
    }
    let before = d.capture();
    assert_eq!(d.e.deliver(&work[0], reply(9)), Verdict::Accepted);
    assert!(d.capture().scene.header.revision > before.scene.header.revision);
    Ok(())
}

#[test]
pub(super) fn issuing_exposes_work_and_never_runs_a_reply_inline() {
    issuing(core(SOURCE, 7), http, response, Seed::None).unwrap();
    issuing(calling(SOURCE, 7), app_calls, called, Seed::None).unwrap();
    assert!(issuing(core(SOURCE, 7), http, response, Seed::Inline).is_err());
    assert!(issuing(calling(SOURCE, 7), app_calls, called, Seed::Inline).is_err());
}

#[test]
pub(super) fn reply_boot_aliases_are_refused() {
    // Reopening the same session id produces a fresh construction generation.
    let mut first = Drive::new(core(SOURCE, 7));
    let old = http(&mut first.e).remove(0);
    let mut second = Drive::new(core(SOURCE, 7));
    let current = http(&mut second.e).remove(0);
    assert_eq!(
        <exact_core_engine::CoreEngine as Engine>::info(&old).ticket,
        <exact_core_engine::CoreEngine as Engine>::info(&current).ticket
    );
    let before = second.capture();
    let verdict = second.e.deliver(&old, response(9));
    assert_eq!(verdict, Verdict::StaleGeneration);
    unchanged(&before, &second.capture(), verdict).unwrap();
    assert_eq!(second.e.deliver(&current, response(4)), Verdict::Accepted);
    second.usable();
}

#[test]
pub(super) fn durable_cannot_answer_one_shot() {
    let mut d = Drive::new(core(SOURCE, 7));
    let work = http(&mut d.e).remove(0);
    let durable = Reply::Durable(DurableCompletion {
        operation: 1,
        attempt: 1,
        recovery: Recovery::Idempotent,
        outcome: Ok(b"{}".to_vec()),
    });
    let verdict = d.e.deliver(&work, durable);
    assert_eq!(verdict, Verdict::ReplyRefused);
    assert!(verdict.delivered());
    // Refusing a mismatched reply kind spends the one-shot capability without poisoning the session.
    assert_eq!(d.e.deliver(&work, response(7)), Verdict::Consumed);
    d.usable();
}

#[test]
pub(super) fn durable_identity_and_recovery_matrix() {
    // Durable receivers check (session, generation, owner) and serialize cleanly.
    let completion = DurableCompletion {
        operation: 1,
        attempt: 1,
        recovery: Recovery::Idempotent,
        outcome: Ok(b"{}".to_vec()),
    };
    let wire = serde_json::to_string(&completion).unwrap();
    let round_trip: DurableCompletion = serde_json::from_str(&wire).unwrap();
    assert_eq!(round_trip, completion);

    // A one-shot capability refuses Reply::Durable with WrongKind without poisoning the session,
    // and foreign/reopened/cancelled capabilities are refused on their identity fields first.
    let mut a = Drive::new(core(SOURCE, 7));
    let cap_a = http(&mut a.e).remove(0);
    let mut b = Drive::new(core(SOURCE, 8));
    let cap_b = http(&mut b.e).remove(0);
    let mut reopened = Drive::new(core(SOURCE, 7));
    let _ = http(&mut reopened.e);
    let reply = Reply::Durable(completion);
    assert_eq!(a.e.deliver(&cap_b, reply.clone()), Verdict::WrongSession);
    assert_eq!(
        reopened.e.deliver(&cap_a, reply.clone()),
        Verdict::StaleGeneration
    );
    assert_eq!(press(&mut a.e, "hide"), Verdict::Accepted);
    assert_eq!(a.e.deliver(&cap_a, reply), Verdict::Cancelled);
    a.usable();
}

#[cfg(exact_canvas_draw)]
#[test]
pub(super) fn draws_cannot_answer_http() {
    let mut d = Drive::new(core(SOURCE, 7));
    let work = http(&mut d.e).remove(0);
    let verdict = d.e.deliver(
        &work,
        Reply::Drawn(Ok(DrawList {
            lists: vec![],
            wants_frame: false,
        })),
    );
    assert_eq!(verdict, Verdict::ReplyRefused);
    assert!(verdict.delivered());
    assert_eq!(d.e.deliver(&work, response(5)), Verdict::Consumed);
    d.usable();
}

#[cfg(exact_canvas_draw)]
#[test]
pub(super) fn draw_identity_matrix() {
    // DrawSession advances distinct construction stamps and separates sessions.
    let mut session = DrawSession::new(7);
    let first = session.advance();
    let second = session.advance();
    let foreign = DrawSession::new(8).advance();
    assert_ne!(first.stamp(), second.stamp());
    assert_ne!(first.stamp(), foreign.stamp());
    assert_eq!(first.session(), 7);
    assert_eq!(foreign.session(), 8);
}
