use super::Measured;
use crate::{captured, entries};
use exact_engine_api::*;
use exact_engine_interim::{Calling, Declared, Lifecycle, Links, DEFAULT_VIEWPORT};

pub(crate) const TIMER: &str = r#"component App
  state fired = -1
  action fire
    fired = performanceNow()
  task first mount
    after(5, fire)
  view
    column width="100%" testId="label"
      text `${fired}`
"#;

fn present(engine: &mut impl Engine) {
    let h = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
}

#[test]
fn captured_receiver_keeps_the_arm_and_uses_the_resume_reading() {
    let bytes = contract::compile(TIMER).unwrap().encode();
    let core = captured::both::E::from_plan_inputs::<false>(
        &bytes,
        7,
        Box::new(Measured),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    let mut engine = Lifecycle::select(core);
    engine.open("/").unwrap();
    present(&mut engine);
    let arm = engine.armed_deadline().unwrap();
    assert_eq!(entries::arm(engine.deadline(), 0.).unwrap().0, 5.);
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let turns = engine.turns(0);
    assert_eq!(engine.post_deadline(arm, 6.), Verdict::Suspended);
    assert_eq!(engine.turns(0), turns);
    assert_eq!(engine.deadline(), Some(arm.time));
    assert_eq!(
        engine.armed_deadline(),
        None,
        "do not install a new arm while suspended"
    );

    assert_eq!(
        engine.post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    assert_eq!(engine.armed_deadline(), Some(arm));
    assert_eq!(engine.post_deadline(arm, 17.), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let scheduled: Vec<_> = engine
        .turns(turns.len() as u64)
        .into_iter()
        .filter_map(|turn| match turn.cause {
            Cause::ClockFired(firing) if firing.step.unwrap().scheduled_ms.is_some() => {
                Some(firing)
            }
            _ => None,
        })
        .collect();
    let [firing] = <[_; 1]>::try_from(scheduled).expect("one scheduled timer firing");
    assert_eq!(firing.arm, arm);
    assert_eq!(firing.arrival.unwrap().ms(), 17.);
    assert_eq!(engine.post_deadline(arm, 17.), Verdict::Consumed);
}

#[test]
#[ignore = "awaits a wake entry that does not post a legacy interval while suspended"]
fn legacy_wake_refusal_does_not_leave_a_stale_interval() {
    let bytes = contract::compile(TIMER).unwrap().encode();
    let core = Calling::<Declared>::from_plan_inputs::<true>(
        &bytes,
        7,
        Box::new(Measured),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    let mut engine = Lifecycle::select(core);
    engine.open("/").unwrap();
    present(&mut engine);

    // The legacy entry has no token. It reads the clock, posts an interval
    // and then asks the session to run. Use the engine door that a selected
    // session would lend to those operations.
    let legacy_wake = |engine: &mut Lifecycle<Calling<Declared>>, now: f64| {
        let from = engine.deadline().expect("scheduled wake").now_ms;
        let posted = engine.post(Event::Clock {
            by_ms: Some((now - from).max(0.)),
        });
        if posted == Verdict::Queued {
            engine.run()
        } else {
            posted
        }
    };

    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let before = engine.turns(0);
    assert_eq!(legacy_wake(&mut engine, 6.), Verdict::Suspended);
    assert_eq!(engine.turns(0), before);
    assert_eq!(entries::arm(engine.deadline(), 6.).unwrap().0, 5.);
    assert_eq!(
        engine.post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    assert_eq!(legacy_wake(&mut engine, 17.), Verdict::Accepted);
    let advanced: f64 = engine
        .turns(before.len() as u64)
        .iter()
        .map(|turn| match turn.cause {
            Cause::Event(Event::Clock { by_ms: Some(delta) }) => delta,
            ref cause => panic!("unexpected resumed cause: {cause:?}"),
        })
        .sum();
    let drained = engine.run();
    eprintln!("first resumed read advanced {advanced} ms; next run {drained:?}");
    assert_eq!((advanced, drained), (17., Verdict::Idle));
}
