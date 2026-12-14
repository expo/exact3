use super::*;

const COUNTER: &str = "component Counter
  state count = 0
  action increment
    count = count + 1
  view
    button press=increment testId=\"press\"
      text \"Press\"
";

fn press_target(session: &mut SelectedSession, revision: &exact_scene::Revision) -> Target {
    let Ok(Answered::Node(Some(node))) = session.engine().unwrap().sync(Question::Find {
        test_id: "press".into(),
    }) else {
        panic!("press target is mounted");
    };
    let press = revision
        .nodes
        .iter()
        .find(|item| item.node == node)
        .unwrap();
    Target::new(revision.header.revision, press.node, press.generation)
}

fn press(raw: *mut c_void, shown: &ShownIdentity, target: &Target) {
    let mut queued = false;
    assert!(
        unsafe {
            exact_clock_shown_press(
                raw,
                target,
                (shown as *const ShownIdentity).cast(),
                &mut queued,
            )
        } && queued
    );
}

fn run_press(raw: *mut c_void) {
    let mut ran = false;
    assert!(unsafe { captured::both::run_shown(raw, &mut ran) } && ran);
}

fn mounted_press(source: &str) -> (SelectedSession, Target) {
    let plan = contract::compile(source).unwrap().encode();
    let engine = exact_apple_session::core_engine(
        &plan,
        3,
        Box::new(Measured),
        Viewport {
            width: 390.,
            height: 700.,
            font: 17.,
        },
    )
    .unwrap();
    let mut session = Session::prepared::<true>(engine).unwrap();
    let revision = session.take().unwrap();
    let h = revision.header;
    let raw = (&mut session as *mut SelectedSession).cast();
    assert!(unsafe {
        exact_session_acknowledge(
            raw,
            &Acknowledgement::new(h.session, h.revision, h.generation),
        )
    });
    let target = press_target(&mut session, &revision);
    (session, target)
}

// Exercise the same exports as the captured host, including catalogue builds.
fn commands(session: &mut SelectedSession, ack: Option<Acknowledgement>) -> Vec<(u32, u32)> {
    use captured::both::{
        exact_session_acknowledge_host_commands, exact_session_take_host_commands,
    };
    unsafe extern "C" fn receive(ctx: *mut c_void, kind: u32, arg: u32) {
        (*ctx.cast::<Vec<(u32, u32)>>()).push((kind, arg));
    }
    let raw = (session as *mut SelectedSession).cast();
    let mut received = Vec::new();
    let ctx = (&mut received as *mut Vec<(u32, u32)>).cast();
    let count = unsafe {
        match ack {
            Some(shown) => exact_session_acknowledge_host_commands(raw, &shown, ctx, Some(receive)),
            None => exact_session_take_host_commands(raw, ctx, Some(receive)),
        }
    };
    assert_eq!(count as usize, received.len());
    received
}

#[test]
fn command_only_editor_press_requests_a_take_without_a_scene_change() {
    let (mut session, target) = mounted_press(
        r#"component App
  action edit
    focus("search")
    blur()
  view
    column
      input id="search" testId="editor" aria-label="Search"
      button press=edit testId="press"
        text "Edit"
"#,
    );
    let raw = (&mut session as *mut SelectedSession).cast();
    let loaded = session.engine().unwrap();
    let Answered::Node(Some(editor)) = loaded
        .sync(Question::Find {
            test_id: "editor".into(),
        })
        .unwrap()
    else {
        panic!("editor is mounted")
    };
    let shown = loaded.engine.shown_identity();
    press(raw, &shown, &target);
    run_press(raw);
    assert!(session.take().is_none());
    assert_eq!(commands(&mut session, None), [(2, editor), (3, 0)]);
    assert!(commands(&mut session, None).is_empty());
}

fn mount_editor() -> (SelectedSession, Acknowledgement) {
    let (mut session, target) = mounted_press(
        r#"component App
  state editing = false
  action edit
    editing = true
    focus("search")
  view
    column
      button press=edit testId="press"
        text "Edit"
      if editing
        input id="search" testId="editor" aria-label="Search"
"#,
    );
    let shown = session.engine().unwrap().engine.shown_identity();
    let raw = (&mut session as *mut SelectedSession).cast();
    press(raw, &shown, &target);
    run_press(raw);
    let h = session.take().unwrap().header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    (session, ack)
}

#[test]
fn refused_editor_revision_discards_focus() {
    let (mut session, ack) = mount_editor();
    let raw = (&mut session as *mut SelectedSession).cast();
    assert!(unsafe { captured::both::exact_session_refuse(raw, &ack) });
    let engine = &mut session.engine().unwrap().engine;
    assert!(engine.take_host_commands().is_empty());
    assert!(engine.take_acknowledged_host_commands(ack).is_empty());
}

#[test]
fn mounted_editor_focus_waits_for_the_matching_acknowledgement() {
    let (mut session, ack) = mount_editor();
    let stale = Acknowledgement::new(ack.session, ack.revision - 1, ack.generation);
    let raw = (&mut session as *mut SelectedSession).cast();
    assert!(unsafe { exact_session_acknowledge(raw, &ack) });
    let loaded = session.engine().unwrap();
    let Answered::Node(Some(editor)) = loaded
        .sync(Question::Find {
            test_id: "editor".into(),
        })
        .unwrap()
    else {
        panic!("new editor is mounted")
    };
    assert!(commands(&mut session, None).is_empty());
    assert!(commands(&mut session, Some(stale)).is_empty());
    assert_eq!(commands(&mut session, Some(ack)), [(2, editor)]);
    assert!(commands(&mut session, Some(ack)).is_empty());
}

fn check_captured_retention(steps: u64, expected: u64, prepare: impl FnOnce(&mut SelectedSession)) {
    let (mut session, target) = mounted_press(COUNTER);
    let raw = (&mut session as *mut SelectedSession).cast();
    let engine = &mut session.engine().unwrap().engine;
    let shown = engine.shown_identity();
    let first = engine.call_turns(0).next().unwrap().index;
    let start = engine.next_turn_index();
    assert_eq!(start, first + 1);
    prepare(&mut session);
    let clock = std::time::Instant::now();
    for _ in 0..steps {
        press(raw, &shown, &target);
        run_press(raw);
    }
    let engine = &session.engine().unwrap().engine;
    let retained: Vec<_> = engine.call_turns(0).map(|turn| turn.index).collect();
    eprintln!(
        "captured {steps} presses: {} records in {:?}",
        retained.len(),
        clock.elapsed()
    );
    assert_eq!(engine.next_turn_index(), start + steps);
    assert_eq!(retained.len() as u64, expected, "turn record retention");
    assert_eq!(retained[0], start + steps - expected);
    assert_eq!(engine.turns(0)[0].index, retained[0]);
}

fn keep_turn_records(session: &mut SelectedSession) {
    unsafe { captured::both::exact_session_keep_turns((session as *mut SelectedSession).cast()) };
}

#[test]
fn captured_session_forgets_finished_turns() {
    for steps in [1_000, 100] {
        check_captured_retention(steps, 1, |_| {});
    }
}

#[test]
fn captured_session_keeps_turns_when_requested() {
    for steps in [100, 1_000] {
        check_captured_retention(steps, steps + 1, keep_turn_records);
    }
}

#[test]
#[should_panic(expected = "turn record retention")]
fn keeping_without_a_reader_exceeds_the_captured_session_bound() {
    check_captured_retention(100, 1, keep_turn_records);
}

#[test]
#[should_panic(expected = "turn record retention")]
fn forgetting_with_a_reader_loses_captured_session_history() {
    check_captured_retention(100, 101, |_| {});
}

#[test]
fn captured_session_forgets_through_inspection_and_fixtures() {
    for steps in [12, 100] {
        check_captured_retention(steps, 1, |session| {
            assert_eq!(
                session
                    .drive(&serde_json::json!({ "inspect": true }))
                    .unwrap()["turns"][0]["index"],
                0
            );
        });
        check_captured_retention(steps, 1, |session| {
            let fixtures = b"[]";
            assert!(unsafe { session.install_fixtures(fixtures.as_ptr(), fixtures.len()) });
        });
    }
}

#[cfg(exact_native)]
fn field_and_press(
    refuse_commit: bool,
) -> (
    SelectedSession,
    ShownIdentity,
    Target,
    Target,
    Acknowledgement,
) {
    let view = "  view\n";
    assert_eq!(BOTH_READERS.matches(view).count(), 1);
    let mut source =
        BOTH_READERS.replacen(view, "  action press\n    edits = edits + 1\n  view\n", 1)
            + "      button press=press testId=\"press\"\n        text \"Press\"\n";
    if refuse_commit {
        let increment = "changes = changes + 1";
        assert_eq!(source.matches(increment).count(), 1);
        source = source.replacen(increment, "changes = 1 / (changes - changes)", 1);
    }
    let (mut session, shown, field, ack) = field_reader_plan(&source, None);
    let engine = session.engine().unwrap();
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "press".into(),
    }) else {
        panic!("press target is mounted");
    };
    let target = Target::new(ack.revision, node, field.generation);
    (session, shown, field, target, ack)
}

#[cfg(exact_native)]
fn queue_completion(
    raw: *mut c_void,
    shown: &ShownIdentity,
    field: &Target,
    ack: Acknowledgement,
) -> usize {
    let mut queued = false;
    let mut cursor = 0;
    let text = b"settled";
    assert!(
        unsafe {
            captured::exact_clock_shown_field_completed_with_cursor(
                raw,
                field,
                shown,
                ack.generation,
                1,
                0,
                text.as_ptr(),
                text.len(),
                false,
                &mut queued,
                &mut cursor,
            )
        } && queued
    );
    cursor
}

#[test]
#[cfg(exact_native)]
fn a_field_completion_keeps_its_turn_until_the_verdict_is_read() {
    for presses in [6, 50] {
        check_completion_read(presses, false);
    }
}

#[test]
#[cfg(exact_native)]
#[should_panic(expected = "the completion record must still be readable")]
fn forgetting_while_reading_loses_the_field_verdict() {
    check_completion_read(50, true);
}

#[cfg(exact_native)]
fn check_completion_read(presses: u64, forget_while_reading: bool) {
    let (mut session, shown, field, target, ack) = field_and_press(false);
    let raw = (&mut session as *mut SelectedSession).cast();
    let mut cursor = queue_completion(raw, &shown, &field, ack);
    let start = cursor as u64;
    if forget_while_reading {
        session.finish_reading_turns();
    }
    // Park the queued completion with its captured identity while other input runs.
    let completion = session.engine().unwrap().engine.take_posted().unwrap();
    assert_eq!(completion.len(), 1);
    let clock = std::time::Instant::now();
    for _ in 0..presses {
        press(raw, &shown, &target);
        run_press(raw);
    }
    assert!(session
        .engine()
        .unwrap()
        .engine
        .restore_posted(completion)
        .is_ok());
    run_press(raw);
    press(raw, &shown, &target);
    run_press(raw);
    let mut accepted = false;
    assert!(
        unsafe { captured::exact_clock_shown_field_verdict(raw, 1, &mut cursor, &mut accepted) },
        "the completion record must still be readable"
    );
    assert!(accepted);
    assert_eq!(cursor as u64, start + presses + 1);
    assert_eq!(field_slots(&mut session)[1], r#""settled""#);
    press(raw, &shown, &target);
    run_press(raw);
    assert_eq!(session.engine().unwrap().engine.call_turns(0).count(), 1);
    eprintln!(
        "{} turns before the completion verdict and one after in {:?}",
        presses + 2,
        clock.elapsed()
    );
}

#[test]
#[cfg(exact_native)]
fn a_refused_acknowledgement_ends_the_completion_read() {
    for presses in [12, 100] {
        check_refused_acknowledgement(presses, false);
    }
}

#[test]
#[cfg(exact_native)]
#[should_panic(expected = "a refused acknowledgement must end the read")]
fn reading_after_a_refused_acknowledgement_retains_finished_turns() {
    check_refused_acknowledgement(100, true);
}

#[cfg(exact_native)]
fn check_refused_acknowledgement(presses: usize, keep_reading: bool) {
    let (mut session, shown, field, target, ack) = field_and_press(false);
    let raw = (&mut session as *mut SelectedSession).cast();
    queue_completion(raw, &shown, &field, ack);
    let wrong = Acknowledgement::new(ack.session.wrapping_add(1), ack.revision, ack.generation);
    assert!(!unsafe { exact_session_acknowledge(raw, &wrong) });
    if keep_reading {
        session.read_turns();
    }
    let clock = std::time::Instant::now();
    run_press(raw);
    for _ in 0..presses {
        press(raw, &shown, &target);
        run_press(raw);
    }
    let count = session.engine().unwrap().engine.call_turns(0).count();
    eprintln!(
        "refused acknowledgement and {} turns: {count} records in {:?}",
        presses + 1,
        clock.elapsed()
    );
    assert_eq!(count, 1, "a refused acknowledgement must end the read");
}

#[test]
#[cfg(exact_native)]
fn a_field_completion_reports_an_aborted_commit_and_ends_the_read() {
    let (mut session, shown, field, target, ack) = field_and_press(true);
    let raw = (&mut session as *mut SelectedSession).cast();
    let mut cursor = queue_completion(raw, &shown, &field, ack);
    let mut ran = false;
    assert!(!unsafe { captured::both::run_shown(raw, &mut ran) } && ran);
    assert_eq!(
        session.error_output(),
        b"turn CommitRefused; inspect the engine record"
    );
    let mut accepted = true;
    assert!(unsafe {
        captured::exact_clock_shown_field_verdict(raw, 1, &mut cursor, &mut accepted)
    });
    assert!(!accepted);
    assert_eq!(field_slots(&mut session)[1], r#""""#);
    press(raw, &shown, &target);
    run_press(raw);
    assert_eq!(session.engine().unwrap().engine.call_turns(0).count(), 1);
}

#[test]
#[cfg(exact_native)]
fn keeping_survives_a_field_verdict_and_a_refused_acknowledgement() {
    let (mut session, shown, field, target, ack) = field_and_press(false);
    let raw = (&mut session as *mut SelectedSession).cast();
    unsafe { captured::both::exact_session_keep_turns(raw) };
    let first = session.engine().unwrap().engine.next_turn_index();
    let mut cursor = queue_completion(raw, &shown, &field, ack);
    run_press(raw);
    let mut accepted = false;
    assert!(unsafe {
        captured::exact_clock_shown_field_verdict(raw, 1, &mut cursor, &mut accepted)
    });
    assert!(accepted);
    queue_completion(raw, &shown, &field, ack);
    let wrong = Acknowledgement::new(ack.session, ack.revision.wrapping_add(1), ack.generation);
    assert!(!unsafe { exact_session_acknowledge(raw, &wrong) });
    run_press(raw);
    press(raw, &shown, &target);
    run_press(raw);
    let turns = session.engine().unwrap().turns(0);
    assert_eq!(turns.len() as u64, first + 3);
    assert_eq!(turns[0].index, 0);
}
