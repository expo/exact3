use super::*;
use exact_engine_api::{Answered, ClockFiring, Question};

#[test]
fn reader_future_arrival_cannot_drive_timers_past_live_time() {
    let plan = compile(
        r#"component App:
  state count = 0
  state tickAt = -1
  state pressAt = -1
  action tick:
    count = count + 1
    tickAt = performanceNow()
  action press:
    pressAt = performanceNow()
  task pulse mount:
    every(5, tick)
  view:
    column:
      button "first" press=press
      text `${count}/${tickAt}/${pressAt}`
"#,
    );
    let mut probe = Probe::new(timed(&plan));
    let time = Rc::new(Cell::new(2.));
    let reads = Rc::new(Cell::new(0));
    let (sample, count) = (time.clone(), reads.clone());
    assert_eq!(
        probe.engine.live_clock(Box::new(move || {
            count.set(count.get() + 1);
            sample.get()
        })),
        Verdict::Accepted
    );
    probe.show();
    let node = probe.node("first");
    let event = Event::Press { node };
    let verdict = probe.engine.post_at(event, 12.);
    probe.admission("first", node, verdict);
    assert_eq!(verdict, Verdict::Queued);
    reads.set(0);
    assert_eq!(probe.engine.run(), Verdict::Accepted);
    let early_reads = reads.replace(0);
    probe.collect();
    probe.show();
    let early = text(&probe.shown);
    let first_deadline = probe.engine.deadline().unwrap().at_ms;
    time.set(12.);
    let wake = probe.engine.armed_deadline().unwrap();
    let posted = probe.engine.post_deadline(wake, 12.);
    reads.set(0);
    let verdict = probe.engine.run();
    let late_reads = reads.replace(0);
    probe.collect();
    probe.show();
    let late = text(&probe.shown);
    let next = probe.engine.deadline().unwrap().at_ms;
    println!(
        "live 2: {early}, deadline {first_deadline}, {early_reads} reads; live 12: {posted:?}/{verdict:?}, {late}, deadline {next}, {late_reads} reads; {:?}",
        probe.trace
    );
    assert_eq!(
        (early.as_str(), first_deadline, late.as_str(), next),
        ("0/-1/2", 5., "1/12/2", 15.)
    );
    assert_eq!((posted, verdict), (Verdict::Queued, Verdict::Accepted));
    assert_eq!((early_reads, late_reads), (1, 2));
    reads.set(0);
    assert_eq!(probe.engine.run(), Verdict::Idle);
    assert_eq!(reads.get(), 0);
    probe.replay_journal(&plan);
}

const CANCEL: &str = r#"component App:
  state enabled = true
  state count = 0
  action cancel:
    enabled = false
  action noop:
    enabled = enabled
  action tick:
    count = count + 1
  task alarm when enabled key=1:
    after(5, tick)
  view:
    column:
      button "first" testId="first" press=cancel
      button "second" press=noop
      button "third" press=noop
      text `${count}`
"#;

#[test]
fn sync_keeps_stamps_and_the_legacy_append_gets_its_own() {
    let mut probe = Probe::new(timed(&compile(CANCEL)));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    let before = probe.next;
    let cancel = probe.node("first");
    let inert = probe.node("second");
    let third = probe.node("third");
    assert_eq!(
        probe.engine.post_at(Event::Press { node: cancel }, 1.),
        Verdict::Queued
    );
    assert_eq!(
        probe.engine.post_at(Event::Press { node: inert }, 6.),
        Verdict::Queued
    );
    time.set(7.);
    assert_eq!(
        probe.engine.post(Event::Press { node: third }),
        Verdict::Queued
    );
    time.set(10.);
    assert!(matches!(
        probe.engine.sync(Question::Find {
            test_id: "first".into()
        }),
        Ok(Answered::Node(Some(_)))
    ));
    let turns = probe.engine.turns(before);
    let seen: Vec<_> = turns
        .iter()
        .map(|turn| match &turn.cause {
            Cause::Event(Event::Press { node }) => (Some(*node), turn.arrival.map(|a| a.ms())),
            Cause::ClockFired(firing) => (None, firing.step.and_then(|step| step.scheduled_ms)),
            cause => panic!("unexpected input: {cause:?}"),
        })
        .collect();
    assert_eq!(
        seen,
        [
            (Some(cancel), Some(1.)),
            (Some(inert), Some(6.)),
            (Some(third), Some(7.))
        ]
    );
}

fn poll_plan(http: bool) -> Plan {
    let http_source = if http {
        "source load() -> number:\n  url \"https://fixture.example/value\"\n"
    } else {
        ""
    };
    let http_resource = if http {
        "  resource answer = load() as shape number else empty()\n"
    } else {
        ""
    };
    let answer = if http { "/${answer}" } else { "" };
    let source = format!(
        r#"type Reading = {{
  timestamp: number,
  sequence: number,
  samples: number[],
  dropped: number,
  interrupted: bool,
}}
{http_source}component App:
  state copied = -1
  resource reading = readClock() as shape Reading else empty()
{http_resource}  action copy:
    copied = reading.timestamp
  view:
    column:
      button "first" press=copy
      text `${{reading.timestamp}}/${{copied}}{answer}`
"#
    );
    let plan = compile(&source);
    let source_index = plan
        .sources
        .iter()
        .position(|row| plan.str(row.name) == "readClock")
        .unwrap();
    let mut builder = PlanBuilder::from_plan(plan);
    builder.module(
        SourcesId(source_index.try_into().unwrap()),
        ("fixture", "@fixture/meters"),
        "readClock",
        false,
        true,
        "always",
        "",
        r#"{"takes":[],"default":{"timestamp":0},"poll":{"option":"period","default":5},"samples":{"rate":1000}}"#,
    );
    builder.finish().unwrap()
}

#[test]
#[ignore = "direct delivery advances due work to live time"]
fn direct_reply_leaves_independent_poll_behind_press() {
    let mut probe = Probe::new(timed(&poll_plan(true)));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    let [work] = probe.engine.take_work().try_into().unwrap();
    time.set(1.);
    probe.raw("first");
    time.set(10.);
    assert_eq!(
        probe.engine.deliver(
            &work.capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: b"9".to_vec()
            }
        ),
        Verdict::Accepted
    );
    probe.run_inputs();
    probe.finish_wakes(10.);
    assert_eq!(text(&probe.shown), "10/0/9");
}

#[test]
fn poll_uses_one_start_sample() {
    let mut probe = Probe::new(timed(&poll_plan(false)));
    let calls = Rc::new(Cell::new(None));
    let read = calls.clone();
    assert_eq!(
        probe.engine.live_clock(Box::new(move || {
            let Some(i) = read.get() else { return 0. };
            read.set(Some(i + 1));
            if i == 0 { 10. } else { 11. }
        })),
        Verdict::Accepted
    );
    probe.show();
    let arm = probe.engine.armed_deadline().unwrap();
    assert_eq!(arm.time.at_ms, 5.);
    assert_eq!(probe.engine.post_deadline(arm, 5.), Verdict::Queued);
    calls.set(Some(0));
    assert_eq!(probe.engine.run(), Verdict::Accepted);
    probe.show();
    assert_eq!(
        (
            text(&probe.shown),
            probe.engine.deadline().unwrap().at_ms,
            calls.get()
        ),
        ("10/-1".into(), 15., Some(2))
    );
    let samples = only_firing(&probe.engine, probe.next).live.unwrap().samples;
    assert_eq!(samples, [10., 11.]);
}

#[test]
fn a_rekeying_change_lets_its_cancelling_press_run() {
    for rows in [8, 64] {
        let plan = rekeying_plan(rows);
        check_rekeying_change::<false>(&plan, rows);
        check_rekeying_change::<true>(&plan, rows);
    }
}

fn rekeying_plan(rows: usize) -> Plan {
    let mut source = CANCEL
        .replace(
            "  action tick:\n",
            "  state bit = false\n  action tick:\n    bit = !bit\n",
        )
        .replace("key=1:\n    after(5, tick)", "key=1:\n    change(tick)");
    source.push_str(&format!(
        "      for row in range({rows}) key=row:\n        text `${{row}}`\n"
    ));
    let plan = compile(&source);
    let bit = plan
        .slots
        .iter()
        .position(|slot| plan.str(slot.name) == "bit")
        .unwrap();
    let mut key = exact_plan::asm::Asm::new();
    key.load_slot(exact_plan::generated::SlotsId(bit.try_into().unwrap()));
    let mut plan = PlanBuilder::from_plan(plan);
    let key = plan.code(key);
    // The source analyzer excludes self-rekeying tasks. Exercise the delivered plan boundary.
    plan.set_timer_gate(exact_plan::generated::TimersId(0), None, Some(key));
    plan.finish().unwrap()
}

fn check_rekeying_change<const SHOWN: bool>(plan: &Plan, rows: usize) {
    let engine = || timed(plan);
    let post = |p: &mut Probe<Timed>| {
        if SHOWN {
            let id = p.engine.shown_identity();
            p.shown("first", id);
        } else {
            p.raw("first");
        }
    };
    let mut seek = Probe::new(engine());
    seek.show();
    post(&mut seek);
    assert_eq!(seek.engine.run(), Verdict::Accepted);
    assert_eq!(seek.engine.turns(seek.next).len(), 1);
    assert!(seek.engine.deadline().is_none());

    let mut probe = Probe::new(engine());
    let time = settable_clock(&mut probe.engine);
    probe.show();
    time.set(1.);
    post(&mut probe);
    time.set(10.);
    let start = std::time::Instant::now();
    let verdict = probe.engine.run();
    let elapsed = start.elapsed();
    let turns = probe.engine.turns(probe.next);
    let (press, due) = turns.split_last().expect("timestamps must produce turns");
    println!(
        "{rows} retained rows, shown={SHOWN}: {} due turns, one press in {elapsed:?}",
        due.len()
    );
    assert_eq!((verdict, due.len()), (Verdict::CommitRefused, 4096));
    assert!(due.iter().all(
        |turn| matches!(turn.cause, Cause::ClockFired(_)) && turn.verdict == Verdict::Accepted
    ));
    assert!(matches!(
        &press.cause,
        Cause::Event(Event::Press { .. }) | Cause::Event(Event::Shown { .. })
    ));
    assert_eq!(press.verdict, Verdict::Accepted);
    assert_eq!(probe.engine.posted_len(), 0);
    assert!(probe.engine.deadline().is_none());
    assert_eq!(probe.engine.run(), Verdict::Idle);
}

fn only_firing(engine: &Timed, from: u64) -> ClockFiring {
    let turns = engine.turns(from);
    let [turn] = turns.as_slice() else {
        panic!("one firing, got {} turns", turns.len())
    };
    let Cause::ClockFired(firing) = &turn.cause else {
        panic!("expected a clock firing")
    };
    (**firing).clone()
}

#[test]
fn poll_replays_a_checkpoint_and_completion_sample() {
    let plan = poll_plan(false);
    let firing: ClockFiring = serde_json::from_str(include_str!("poll-recording.json")).unwrap();
    let mut replay = Probe::new(timed(&plan));
    assert_eq!(replay.engine.replay_clock_step(&firing), Verdict::Accepted);
    assert_eq!(only_firing(&replay.engine, replay.next), firing);
    settable_clock(&mut replay.engine).set(10.);
    assert_eq!(replay.engine.deadline().unwrap().at_ms, 15.);
    replay.show();
    assert_eq!(text(&replay.shown), "10/-1");
}

#[test]
fn seek_finishes_on_its_ten_thousandth_firing() {
    let source = "component App\n  state count = 0\n  action tick\n    count = count + 1\n  task pulse mount\n    every(1, tick)\n  view\n    text `${count}`\n";
    let mut probe = Probe::new(timed(&compile(source)));
    let arm = probe.engine.armed_deadline().unwrap();
    assert_eq!(probe.engine.post_deadline(arm, 10000.), Verdict::Queued);
    let verdict = probe.engine.run();
    probe.show();
    assert_eq!(
        (
            verdict,
            text(&probe.shown),
            probe.engine.deadline().unwrap().at_ms
        ),
        (Verdict::Accepted, "10000".into(), 10001.)
    );
    assert_eq!(
        probe
            .engine
            .turns(probe.next)
            .iter()
            .filter(|turn| matches!(turn.cause, Cause::ClockFired(_)))
            .count(),
        10000
    );
    assert_eq!(probe.engine.run(), Verdict::Idle);
}

#[test]
fn the_change_inherits_the_press_key() {
    let source = r#"component App
  state opened = false
  state changed = 0
  state copied = -1
  action start
    opened = true
  action changeValue
    changed = 1
  action observe
    copied = changed
  task gate when opened key=1
    change(changeValue)
  view
    column
      button "first" press=start
      button "second" press=observe
      text `${copied}`
"#;
    let mut probe = Probe::new(timed(&compile(source)));
    let time = settable_clock(&mut probe.engine);
    probe.show();
    time.set(1.);
    probe.raw("first");
    time.set(6.);
    probe.raw("second");
    time.set(10.);
    probe.run_inputs();
    assert_eq!(text(&probe.shown), "1");
    let [press, change, observe] = probe.journal.as_slice() else {
        panic!("expected press, change and observation")
    };
    assert!(matches!(press.cause, Cause::Event(Event::Press { .. })));
    assert!(
        matches!(&change.cause, Cause::ClockFired(firing) if firing.step.unwrap().scheduled_ms == Some(1.))
    );
    assert!(matches!(observe.cause, Cause::Event(Event::Press { .. })));
}
