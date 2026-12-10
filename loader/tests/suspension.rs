use exact_core_engine::{CoreEngine, HostInputs, Lifecycle};
use exact_engine_api::*;
use exact_loader::{
    faults::{Action, Faults, Row},
    Loaded, Loader,
};
use std::time::Instant;

struct Measure;

impl StyledPlatform for Measure {
    fn measure(&self, r: &Measurement<'_>) -> Metrics {
        let len: usize = r.runs.iter().map(|run| run.text.len()).sum();
        let size = r.runs[0].style.font_size;
        let width = match r.width {
            exact_schema::AxisOffer::Definite(w) => (len as f32 * size * 0.5).min(w),
            exact_schema::AxisOffer::MinContent => 0.,
            exact_schema::AxisOffer::MaxContent => len as f32 * size * 0.5,
        };
        Metrics {
            width,
            height: size,
            baseline: size,
        }
    }
}

fn selected(source: &str) -> Lifecycle<CoreEngine> {
    let plan = contract::compile(source).unwrap();
    let engine = CoreEngine::new(
        plan,
        7,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Measure),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .unwrap();
    let mut engine = Lifecycle::select(engine);
    engine.open("/").unwrap();
    let header = engine.take_revision().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation,
        )),
        Verdict::Accepted
    );
    engine
}

const REQUEST: &str = r#"source read() as shape number
  url "https://fixture.example/value"
component App
  resource answer = read() as shape number
  view
    text `${answer}`
"#;

const OWNED_REQUEST: &str = r#"source read() as shape number
  url "https://fixture.example/value"
component App
  state active = true
  resource answer = read() when active as shape number
  action retire
    active = false
  view
    column
      text `${answer}`
      button press=retire testId="retire"
        text "Retire"
"#;

fn reply(number: u64) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: number.to_string().into_bytes(),
    }
}

#[test]
fn suspended_reply_commits_once_on_the_first_resumed_drive() {
    let mut loaded = Loaded::new(selected(REQUEST), Faults::default(), 1024);
    let [work] = loaded.take_work().try_into().expect("one HTTP request");
    let exchange = &work.capability;
    let ticket = exchange.info().ticket;
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let before = loaded.engine.turns(0);
    let verdict = loaded.deliver(exchange, reply(42));
    assert_eq!(verdict, Verdict::Suspended);
    assert!(!verdict.delivered());
    assert_eq!(loaded.engine.turns(0), before);

    assert_eq!(loaded.deliver(exchange, reply(99)), Verdict::Consumed);
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    assert!(loaded.take_work().is_empty());
    let turns = loaded.engine.turns(before.len() as u64);
    assert_eq!(
        turns.len(),
        1,
        "the first resumed drive commits the held reply"
    );
    assert_eq!(turns[0].cause, Cause::Deliver(ticket));
    assert_eq!(turns[0].verdict, Verdict::Accepted);
    let shown = loaded.take_revision().unwrap().unwrap();
    assert_eq!(
        shown.utf8, b"42",
        "a duplicate cannot replace the held body"
    );
    assert_eq!(loaded.deliver(exchange, reply(99)), Verdict::Consumed);
    assert_eq!(loaded.engine.turns(before.len() as u64), turns);
}

#[test]
fn an_outer_loader_holds_a_reply_for_a_wrapped_lifecycle() {
    let mut loaded = Loaded::new(selected(REQUEST), Faults::default(), 1024);
    let mut outer = Loader::new(1024);
    let mut transport = Faults::default();
    assert!(outer.pump(&mut loaded, &mut transport, 0).is_empty());
    let [work] = transport
        .take_started()
        .try_into()
        .expect("one HTTP request");
    let exchange = &work.capability;
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let before = loaded.engine.turns(0).len() as u64;
    assert_eq!(outer.complete(exchange, reply(42), 0), Verdict::Queued);
    assert_eq!(
        outer.pump(&mut loaded, &mut transport, 0)[0].1,
        Verdict::Suspended
    );
    assert!(loaded.engine.turns(before).is_empty());

    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    let verdicts = outer.pump(&mut loaded, &mut transport, 1);
    assert_eq!(verdicts.len(), 1);
    assert_eq!(verdicts[0].0.info().ticket, exchange.info().ticket);
    assert_eq!(verdicts[0].1, Verdict::Accepted);
    assert!(outer.pump(&mut loaded, &mut transport, 1).is_empty());
    assert_eq!(loaded.engine.turns(before).len(), 1);
    assert_eq!(loaded.take_revision().unwrap().unwrap().utf8, b"42");
}

#[test]
fn replay_of_a_loader_journal_across_suspension_reproduces_the_resumed_turn() {
    let mut original = Loaded::new(selected(REQUEST), Faults::default(), 1024);
    let [work] = original.take_work().try_into().expect("one HTTP request");
    let start = original.engine.turns(0).len() as u64;
    let response = reply(42);
    assert_eq!(
        original
            .engine
            .post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    assert_eq!(
        original.deliver(&work.capability, response.clone()),
        Verdict::Suspended
    );
    assert!(original.engine.turns(start).is_empty());
    assert_eq!(
        original
            .engine
            .post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    assert!(original.take_work().is_empty());
    let turns = original.engine.turns(start);
    let [turn] = turns.as_slice() else {
        panic!("one resumed reply turn")
    };
    assert_eq!(turn.cause, Cause::Deliver(work.capability.info().ticket));

    let mut replay = selected(REQUEST);
    let [work] = replay
        .take_work()
        .try_into()
        .expect("one replay HTTP request");
    let records = original.engine.session_records();
    assert_eq!(records.len(), 2);
    for record in records {
        assert_eq!(record.after_turns, replay.turns(0).len() as u64);
        let SessionInput::Activity(activity) = record.input else {
            panic!("a held reply must leave the journal untouched");
        };
        assert_eq!(replay.post_session_activity(activity), record.verdict);
    }
    assert_eq!(
        replay.replay_delivery(&work.capability, response, turn.arrival),
        Verdict::Accepted
    );
    assert_eq!(replay.session_records(), records);
    assert_eq!(replay.turns(start), turns);
    assert_eq!(replay.take_revision().unwrap().unwrap().utf8, b"42");
}

fn many_requests(count: usize) -> String {
    let mut source = String::from(
        "source read(key: number) as shape number\n  url \"https://fixture.example/{key}\"\ncomponent App\n",
    );
    for i in 0..count {
        source.push_str(&format!(
            "  resource answer{i} = read({i}) as shape number\n"
        ));
    }
    source.push_str("  view\n    column\n");
    for i in 0..count {
        source.push_str(&format!("      text `${{answer{i}}}`\n"));
    }
    source
}

#[test]
fn held_replies_keep_their_ready_order_ahead_of_new_answers() {
    let mut loaded = Loaded::new(selected(&many_requests(3)), Faults::default(), 1024);
    let [a, b, c] = loaded.take_work().try_into().expect("three HTTP requests");
    let [a, b, c] = [a.capability, b.capability, c.capability];
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let pump = |loaded: &mut Loaded<Lifecycle<CoreEngine>>| {
        loaded
            .loader
            .pump(&mut loaded.engine, &mut loaded.faults, 0)
            .into_iter()
            .map(|(exchange, verdict)| (exchange.info().ticket, verdict))
            .collect::<Vec<_>>()
    };
    let order = [&b, &a].map(|exchange| exchange.info().ticket);
    assert_eq!(loaded.loader.complete(&b, reply(2), 0), Verdict::Queued);
    assert_eq!(loaded.loader.complete(&a, reply(1), 0), Verdict::Queued);
    assert_eq!(
        pump(&mut loaded),
        order.map(|ticket| (ticket, Verdict::Suspended))
    );
    assert_eq!(loaded.loader.complete(&c, reply(3), 0), Verdict::Queued);
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    let expected = [order[0], order[1], c.info().ticket].map(|ticket| (ticket, Verdict::Accepted));
    assert_eq!(pump(&mut loaded), expected);
    assert!(pump(&mut loaded).is_empty());
    assert!(loaded.faults.take_started().is_empty());
}

#[test]
fn settling_new_transport_answers_offers_older_held_replies_once() {
    let faults = Faults::new(
        [1, 2]
            .map(|n| Row {
                prefix: format!("https://fixture.example/{n}"),
                method: Some("GET".into()),
                action: Action::Answer(reply(n)),
                after: n,
                park: false,
                times: Some(1),
            })
            .to_vec(),
    )
    .unwrap();
    let mut loaded = Loaded::new(selected(&many_requests(3)), faults, 1024);
    let work = loaded.take_work();
    assert_eq!(work.len(), 3);
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let before = loaded.engine.session_records().len();
    assert!(loaded.settle(1).completed.is_empty());
    assert_eq!(loaded.engine.session_records().len(), before);
    assert!(loaded.settle(2).completed.is_empty());
    assert_eq!(loaded.engine.session_records().len(), before);
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Running),
        Verdict::Accepted
    );
    let before = loaded.engine.turns(0).len() as u64;
    assert!(loaded.settle(3).completed.is_empty());
    let turns = loaded.engine.turns(before);
    let expected = [1, 2].map(|n| {
        let url = format!("https://fixture.example/{n}");
        let request = work.iter().find(|request| request.url == url).unwrap();
        (
            Cause::Deliver(request.capability.info().ticket),
            Verdict::Accepted,
        )
    });
    assert_eq!(
        turns
            .into_iter()
            .map(|turn| (turn.cause, turn.verdict))
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(loaded.faults.hits(), [1, 1]);
}

#[test]
fn cancellation_and_the_retired_owners_verdict_end_a_held_reply() {
    for drain_notice in [false, true] {
        let mut loaded = Loaded::new(selected(OWNED_REQUEST), Faults::default(), 1024);
        let [work] = loaded.take_work().try_into().expect("one HTTP request");
        let exchange = &work.capability;
        let ticket = exchange.info().ticket;
        let Answered::Node(Some(node)) = loaded
            .engine
            .sync(Question::Find {
                test_id: "retire".into(),
            })
            .unwrap()
        else {
            panic!("the retirement control is shown");
        };
        assert_eq!(
            loaded
                .engine
                .post_session_activity(SessionActivity::Suspended),
            Verdict::Accepted
        );
        assert_eq!(loaded.deliver(exchange, reply(42)), Verdict::Suspended);
        assert_eq!(loaded.engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(loaded.engine.run(), Verdict::Suspended);
        assert_eq!(
            loaded
                .engine
                .post_session_activity(SessionActivity::Running),
            Verdict::Accepted
        );
        // The queued command retires the request owner before the carrier drives.
        assert_eq!(loaded.engine.run(), Verdict::Accepted);
        let before = loaded.engine.turns(0).len() as u64;
        if drain_notice {
            // Observe the door's independent terminal verdict.
            assert_eq!(loaded.engine.take_cancelled(), [ticket]);
        }
        let outcomes = loaded
            .loader
            .pump(&mut loaded.engine, &mut loaded.faults, 0);
        let aborted = loaded.faults.take_aborted();
        let turns = loaded.engine.turns(before);
        if drain_notice {
            let [(retired, verdict)] = outcomes.as_slice() else {
                panic!("the held reply should reach its retired door once");
            };
            assert_eq!(
                (retired.info().ticket, *verdict),
                (ticket, Verdict::Cancelled)
            );
            assert!(aborted.is_empty());
            assert_eq!(turns.len(), 1);
            assert_eq!(
                (turns[0].cause.clone(), turns[0].verdict),
                (Cause::Deliver(ticket), Verdict::Cancelled)
            );
            assert_eq!(loaded.deliver(exchange, reply(99)), Verdict::Consumed);
        } else {
            assert!(outcomes.is_empty());
            assert_eq!(
                aborted
                    .into_iter()
                    .map(|aborted| aborted.info().ticket)
                    .collect::<Vec<_>>(),
                [ticket]
            );
            assert!(turns.is_empty());
            assert_eq!(loaded.deliver(exchange, reply(99)), Verdict::Cancelled);
        }
        assert!(loaded.take_work().is_empty());
    }
}

fn retry_work(retained: usize, held: usize, seed_repeat: bool) -> usize {
    let mut loaded = Loaded::new(selected(&many_requests(retained)), Faults::default(), 1024);
    let work = loaded.take_work();
    assert_eq!(work.len(), retained);
    assert_eq!(
        loaded
            .engine
            .post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    for item in &work[..held] {
        assert_eq!(
            loaded.loader.complete(&item.capability, reply(7), 0),
            Verdict::Queued
        );
    }
    assert!(loaded.take_work().is_empty());
    let before = loaded.engine.session_records().len();
    let start = Instant::now();
    let mut drive = || {
        let verdicts = loaded
            .loader
            .pump(&mut loaded.engine, &mut loaded.faults, 0);
        assert!(verdicts
            .iter()
            .all(|(_, verdict)| *verdict == Verdict::Suspended));
        verdicts.len()
    };
    let mut held_reports = drive();
    if seed_repeat {
        held_reports += drive();
    }
    let elapsed = start.elapsed();
    assert_eq!(loaded.engine.session_records().len(), before);
    println!("{held} held of {retained} retained, {held_reports} reports, {elapsed:?}",);
    held_reports
}

fn check_retry_bound(attempts: usize, held: usize) -> Result<(), usize> {
    if attempts == held {
        Ok(())
    } else {
        Err(attempts)
    }
}

#[test]
fn each_suspended_drive_offers_each_held_reply_once_at_both_sizes() {
    for (retained, held) in [(8, 1), (64, 1), (64, 8)] {
        assert_eq!(
            check_retry_bound(retry_work(retained, held, false), held),
            Ok(())
        );
        assert_eq!(
            check_retry_bound(retry_work(retained, held, true), held),
            Err(held * 2)
        );
    }
}
