use crate::{captured, entries::arm};
use captured::both::{
    exact_session_acknowledge, exact_session_free, exact_session_run, fire, read_deadline, E,
};
use exact_apple_session::captured_session::Session;
use exact_engine_api::*;
use exact_engine_interim::Interim;
use exact_scene::{Metrics, Target};
use std::{cell::Cell, ffi::c_void, rc::Rc};
type SelectedSession = Session<E>;
struct Measured;
impl Platform for Measured {
    fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
        let w = text.chars().count() as f32 * size * 0.5;
        Metrics {
            width: w,
            height: size * 1.2,
            baseline: size * 0.8,
        }
    }
}
fn list() -> (*mut c_void, Rc<Cell<f64>>) {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/apple-list/app.contract");
    let plan = contract::compile_path(&path).unwrap().encode();
    let links = Interim::required_links(&plan).unwrap();
    let engine = E::from_plan_inputs::<true>(
        &plan,
        3,
        Box::new(Measured),
        Viewport {
            width: 390.,
            height: 700.,
            font: 17.,
        },
        links,
    )
    .unwrap();
    let mut session = Session::prepared::<true>(engine).unwrap();
    let clock = fixture_clock(&mut session, 10_000.);
    (Box::into_raw(Box::new(session)).cast(), clock)
}
fn fixture_clock(session: &mut SelectedSession, start: f64) -> Rc<Cell<f64>> {
    let clock = Rc::new(Cell::new(start));
    lend_fixture_clock(session, &clock);
    clock
}
fn lend_fixture_clock(session: &mut SelectedSession, clock: &Rc<Cell<f64>>) {
    let now = clock.clone();
    assert_eq!(
        session
            .engine()
            .unwrap()
            .engine
            .live_clock(Box::new(move || now.get())),
        Verdict::Accepted,
    );
}
fn typed(raw: *mut c_void, text: &str) -> Vec<String> {
    let s = unsafe { &mut *raw.cast::<SelectedSession>() };
    let field = match s.engine().unwrap().sync(Question::Find {
        test_id: "search".into(),
    }) {
        Ok(Answered::Node(Some(n))) => n,
        other => panic!("{other:?}"),
    };
    assert!(s.post(Event::Text {
        node: field,
        text: text.into()
    }));
    assert!(unsafe { exact_session_run(raw) });
    s.engine()
        .unwrap()
        .take_work()
        .into_iter()
        .map(|w| w.url)
        .collect()
}
fn deadline(raw: *mut c_void, now: f64) -> Option<(ArmedDeadline, f64)> {
    let (mut at, mut leeway) = (0.0, 0.0);
    let mut arm = std::ptr::null_mut();
    if !unsafe { read_deadline(raw, now, &mut at, &mut leeway, &mut arm) } {
        return None;
    }
    let deadline = unsafe { *arm };
    assert_eq!(at, deadline.time.at_ms);
    unsafe { captured::exact_armed_deadline_release(arm) };
    Some((deadline, leeway))
}

extern "C" {
    fn exact_clock_shown_shown_identity(raw: *mut c_void) -> *mut c_void;
    fn exact_clock_shown_press(
        raw: *mut c_void,
        target: *const Target,
        shown: *const c_void,
        queued: *mut bool,
    ) -> bool;
    fn exact_clock_shown_run_shown(raw: *mut c_void, ran: *mut bool) -> bool;
}

#[derive(Debug, PartialEq)]
enum RecordedInput {
    Timer(f64),
    Press(f64),
}

#[derive(Clone, Copy)]
enum Dispatch {
    Press,
    Wake,
    AbortedWake,
    RetiredWake,
}

fn captured_order(dispatch: Dispatch, presses: usize) -> (Vec<RecordedInput>, Option<f64>) {
    let abort = matches!(dispatch, Dispatch::AbortedWake);
    let fault = if abort {
        "    divisor = 1 / (divisor - divisor)\n"
    } else {
        ""
    };
    let plan = contract::compile(&format!(
        r#"component App
  state count = 0
  state divisor = 1
  action add
    count = count + 1
  action press
    count = count + 1
{fault}  task first mount
    after(5, add)
  task second mount
    after(9, add)
  view
    button "Add" press=press testId="add"
"#,
    ))
    .unwrap()
    .encode();
    let engine = E::from_plan_inputs::<false>(
        &plan,
        3,
        Box::new(Measured),
        exact_engine_interim::DEFAULT_VIEWPORT,
        Interim::required_links(&plan).unwrap(),
    )
    .unwrap();
    let mut session = Session::prepared::<true>(engine).unwrap();
    let clock = fixture_clock(&mut session, 0.);
    let frame = session.take().unwrap();
    let h = frame.header;
    let engine = session.engine().unwrap();
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "add".into(),
    }) else {
        panic!("the press target was not shown");
    };
    let generation = frame
        .nodes
        .iter()
        .find(|n| n.node == node)
        .unwrap()
        .generation;
    let before = engine.turns(0).len();
    let raw = (&mut session as *mut SelectedSession).cast();
    let mut queued = false;
    let mut ran = false;
    unsafe {
        assert!(exact_session_acknowledge(
            raw,
            &Acknowledgement::new(h.session, h.revision, h.generation),
        ));
    }
    let arm = (!matches!(dispatch, Dispatch::Press)).then(|| deadline(raw, clock.get()).unwrap().0);
    if matches!(dispatch, Dispatch::RetiredWake) {
        lend_fixture_clock(&mut session, &clock);
    }
    unsafe {
        let shown = exact_clock_shown_shown_identity(raw);
        assert!(!shown.is_null());
        clock.set(8.);
        let target = Target::new(h.revision, node, generation);
        let accepted = (0..presses)
            .all(|_| exact_clock_shown_press(raw, &target, shown, &mut queued) && queued);
        captured::exact_shown_identity_release(shown.cast());
        assert!(accepted, "every shown press must queue");
    }
    assert_eq!(session.engine().unwrap().turns(0).len(), before);
    clock.set(10.);
    let accepted = unsafe {
        match arm {
            Some(arm) => {
                assert_eq!(arm.time.at_ms, 5.);
                fire(raw, &arm, clock.get(), &mut ran)
            }
            None => exact_clock_shown_run_shown(raw, &mut ran),
        }
    };
    if abort {
        assert!(!accepted && ran, "the captured press must abort");
        assert_eq!(
            session.error_output(),
            b"turn CommitRefused; inspect the engine record"
        );
        assert!(unsafe { exact_clock_shown_run_shown(raw, &mut ran) });
        assert!(!ran, "the aborted drain must not leave a queued wake");
    } else {
        assert!(
            accepted && ran,
            "{}",
            String::from_utf8_lossy(session.error_output())
        );
    }
    let recorded = |turns: Vec<Turn>| {
        turns[before..]
            .iter()
            .map(|turn| match &turn.cause {
                Cause::ClockFired(firing) => {
                    assert_eq!(turn.verdict, Verdict::Accepted, "{turn:?}");
                    RecordedInput::Timer(
                        firing
                            .step
                            .expect("the wake records its step")
                            .scheduled_ms
                            .expect("the wake records its scheduled time"),
                    )
                }
                Cause::Event(Event::Shown { input, .. }) if **input == (Event::Press { node }) => {
                    if abort {
                        assert_eq!(turn.verdict, Verdict::CommitRefused);
                        assert!(turn.writes.is_empty());
                    } else {
                        assert_eq!(turn.verdict, Verdict::Accepted, "{turn:?}");
                    }
                    RecordedInput::Press(turn.arrival.unwrap().ms())
                }
                other => panic!("unexpected recorded cause {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    let first = recorded(session.engine().unwrap().turns(0));
    let next = deadline(raw, clock.get()).map(|(arm, _)| arm);
    if !matches!(dispatch, Dispatch::Wake) {
        return (first, next.map(|arm| arm.time.at_ms));
    }
    let mut expected = vec![RecordedInput::Timer(5.)];
    expected.extend((0..presses).map(|_| RecordedInput::Press(8.)));
    assert_eq!(
        first, expected,
        "the first wake runs the earlier timer and presses only"
    );
    let next =
        next.expect("the captured deadline export must report the second arm after the first wake");
    assert_eq!(next.time.at_ms, 9.);
    assert!(
        next.time.at_ms <= clock.get(),
        "the second arm is already due"
    );
    ran = false;
    assert!(unsafe { fire(raw, &next, clock.get(), &mut ran) } && ran);
    (
        recorded(session.engine().unwrap().turns(0)),
        deadline(raw, clock.get()).map(|(arm, _)| arm.time.at_ms),
    )
}

#[test]
fn the_captured_wake_orders_timers_around_the_posted_press() {
    use RecordedInput::*;
    for presses in [1, 16] {
        let start = std::time::Instant::now();
        let mut expected = vec![Timer(5.)];
        expected.extend((0..presses).map(|_| Press(8.)));
        expected.push(Timer(9.));
        let observed = captured_order(Dispatch::Wake, presses);
        assert_eq!(
            observed,
            (expected, None),
            "the second wake must run the later timer and leave no deadline"
        );
        eprintln!("{presses} presses: {observed:?} in {:?}", start.elapsed());
    }
}

#[test]
fn the_captured_press_runs_earlier_due_work_without_a_wake() {
    use RecordedInput::*;
    assert_eq!(
        captured_order(Dispatch::Press, 1),
        (vec![Timer(5.), Press(8.)], Some(9.)),
        "the press runs earlier work and leaves later work to the wake"
    );
}

#[test]
fn a_retired_wake_does_not_acquire_the_later_timer() {
    use RecordedInput::*;
    assert_eq!(
        captured_order(Dispatch::RetiredWake, 1),
        (vec![Timer(5.), Press(8.)], Some(9.)),
        "a retired arm must leave the later timer to a fresh wake"
    );
}

#[test]
fn a_press_aborted_in_the_wake_drain_leaves_no_queued_wake() {
    use RecordedInput::*;
    assert_eq!(
        captured_order(Dispatch::AbortedWake, 1),
        (vec![Timer(5.), Press(8.)], Some(9.)),
        "a refused drain must leave the later timer to a new wake"
    );
}

#[test]
fn the_wake_exports_refuse_early_and_ask_once() {
    let (raw, clock) = list();
    assert_eq!(
        deadline(raw, clock.get()),
        None,
        "an idle list arms nothing"
    );
    assert_eq!(typed(raw, "a"), ["https://list.example/rows/1"]);
    clock.set(10_100.0);
    assert!(typed(raw, "ab").is_empty());
    let (arm, leeway) = deadline(raw, clock.get()).unwrap();
    assert_eq!((arm.time.at_ms, leeway), (10_400., 30.));
    let mut ran = true;
    assert!(!unsafe { fire(raw, &arm, 10_399., &mut ran) });
    assert!(!ran, "an early reading records no turn");
    assert_eq!(deadline(raw, clock.get()), Some((arm, leeway)));

    clock.set(10_412.);
    assert!(unsafe { fire(raw, &arm, clock.get(), &mut ran) });
    assert!(ran);
    let session = unsafe { &mut *raw.cast::<SelectedSession>() };
    assert_eq!(
        session
            .engine()
            .unwrap()
            .take_work()
            .into_iter()
            .map(|work| work.url)
            .collect::<Vec<_>>(),
        ["https://list.example/search/ab"],
    );
    assert_eq!(deadline(raw, clock.get()), None);
    assert!(unsafe { fire(raw, &arm, clock.get(), &mut ran) });
    assert!(!ran, "the released arm cannot fire again");
    unsafe { exact_session_free(raw) };
}

#[test]
fn the_leeway_is_a_tenth_of_the_wait_or_the_declared_tolerance() {
    let d = |at_ms, tolerance_ms| {
        Some(Deadline {
            at_ms,
            now_ms: 0.0,
            tolerance_ms,
        })
    };
    assert_eq!(arm(d(1_300.0, 0.0), 1_000.0), Some((1_300.0, 30.0)));
    assert_eq!(arm(d(1_300.0, 50.0), 1_000.0), Some((1_300.0, 50.0)));
    assert_eq!(
        arm(d(900.0, 0.0), 1_000.0),
        Some((900.0, 0.0)),
        "a past deadline wakes now"
    );
    assert_eq!(arm(None, 1_000.0), None);
}

#[test]
#[cfg(exact_native)]
fn a_field_with_both_readers_observes_input_then_change() {
    let plan = contract::compile(
        r#"component App
  state during = ""
  state after = ""
  state edits = 0
  state changes = 0
  action edit(value: string)
    during = value
    edits = edits + 1
  action finish(value: string)
    after = value
    changes = changes + 1
  view
    input input=edit change=finish testId="field" aria-label="Field"
"#,
    )
    .unwrap()
    .encode();
    let mut engine = E::from_plan_inputs::<false>(
        &plan,
        3,
        Box::new(Measured),
        exact_engine_interim::DEFAULT_VIEWPORT,
        Interim::required_links(&plan).unwrap(),
    )
    .unwrap();
    engine.install_field_policy();
    engine.open("/").unwrap();
    let revision = engine.take_revision().unwrap().unwrap();
    let h = revision.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "field".into(),
    }) else {
        panic!("the field was not shown");
    };
    let generation = revision
        .nodes
        .iter()
        .find(|n| n.node == node)
        .unwrap()
        .generation;
    let shown = engine.shown_identity();
    let slots = [
        "during".into(),
        "after".into(),
        "edits".into(),
        "changes".into(),
    ];
    assert_eq!(
        engine.post_shown(
            shown,
            h.revision,
            generation,
            Event::Text {
                node,
                text: "B".into(),
            },
        ),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.state(&slots).unwrap(), ["\"B\"", "\"\"", "1", "0"]);
    let mut record = Observation::new(
        h.session,
        h.revision,
        h.generation,
        node,
        generation,
        0,
        exact_scene::Observed::Value as u32,
        exact_scene::Phase::Completed as u32,
    );
    record.value_count = 1;
    assert_eq!(
        engine.post(Event::Observed {
            record,
            value: b"B".to_vec(),
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert_eq!(engine.state(&slots).unwrap(), ["\"B\"", "\"B\"", "1", "1"]);
}

#[cfg(exact_native)]
fn secure_field_session() -> (SelectedSession, ShownIdentity, exact_scene::Target) {
    field_session_with_reader(Some(true), "password")
}

#[cfg(exact_native)]
fn field_session_with_reader(
    key: Option<bool>,
    field_type: &str,
) -> (SelectedSession, ShownIdentity, exact_scene::Target) {
    let reader = match key {
        Some(true) => "key=save",
        Some(false) => "hover=show",
        None => "",
    };
    let plan = contract::compile(&format!(
        r#"component App
  state saved = ""
  action save(value: string)
    saved = value
  action show(entered: bool)
    saved = "hover"
  view
    input type="{field_type}" {reader} input=save testId="field" aria-label="Field"
"#,
    ))
    .unwrap()
    .encode();
    let links = Interim::required_links(&plan).unwrap();
    let mut engine = E::from_plan_inputs::<false>(
        &plan,
        3,
        Box::new(Measured),
        Viewport {
            width: 390.,
            height: 700.,
            font: 17.,
        },
        links,
    )
    .unwrap();
    engine.install_field_policy();
    match key {
        Some(true) => engine.install_key_receiver(),
        Some(false) => engine.install_hover_receiver(),
        None => {}
    }
    let mut session = Session::prepared::<true>(engine).unwrap();
    let revision = session.take().unwrap();
    let mut shown = exact_scene::Snapshot::default();
    shown.apply(&revision).unwrap();
    let engine = session.engine().unwrap();
    let header = revision.header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            header.session,
            header.revision,
            header.generation
        )),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "field".into(),
    }) else {
        panic!("secure field was not mounted");
    };
    let target = exact_scene::Target::new(
        header.revision,
        node,
        shown.item(node).unwrap().node.generation,
    );
    let identity = engine.engine.shown_identity();
    (session, identity, target)
}

#[cfg(exact_native)]
fn post_key(
    session: &mut SelectedSession,
    identity: &ShownIdentity,
    target: &exact_scene::Target,
    key: &[u8],
) -> (bool, bool) {
    let mut queued = false;
    let accepted = unsafe {
        captured::both::exact_session_native(
            (session as *mut SelectedSession).cast(),
            target,
            identity,
            exact_scene::NativeEvent::Key as u32,
            0,
            key.as_ptr(),
            key.len(),
            &mut queued,
        )
    };
    (accepted, queued)
}

#[test]
#[cfg(exact_native)]
fn oversized_key_is_refused_without_disclosing_it_in_diagnostics() {
    let (mut session, shown, target) = secure_field_session();
    let key = "é".repeat(128);
    let oversized = format!("{key}x");
    assert_eq!(
        post_key(&mut session, &shown, &target, oversized.as_bytes()),
        (false, false)
    );
    let diagnostic = std::str::from_utf8(session.error_output()).unwrap();
    assert!(diagnostic.contains("256"));
    assert!(!diagnostic.contains(&key));
    assert_eq!(session.engine().unwrap().run(), Verdict::Idle);
    assert_eq!(
        post_key(&mut session, &shown, &target, key.as_bytes()),
        (true, true)
    );
    assert!(session.run());
    assert_eq!(session.engine().unwrap().turns(0).len(), 2);
}

#[test]
#[cfg(exact_native)]
fn oversized_native_key_is_refused_with_no_key_receiver() {
    for reader in [Some(false), None] {
        let (mut session, shown, target) = field_session_with_reader(reader, "password");
        for oversized in [[b'A'; 257], [0xff; 257]] {
            assert_eq!(
                post_key(&mut session, &shown, &target, &oversized),
                (false, false)
            );
            let diagnostic = std::str::from_utf8(session.error_output()).unwrap();
            assert!(diagnostic.contains("256"), "{diagnostic}");
            assert_eq!(session.engine().unwrap().run(), Verdict::Idle);
            assert_eq!(session.engine().unwrap().turns(0).len(), 1);
        }
        let engine = session.engine().unwrap();
        let input = Event::Native {
            target,
            kind: exact_scene::NativeEvent::Key,
            request: 0,
            value: "A".repeat(257),
        };
        assert_eq!(
            engine
                .engine
                .post_shown(shown, target.revision, target.generation, input),
            Verdict::AppRefused
        );
        assert_eq!(engine.run(), Verdict::Idle);
    }
}

#[test]
#[cfg(exact_native)]
fn secure_key_payload_is_absent_from_session_recorder_json() {
    let (mut session, shown, target) = secure_field_session();
    let key = "private-chord";
    assert_eq!(
        post_key(&mut session, &shown, &target, key.as_bytes()),
        (true, true)
    );
    let turn = assert_private_turn(&mut session, key);
    assert_eq!(turn["cause"]["Event"]["Native"]["kind"], "Key");
    assert_eq!(turn["cause"]["Event"]["Native"]["value"], "");
}

#[test]
#[cfg(exact_native)]
fn secure_text_payload_is_absent_from_session_recorder_json() {
    let (mut session, shown, target) = secure_field_session();
    let text = "private-edit";
    let mut queued = false;
    assert!(unsafe {
        captured::both::text(
            (&mut session as *mut SelectedSession).cast(),
            &target,
            &shown,
            text.as_ptr(),
            text.len(),
            &mut queued,
        )
    });
    assert!(queued);
    let turn = assert_private_turn(&mut session, text);
    assert_eq!(
        turn["cause"]["Event"]["Shown"]["input"]["Text"]["node"],
        target.node
    );
    assert_eq!(turn["cause"]["Event"]["Shown"]["input"]["Text"]["text"], "");
}

#[test]
#[cfg(exact_native)]
fn captured_text_uses_the_supplied_privacy_of_a_revealed_editor() {
    const SAMPLE: &str = "delayed-edit-7c9f";
    for private in [false, true] {
        let (mut session, shown, target) = field_session_with_reader(None, "text");
        let mut queued = false;
        assert!(unsafe {
            captured::exact_clock_shown_text_with_capture(
                (&mut session as *mut SelectedSession).cast(),
                &target,
                &shown,
                SAMPLE.as_ptr(),
                SAMPLE.len(),
                private,
                &mut queued,
            )
        });
        assert!(queued && session.run());
        let record = session
            .drive(&serde_json::json!({ "inspect": true }))
            .unwrap();
        let turns = record["turns"].as_array().unwrap();
        let [_, turn] = turns.as_slice() else {
            panic!("a captured value must produce one edit turn");
        };
        assert_eq!(turn["verdict"], "Accepted");
        assert_eq!(turn["writes"][0]["slot"], "saved");
        assert_eq!(
            turn["cause"].to_string().contains(SAMPLE),
            !private,
            "cause"
        );
        assert_eq!(
            turn["writes"].to_string().contains(SAMPLE),
            !private,
            "writes"
        );
        assert_eq!(
            session
                .engine()
                .unwrap()
                .engine
                .state(&["saved".into()])
                .unwrap(),
            [format!("{SAMPLE:?}")]
        );
    }
}

#[cfg(exact_native)]
fn assert_private_turn(session: &mut SelectedSession, payload: &str) -> serde_json::Value {
    assert!(session.run());
    let record = session
        .drive(&serde_json::json!({ "inspect": true }))
        .unwrap();
    let turn = &record["turns"][1];
    assert_eq!(turn["verdict"], "Accepted");
    assert_eq!(turn["writes"][0]["slot"], "saved");
    assert!(
        !turn["writes"].to_string().contains(payload),
        "the write exposes secure input"
    );
    assert!(
        !record.to_string().contains(payload),
        "the recorder exposes secure input"
    );
    turn.clone()
}

#[cfg(exact_native)]
fn scroll_session(
    dialogs: bool,
    rows: u32,
) -> (SelectedSession, Acknowledgement, exact_scene::Target) {
    let source = include_str!("scroll_generation.contract");
    let command = r#"showModal("details")"#;
    assert_eq!(source.matches(command).count(), 1);
    let source = if dialogs {
        source.to_owned()
    } else {
        source.replacen(command, "edges = edges", 1)
    };
    let range = "range(12)";
    assert_eq!(source.matches(range).count(), 1);
    let source = source.replacen(range, &format!("range({rows})"), 1);
    let plan = contract::compile(&source).unwrap().encode();
    let mut engine = E::from_plan_inputs::<true>(
        &plan,
        3,
        Box::new(Measured),
        exact_engine_interim::DEFAULT_VIEWPORT,
        Interim::required_links(&plan).unwrap(),
    )
    .unwrap();
    assert_eq!(engine.select_dialog_commands().unwrap(), dialogs);
    let mut session = Session::prepared::<true>(engine).unwrap();
    let revision = session.take().unwrap();
    let h = revision.header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    acknowledge_scroll(&mut session, ack, dialogs);
    let Ok(Answered::Node(Some(id))) = session.engine().unwrap().sync(Question::Find {
        test_id: "list".into(),
    }) else {
        panic!("list was not shown");
    };
    let list = revision.nodes.iter().find(|node| node.node == id).unwrap();
    let target = exact_scene::Target::new(h.revision, id, list.generation);
    (session, ack, target)
}

#[cfg(exact_native)]
fn acknowledge_scroll(session: &mut SelectedSession, ack: Acknowledgement, dialogs: bool) {
    let engine = session.engine().unwrap();
    if dialogs {
        assert!(engine.engine.acknowledge_dialogs(ack).unwrap().is_empty());
    } else {
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    }
}

#[cfg(exact_native)]
fn report_scroll(
    session: &mut SelectedSession,
    ack: Acknowledgement,
    target: &exact_scene::Target,
    offset: f64,
) -> bool {
    unsafe {
        captured::both::scrolled(
            (session as *mut SelectedSession).cast(),
            ack.session,
            ack.generation,
            target,
            offset,
        )
    }
}

#[cfg(exact_native)]
fn one_scroll_turn(turns: &[Turn]) -> Result<&Turn, usize> {
    match turns {
        [turn] => Ok(turn),
        _ => Err(turns.len()),
    }
}

#[cfg(exact_native)]
fn list_scroll(dialogs: bool) {
    for rows in [12, 96] {
        let (mut session, ack, target) = scroll_session(dialogs, rows);
        assert_eq!(ack.generation == 1, !dialogs);
        let engine = session.engine().unwrap();
        assert_eq!(engine.engine.state(&["edges".into()]).unwrap(), ["0"]);
        let before = engine.turns(0).len();
        let start = std::time::Instant::now();
        assert!(
            report_scroll(&mut session, ack, &target, f64::from(48 * rows - 240)),
            "{}",
            String::from_utf8_lossy(session.error_output())
        );
        let elapsed = start.elapsed();
        let engine = session.engine().unwrap();
        let turns = engine.turns(0);
        let turn = one_scroll_turn(&turns[before..])
            .unwrap_or_else(|count| panic!("one scroll report ran {count} turns, expected one"));
        assert_eq!(turn.verdict, Verdict::Accepted);
        assert!(matches!(
            turn.cause,
            Cause::Event(Event::Observed { record, .. })
                if (record.generation, record.revision, record.node, record.node_generation)
                    == (ack.generation, target.revision, target.node, target.generation)
        ));
        assert_eq!(engine.engine.state(&["edges".into()]).unwrap(), ["1"]);
        assert!(
            session.take().is_some(),
            "the end action publishes its result"
        );
        assert!(
            session.take().is_none(),
            "one report has one result to publish"
        );
        eprintln!(
            "dialogs={dialogs}, {rows} rows: one report, one turn, one revision, {elapsed:?}"
        );
    }
}

#[test]
#[cfg(exact_native)]
fn list_scroll_without_dialog_commands_reaches_the_end() {
    list_scroll(false);
}

#[test]
#[cfg(exact_native)]
fn list_scroll_with_dialog_commands_reaches_the_end() {
    list_scroll(true);
}

#[test]
#[cfg(exact_native)]
fn list_scroll_work_bound_refuses_duplicate_delivery() {
    for rows in [12, 96] {
        let (mut session, stamp, target) = scroll_session(true, rows);
        let before = session.engine().unwrap().turns(0).len();
        let offset = f64::from(48 * rows - 240);
        let started = std::time::Instant::now();
        assert!(report_scroll(&mut session, stamp, &target, offset));
        assert!(report_scroll(&mut session, stamp, &target, offset));
        let turns = session.engine().unwrap().turns(0);
        assert!(matches!(one_scroll_turn(&turns[before..]), Err(2)));
        eprintln!(
            "{rows} rows: duplicate delivery exceeded the one-turn bound in {:?}",
            started.elapsed()
        );
    }
}

#[test]
#[cfg(exact_native)]
fn list_scroll_from_a_replaced_publication_is_refused() {
    let (first, old, target) = scroll_session(true, 12);
    drop(first);
    let (mut session, current, replacement) = scroll_session(true, 12);
    assert_eq!(old.session, current.session);
    assert_ne!(old.generation, current.generation);
    assert_eq!(
        target, replacement,
        "only the publication generation changed"
    );
    assert!(!report_scroll(&mut session, old, &target, 336.));
    assert_eq!(
        session.error_output(),
        b"turn StaleGeneration; inspect the engine record"
    );
    let engine = session.engine().unwrap();
    let turns = engine.turns(0);
    let turn = turns.last().unwrap();
    assert_eq!(turn.verdict, Verdict::StaleGeneration);
    assert!(turn.writes.is_empty());
    assert_eq!(engine.engine.state(&["edges".into()]).unwrap(), ["0"]);
    assert!(session.take().is_none());
    assert!(report_scroll(&mut session, current, &replacement, 336.));
    assert_eq!(
        session
            .engine()
            .unwrap()
            .engine
            .state(&["edges".into()])
            .unwrap(),
        ["1"]
    );
}

#[path = "suspension_carrier_tests.rs"]
mod suspension_carrier;

#[path = "suspension_wake_tests.rs"]
mod suspension_wake;
