use super::*;

#[test]
fn direct_reply_reopens_with_its_live_arrival() {
    use exact_engine_api::Deadlines;
    let (_app, mut state) = clock_fixture(
        "direct-reply-arrival",
        r#"source load() -> number:
  url "https://fixture.example/value"
component App:
  resource answer = load() as shape number else empty()
  view:
    text `${answer}`
"#,
    );
    let sample = std::rc::Rc::new(std::cell::Cell::new(0.));
    let read = sample.clone();
    assert_eq!(
        state.engine.live_clock(Box::new(move || read.get())),
        Verdict::Accepted
    );
    sample.set(10.);
    let Answer::Work(work) = state.handle(Op::TakeWork).unwrap() else {
        panic!("missing work")
    };
    let [work] = work.try_into().unwrap();
    assert_eq!(
        wired_verdict(
            &mut state,
            Op::Answer {
                capability: work.capability,
                reply: Reply::Response {
                    status: 200,
                    headers: vec![],
                    body: b"42".to_vec()
                }
            }
        ),
        Verdict::Accepted
    );
    let original = state.engine.turns(0);
    let arrival = original.last().unwrap().arrival;
    assert_eq!(
        arrival.map(|a| (a.ms(), a.observed_ms())),
        Some((10., Some(10.)))
    );
    assert_eq!(state.engine.screen().unwrap(), ["42"]);
    let checkpoint = state.checkpoint();
    assert!(matches!(
        state.handle(Op::Reopen(checkpoint)).unwrap(),
        Answer::Url(_)
    ));
    assert_eq!(state.engine.turns(0), original);
    assert_eq!(state.engine.screen().unwrap(), ["42"]);
}

#[test]
fn resize_reopens_at_its_recorded_key() {
    use exact_engine_api::Deadlines;
    let (_app, mut state) = clock_fixture(
        "resize-arrival",
        r#"type Extent = {
  width: number,
}
component App:
  state changed = false
  state saw = false
  resource viewport = exactViewport() as shape Extent
  action flag:
    changed = true
  action press:
    saw = changed
  task wide when viewport.width >= 600 key=1:
    change(flag)
  view:
    button testId="press" press=press:
      text `${saw}`
"#,
    );
    let time = std::rc::Rc::new(std::cell::Cell::new(0.));
    let read = time.clone();
    assert_eq!(
        state.engine.live_clock(Box::new(move || read.get())),
        Verdict::Accepted
    );
    let Answer::Answered(Answered::Node(Some(node))) = state
        .handle(Op::Sync(Question::Find {
            test_id: "press".into(),
        }))
        .unwrap()
    else {
        panic!("missing press")
    };
    let before = state.turns();
    time.set(5.);
    let mut viewport = exact_engine_api::DEFAULT_VIEWPORT;
    viewport.width = 600.;
    let mut invalid = viewport;
    invalid.height = 0.;
    let checkpoint = state.checkpoint();
    let cursor = state.between.len();
    assert_eq!(
        wired_verdict(&mut state, Op::Resize(invalid)),
        Verdict::AppRefused
    );
    assert_eq!(
        (state.checkpoint(), state.between.len()),
        (checkpoint, cursor)
    );
    assert!(state.engine.deadline().is_none());
    assert_eq!(
        wired_verdict(&mut state, Op::Resize(viewport)),
        Verdict::Accepted
    );
    assert!(
        matches!(state.between.last(), Some((_, Between::Resize(_, Some(at)))) if at.ms() == 5.)
    );
    time.set(6.);
    assert_eq!(
        wired_verdict(&mut state, Op::Post(Event::Press { node })),
        Verdict::Queued
    );
    time.set(10.);
    assert_eq!(wired_verdict(&mut state, Op::Run), Verdict::Accepted);
    let recorded = state.engine.turns(before);
    let [clock, press] = recorded.as_slice() else {
        panic!("expected resize change and press: {recorded:?}")
    };
    assert!(
        matches!(&clock.cause, Cause::ClockFired(firing) if firing.step.unwrap().scheduled_ms == Some(5.))
    );
    assert!(matches!(press.cause, Cause::Event(Event::Press { .. })));
    let checkpoint = state.checkpoint();
    assert!(matches!(
        state.handle(Op::Reopen(checkpoint)).unwrap(),
        Answer::Url(_)
    ));
    assert_eq!(state.engine.turns(before), recorded);
    assert_eq!(state.engine.state(&["saw".into()]).unwrap(), ["true"]);
}
