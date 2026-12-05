#![cfg(exact_app_calls)]

use exact_core_engine::DEFAULT_VIEWPORT;
use exact_engine_api::{
    Answered, Calls, Engine, Event, Metrics, Platform, Question, Reply, Verdict,
};
use exact_engine_calls::{Calling, CapturedAppSources};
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

const SOURCE: &str = r#"shape Answer
  value: number
source read(id: number) as shape Answer
  url "https://calls.example/{id}"
component App
  state count = 1
  resource waiting = read(0) as shape Answer else empty()
  resource answer = read(count) as shape Answer else empty()
  action replace
    count = count + 1
  view
    column
      button "Replace" press=replace testId="replace"
      text `${waiting.value}|${answer.value}`
"#;

#[test]
fn captured_ticket_visit_readers_cover_all_selections() {
    fn read<const CLOCK: bool, const SHOWN: bool>() {
        let source = CapturedAppSources::<CLOCK, SHOWN>::default();
        assert_eq!(source.take_ticket_visits(false), 0);
        assert_eq!(source.refusal(1), None);
    }

    read::<false, false>();
    read::<false, true>();
    read::<true, false>();
    read::<true, true>();
}

#[test]
fn captured_ticket_visits_count_once_and_reset() {
    let mut plan = contract::compile(SOURCE).unwrap();
    plan.fetches.clear();
    let plan = plan.encode();
    check_visits::<false, false>(&plan);
    check_visits::<false, true>(&plan);
    check_visits::<true, false>(&plan);
    check_visits::<true, true>(&plan);
}

fn check_visits<const CLOCK: bool, const SHOWN: bool>(plan: &[u8]) {
    let mut engine = Calling::<CapturedAppSources<CLOCK, SHOWN>>::new(
        plan,
        7,
        Box::new(Measure),
        DEFAULT_VIEWPORT,
    )
    .unwrap();
    engine.open("/").unwrap();
    let calls = engine.take_calls();
    assert_eq!(calls.len(), 2);
    let mut answer = calls
        .into_iter()
        .find(|call| call.target == "answer")
        .unwrap();
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "replace".into(),
    }) else {
        panic!("the replacement button is mounted");
    };
    let reply = Reply::Called(Ok(Value::record(vec![Value::Number(42.)]).to_bytes()));
    let bounded = |visits| if visits == 1 { Ok(()) } else { Err(visits) };
    for delivered in 1..=8 {
        assert_eq!(engine.source().unwrap().take_ticket_visits(false), 2);
        let started = std::time::Instant::now();
        assert_eq!(
            engine.deliver(&answer.capability, reply.clone()),
            Verdict::Accepted
        );
        let source = engine.source().unwrap();
        let visits = source.take_ticket_visits(false);
        assert_eq!(
            bounded(visits),
            Ok(()),
            "only the still-pending call is visited"
        );
        assert_eq!(source.take_ticket_visits(false), 0);
        if delivered == 1 || delivered == 8 {
            println!(
                "clock={CLOCK} shown={SHOWN}: {delivered} replies, last delivery visited {visits} ticket, elapsed {:?}",
                started.elapsed()
            );
        }
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let [next] = engine
            .take_calls()
            .try_into()
            .expect("one replacement call");
        answer = next;
    }

    engine.source().unwrap().take_ticket_visits(true);
    assert_eq!(engine.deliver(&answer.capability, reply), Verdict::Accepted);
    assert_eq!(
        bounded(engine.source().unwrap().take_ticket_visits(false)),
        Err(2),
        "the seed keeps the consumed ticket in the scan"
    );
}

#[test]
fn captured_app_sources_emit_no_phantom_write_on_refused_or_rolled_back_delivery() {
    let answer = |n: f64| Reply::Called(Ok(Value::record(vec![Value::Number(n)]).to_bytes()));
    let compile = |source: &str| {
        let mut plan = contract::compile(source).unwrap();
        plan.fetches.clear();
        let bytes = plan.encode();
        let mut engine = Calling::<CapturedAppSources<false, false>>::new(
            &bytes,
            7,
            Box::new(Measure),
            DEFAULT_VIEWPORT,
        )
        .unwrap();
        engine.open("/").unwrap();
        engine
    };

    // Case 1: commit refused in both fulfill_inner and release_failed_as_asked.
    {
        let mut engine = compile(
            r#"shape Boxed
  n: number
source fetchBox(k: number) as shape Boxed
  url "https://calls.example/{k}"
component App
  state k = 1
  resource r = fetchBox(k) as shape Boxed else empty(n=1)
  action bump
    k = k + 1
  view
    column
      button "Bump" press=bump testId="bump"
      for i in range(10 / r.n) key=i
        text `${i}`
      if failed(r)
        for j in range(1 / (r.n - 1)) key=j
          text `${j}`
"#,
        );
        let [call] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&call.capability, answer(0.)),
            Verdict::CommitRefused
        );
        assert!(engine.turns(from)[0].writes.is_empty());

        // Subsequent valid delivery records only its own write and leaks no prior target.
        let Ok(Answered::Node(Some(bump))) = engine.sync(Question::Find {
            test_id: "bump".into(),
        }) else {
            panic!("bump button");
        };
        assert_eq!(engine.post(Event::Press { node: bump }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let [next] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&next.capability, answer(5.)),
            Verdict::Accepted
        );
        let writes = &engine.turns(from)[0].writes;
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].slot, "r");
        assert_eq!(writes[0].value, "[5]");
    }

    // Case 2: trapped reply rolled back to placeholder or prior accepted value via release_failed_as_asked.
    {
        let mut engine = compile(
            r#"shape Boxed
  n: number
source fetchBox(k: number) as shape Boxed
  url "https://calls.example/{k}"
component App
  state k = 1
  resource r = fetchBox(k) as shape Boxed else empty(n=1)
  action bump
    k = k + 1
  view
    column
      button "Bump" press=bump testId="bump"
      for i in range(10 / r.n) key=i
        text `${i}`
"#,
        );
        let [first] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&first.capability, answer(0.)),
            Verdict::Accepted
        );
        assert!(
            engine.turns(from)[0].writes.is_empty(),
            "rolled-back placeholder emitted phantom write: {:?}",
            engine.turns(from)[0].writes
        );

        let Ok(Answered::Node(Some(bump))) = engine.sync(Question::Find {
            test_id: "bump".into(),
        }) else {
            panic!("bump button");
        };
        assert_eq!(engine.post(Event::Press { node: bump }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let [second] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&second.capability, answer(5.)),
            Verdict::Accepted
        );
        assert_eq!(engine.turns(from)[0].writes.len(), 1);
        assert_eq!(engine.turns(from)[0].writes[0].value, "[5]");

        assert_eq!(engine.post(Event::Press { node: bump }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        let [third] = engine.take_calls().try_into().unwrap();
        let from = engine.turns(0).len() as u64;
        assert_eq!(
            engine.deliver(&third.capability, answer(0.)),
            Verdict::Accepted
        );
        assert!(
            engine.turns(from)[0].writes.is_empty(),
            "rolled-back refresh emitted phantom write: {:?}",
            engine.turns(from)[0].writes
        );
    }
}
