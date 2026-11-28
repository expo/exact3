use exact_apple_session::{captured_session, Session, BODY_CEILING};
use exact_engine_api::{Answered, Engine, Event, Metrics, Platform, Question, Reply, Verdict};
use exact_engine_interim::{Calling, CapturedInputs, Interim, Links, DEFAULT_VIEWPORT};
use exact_loader::{faults::Faults, Exchange, Loaded};
use std::time::Instant;

mod loader_oracle {
    // Use the loader oracle's allocator so both checks count the same record copies.
    include!("../../../loader/tests/refused_history.rs");

    pub(super) fn materialized<R>(retained: usize, during: impl FnOnce() -> R) -> (R, usize) {
        history_allocations::measure(retained, during)
    }
}

struct Measure;

impl Platform for Measure {
    fn measure(&self, _: &str, _: f32, _: f32) -> Metrics {
        Metrics {
            width: 20.0,
            height: 12.0,
            baseline: 9.0,
        }
    }
}

const RETAINED: [usize; 3] = [8, 64, 512];

fn check_history(copies: [[usize; 3]; 2]) {
    assert_eq!(copies, [[0; 3]; 2], "a refusal needs only the turn count");
}

#[test]
#[should_panic(expected = "a refusal needs only the turn count")]
fn a_loader_that_counts_by_cloning_fails_the_apple_refusal_budget() {
    let copies = refusal_history(true);
    assert_eq!(copies, [RETAINED; 2]);
    check_history(copies);
}

#[test]
fn apple_loader_refusals_copy_no_turn_record() {
    check_history(refusal_history(false));
}

fn refusal_history(cloning: bool) -> [[usize; 3]; 2] {
    let plan = contract::compile(
        r#"shape Item
  value: string
source read() as shape Item
  url "https://items.example/item"
component App
  resource item = read() as shape Item else empty()
  state counter = 0
  action increment
    counter = counter + 1
  view
    column
      text item.value
      button press=increment testId="turn"
        text `${counter}`
"#,
    )
    .unwrap()
    .encode();
    let viewport = DEFAULT_VIEWPORT;
    let mut copies = [[0; 3]; 2];
    for (index, retained) in RETAINED.into_iter().enumerate() {
        let engine = Calling::<CapturedInputs<true, true>>::new(
            &plan,
            2,
            Box::new(Measure),
            viewport,
            Links::ALL,
        )
        .unwrap();
        let [plain, captured] = &mut copies;
        if cloning {
            let plain_engine =
                Interim::from_plan(&plan, 1, Box::new(Measure), viewport, Links::ALL).unwrap();
            // The seed counts turns by cloning the retained records.
            let mut plain_loader =
                Loaded::with_turn_count(plain_engine, Faults::default(), BODY_CEILING, |engine| {
                    engine.turns(0).len()
                });
            let mut captured_loader =
                Loaded::with_turn_count(engine, Faults::default(), BODY_CEILING, |engine| {
                    engine.turns(0).len()
                });
            plain_loader.open("/").unwrap();
            captured_loader.open("/").unwrap();
            plain[index] = refused_completion("plain cloning", &mut plain_loader, retained);
            captured[index] =
                refused_completion("captured cloning", &mut captured_loader, retained);
        } else {
            let mut plain_session = Session::boot::<true>(
                &plan,
                1,
                viewport.width,
                viewport.height,
                viewport.font,
                Box::new(Measure),
                Links::ALL,
            )
            .unwrap();
            let mut captured_session = captured_session::Session::prepared::<true>(engine).unwrap();
            plain[index] = refused_completion("plain", plain_session.engine().unwrap(), retained);
            captured[index] =
                refused_completion("captured", captured_session.engine().unwrap(), retained);
        }
    }
    copies
}

fn refused_completion(
    constructor: &str,
    engine: &mut impl Engine<Capability = Exchange>,
    retained: usize,
) -> usize {
    let request = engine
        .take_work()
        .pop()
        .expect("opening issues the request");
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"{"value":"done"}"#.to_vec(),
    };
    assert_eq!(
        engine.deliver(&request.capability, reply.clone()),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "turn".into(),
    }) else {
        panic!("the turn control is shown");
    };
    for _ in engine.turns(0).len()..retained {
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    }
    assert_eq!(engine.turns(0).len(), retained);

    let start = Instant::now();
    let (verdict, copies) =
        loader_oracle::materialized(retained, || engine.deliver(&request.capability, reply));
    let elapsed = start.elapsed();
    assert_eq!(verdict, Verdict::Consumed);
    let turns = engine.turns(retained as u64);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].index, retained as u64);
    assert_eq!(turns[0].verdict, Verdict::Consumed);
    assert!(turns[0].writes.is_empty());
    assert!(engine.take_work().is_empty());
    eprintln!(
        "{constructor}: {retained} retained, {copies} copied in {} µs",
        elapsed.as_micros()
    );
    copies
}
