#[path = "support/findings.rs"]
mod support;

use exact_explore_engine::Harness;
use exact_explore_engine::Prepared;
use exact_model::{
    Answer, Command, Completion, DoorSubject, PressMode, Schedule, Verdict, fixtures::Fixture,
};
use support::{check, findings, verdict_pair};

#[test]
fn finding_kind_does_not_authorize_an_unrelated_schedule() {
    let row = findings()
        .into_iter()
        .find(|row| row.name == "timer-drop-uses-owner-refusal")
        .unwrap();
    let app = row.fixtures[0];
    let kind = row.difference.as_deref().unwrap();
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let recorded = |commands: &[Command]| {
        let pair = verdict_pair(&harness, app, PressMode::Synchronous, commands);
        row.records_failure(app, kind, commands, pair.as_deref())
    };
    let original = row.commands(app, &row.schedule);
    let mut extension = original.clone();
    extension.insert(extension.len() - 1, Command::Delay);
    assert!(recorded(&original) && recorded(&extension));
    let mut unrelated = extension;
    unrelated.retain(|step| *step != Command::Drop(1));
    // The same kind and final input, without the cancellation: another cell.
    assert!(!recorded(&unrelated));
    let mut later = original.clone();
    later.push(Command::Drain);
    assert!(!recorded(&later));
}

#[test]
fn cold_boot_pins_kept_slots_and_missing_recovery_attempts() {
    let mut checked = 0;
    for row in support::contracts()
        .into_iter()
        .filter(|row| row.law.as_deref() == Some("DurableOnceOrUnknown"))
    {
        for &app in &row.fixtures {
            let runner = Prepared::compile(app).unwrap();
            let harness = Harness::new(&runner).unwrap();
            let schedule = |tail| Schedule {
                scenario: app as u16,
                seed: 0,
                commands: row.commands(app, tail),
            };
            let case = schedule(&row.schedule);
            let law = check(&harness, &case)
                .unwrap()
                .expect("recorded recovery failure");
            assert_eq!(
                Some(format!("{:?}", law.law).as_str()),
                row.law.as_deref(),
                "{}",
                row.name
            );
            if let Some(kind) = &row.difference {
                let report = harness.compare(&runner, &case);
                assert!(
                    report.differences.iter().any(|diff| diff.kind == *kind),
                    "{report:?}"
                );
            }
            assert_eq!(
                check(&harness, &schedule(&row.control)).unwrap(),
                None,
                "{}",
                row.name
            );
            cold_restore(&row.name, app, &harness, &case.commands)
                .unwrap_or_else(|why| panic!("{} {app:?}: {why}", row.name));
            checked += 1;
        }
    }
    assert_eq!(checked, 6);
    // Seed: the secondary record's control, with no press before End, run
    // as its schedule.
    let row = support::contracts()
        .into_iter()
        .find(|row| row.name == "cold-restore-loses-secondary-durable-work")
        .unwrap();
    let app = Fixture::DurableOrdered;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let control = row.commands(app, &row.control);
    let seeded = cold_restore(&row.name, app, &harness, &control).unwrap_err();
    assert_eq!(seeded, "the model released [] at Restore");
    println!("cold restore seed refused: {seeded}");
}

/// Both sides take the schedule alike up to its Restore. There the model
/// reopens with what it kept and the engine cold; then both drain, and they
/// answer alike.
fn cold_restore(
    name: &str,
    app: Fixture,
    harness: &Harness,
    commands: &[Command],
) -> Result<(), String> {
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let (last, prefix) = commands.split_last().unwrap();
    assert_eq!(*last, Command::Restore);
    for command in prefix {
        let expected = model.step(command.clone());
        let actual = engine.try_step(command.clone()).unwrap();
        assert_eq!(expected.verdict, actual.verdict);
        assert_eq!(expected.observation.state, actual.observation.state);
    }
    let expected = model.step(last.clone());
    let actual = engine.try_step(last.clone()).unwrap();
    assert_eq!(expected.verdict, Verdict::Accepted);
    assert_eq!(actual.verdict, Verdict::Accepted);
    assert_eq!(engine.not_driven(), None);
    assert_eq!(
        actual.observation.state,
        Fixture::Counter.model().observe().state
    );
    assert!(actual.records.last().unwrap().released.is_empty());
    let model_released = &expected.records.last().unwrap().released;
    match name {
        "cold-restore-loses-acknowledged-slot" => {
            assert_eq!(expected.observation.state[&2], 1);
            assert!(model_released.is_empty());
        }
        "cold-restore-loses-acknowledged-answer" => {
            assert_eq!(expected.observation.state[&0], -1);
            assert!(model_released.is_empty());
        }
        "cold-restore-loses-answered-durable-read" => {
            assert_eq!(expected.observation.state[&0], 1);
            assert!(model_released.is_empty());
        }
        _ => {
            if model_released != &[2] {
                return Err(format!("the model released {model_released:?} at Restore"));
            }
            assert_eq!(engine.problems(), &["Engine issued no work for {2}"]);
        }
    }
    let (expected, actual) = (
        model.step(Command::Drain),
        engine.try_step(Command::Drain).unwrap(),
    );
    if expected.verdict != actual.verdict {
        return Err(format!(
            "after Restore the model drains {:?}, the engine {:?}",
            expected.verdict, actual.verdict
        ));
    }
    Ok(())
}

#[test]
fn retired_clock_arms_keep_their_named_boundary_refusal() {
    assert_eq!(clock_contract(|_, verdict| verdict), (21, vec![]));
}

#[test]
fn clock_contract_refuses_a_changed_model_or_host_verdict() {
    for changed_side in [false, true] {
        let (checked, failures) = clock_contract(|is_model, verdict| {
            if is_model == changed_side {
                Verdict::Accepted
            } else {
                verdict
            }
        });
        assert_eq!(checked, 21);
        assert_eq!(failures.len(), 21);
        assert!(failures.iter().all(|failure| failure.contains("verdict/")));
        println!(
            "Clock verdict seed refused {} schedules: {}",
            failures.len(),
            failures[0]
        );
    }
}

fn clock_contract(
    report: impl Fn(bool, exact_model::Verdict) -> exact_model::Verdict,
) -> (usize, Vec<String>) {
    let rows = support::contracts().into_iter().filter(|row| {
        row.class == "interface-coarser-than-model" && row.fixtures == [Fixture::Timer]
    });
    let mut checked = 0;
    let mut failures = vec![];
    for row in rows {
        for &app in &row.fixtures {
            let runner = Prepared::compile(app).unwrap();
            let harness = Harness::new(&runner).unwrap();
            for (tail, control) in row
                .schedules()
                .map(|tail| (tail, false))
                .chain([(&*row.control, true)])
            {
                let mut model = app.model();
                let mut engine = harness.clock_subject(PressMode::Posted);
                let commands = row.commands(app, tail);
                let (last, prefix) = commands.split_last().expect("clock delivery");
                for command in prefix {
                    model.step(command.clone());
                    engine.try_step(command.clone()).unwrap();
                }
                let before = engine.observe().state;
                let expected = model.step(last.clone());
                let observed = engine.try_step(last.clone()).unwrap();
                assert_eq!(engine.not_driven(), None, "{}", row.name);
                assert_eq!(
                    observed.observation.state, expected.observation.state,
                    "{}",
                    row.name
                );
                if !control || observed.verdict == Verdict::OwnerGone {
                    assert_eq!(observed.observation.state, before, "{}", row.name);
                }
                if control {
                    assert_eq!(observed.verdict, expected.verdict, "{}", row.name);
                    continue;
                }
                checked += 1;
                let pair = format!(
                    "verdict/{:?}/{:?}",
                    report(true, expected.verdict),
                    report(false, observed.verdict)
                );
                if Some(pair.as_str()) != row.difference.as_deref() {
                    failures.push(format!(
                        "{}: expected {:?}, got {pair}",
                        row.name, row.difference
                    ));
                }
            }
        }
    }
    (checked, failures)
}

#[test]
fn independent_mutation_slots_agree() {
    let rows = support::independent();
    let mut checked = 0;
    let mut failures = vec![];
    for row in rows {
        for &app in &row.fixtures {
            let runner = Prepared::compile(app).unwrap();
            let harness = Harness::new(&runner).unwrap();
            for tail in row.schedules().chain([row.control.as_str()]) {
                let commands = row.commands(app, tail);
                let steps = commands.len() - 3; // The three fixture-owner creations supply only the witness.
                let report = harness.compare(
                    &runner,
                    &Schedule {
                        scenario: app as u16,
                        seed: 0,
                        commands,
                    },
                );
                if report.compared != steps
                    || report.runner_cannot_take.is_some()
                    || report.engine_cannot_take.is_some()
                    || !report.differences.is_empty()
                {
                    failures.push(format!("{}: {report:?}", row.name));
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 5);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn stale_clock_work_leaves_the_replacement_armed() {
    let mut checked = 0;
    for row in support::contracts()
        .into_iter()
        .filter(|row| row.name.starts_with("replacement-timer-"))
    {
        let app = Fixture::Timer;
        let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
        let commands = row.commands(app, &row.schedule);
        let stale = commands.len() - 2;
        let mut model = app.model();
        let mut engine = harness.subject(PressMode::Posted);
        for (index, command) in commands.into_iter().enumerate() {
            let before = engine.observe().state;
            let expected = model.step(command.clone());
            let actual = engine.try_step(command.clone()).unwrap();
            match (index, &command) {
                (_, Command::Drop(1)) => {
                    assert_eq!(index, stale);
                    assert_eq!(expected.verdict, Verdict::Dropped);
                    assert_eq!(engine.not_driven(), Some("the arm has already retired"));
                    assert!(!engine.cancelled_work());
                    assert_eq!(actual.observation.state, before);
                }
                (_, Command::Deliver { ticket: 1, .. }) => {
                    assert_eq!(index, stale);
                    assert_eq!(expected.verdict, Verdict::Accepted);
                    assert_eq!(actual.verdict, Verdict::OwnerGone);
                    assert_eq!(engine.not_driven(), None);
                    assert_eq!(actual.observation.state, before);
                    let seeded = replacement_wake(&harness, &row, true);
                    assert_eq!(seeded, Err(Verdict::OwnerGone));
                }
                (_, Command::Deliver { ticket: 2, .. }) => {
                    assert_eq!(index, stale + 1);
                    assert_eq!(expected.verdict, Verdict::Accepted);
                    assert_eq!(engine.not_driven(), None);
                    assert_eq!(accepted_replacement(&actual, before[&0]), Ok(()));
                    println!(
                        "{}: replacement accepted; p0={}",
                        row.name, actual.observation.state[&0]
                    );
                }
                _ => {
                    assert_eq!(
                        actual.verdict, expected.verdict,
                        "{}: {command:?}",
                        row.name
                    );
                    assert_eq!(actual.observation.state, expected.observation.state);
                }
            }
            assert!(
                engine.problems().is_empty(),
                "{command:?}: {:?}",
                engine.problems()
            );
        }
        assert_eq!(replacement_wake(&harness, &row, false), Ok(()));
        checked += 1;
    }
    assert_eq!(checked, 2);
}

fn accepted_replacement(actual: &exact_model::Response, before: i64) -> Result<(), Verdict> {
    if actual.verdict != Verdict::Accepted {
        return Err(actual.verdict);
    }
    assert_eq!(actual.observation.state[&0], before - 1);
    Ok(())
}

fn replacement_wake(
    harness: &Harness,
    row: &support::Finding,
    disarm_after_stale: bool,
) -> Result<(), Verdict> {
    let mut engine = harness.subject(PressMode::Posted);
    let tail = if disarm_after_stale {
        &row.schedule
    } else {
        &row.control
    };
    let commands = row.commands(Fixture::Timer, tail);
    let (wake, prefix) = commands.split_last().unwrap();
    assert!(matches!(wake, Command::Deliver { ticket: 2, .. }));
    for command in prefix {
        engine.try_step(command.clone()).unwrap();
    }
    if disarm_after_stale {
        let dropped = engine.try_step(Command::Drop(2)).unwrap();
        assert_eq!(dropped.verdict, Verdict::Accepted);
        assert!(engine.cancelled_work());
    }
    let before = engine.observe().state[&0];
    let actual = engine.try_step(wake.clone()).unwrap();
    assert_eq!(engine.not_driven(), None);
    accepted_replacement(&actual, before)
}

#[test]
fn durable_reload_and_checkpoint_import_pin_the_model_and_boundary() {
    // The census refuses a new boundary input; this refuses an explorer that starts
    // driving either step through an existing one, and a model that stops recovering.
    check_durable_reload(true).unwrap();
    check_checkpoint_import(true).unwrap();
    // Seeds: the model leg without its reload, and without the import.
    let seeded = check_durable_reload(false).unwrap_err();
    assert_eq!(seeded, "the model's generation stayed 0");
    let seeded = check_checkpoint_import(false).unwrap_err();
    assert_eq!(seeded, "the model released [] at its reopening");
    println!("durable seeds refused");
}

fn durable_reply() -> Command {
    Command::Deliver {
        ticket: 1,
        completion: Completion {
            sequence: 0,
            answer: Answer::Value(1),
        },
    }
}

/// With the root call pending, the model reloads and the adapter refuses;
/// the pending reply then lands on both, and both drain Idle.
fn check_durable_reload(reload: bool) -> Result<(), String> {
    let app = Fixture::Durable;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    for command in app.setup() {
        model.step(command.clone());
        engine.try_step(command).unwrap();
    }
    let old_generation = model.observe().generation;
    if reload {
        let reloaded = model.step(Command::Reload);
        assert_eq!(reloaded.verdict, Verdict::Accepted);
        assert!(reloaded.records.last().unwrap().released.is_empty());
    }
    let generation = model.observe().generation;
    if generation != old_generation + 1 {
        return Err(format!("the model's generation stayed {generation}"));
    }
    assert_unchanged_refusal(&mut engine, Command::Reload, "no code reload");
    for command in [durable_reply(), Command::Drain] {
        let expected = model.step(command.clone());
        let actual = engine.try_step(command.clone()).unwrap();
        assert_eq!(engine.not_driven(), None);
        assert_eq!(
            (actual.verdict, &actual.observation.state),
            (expected.verdict, &expected.observation.state)
        );
    }
    assert_eq!(model.observe().state[&0], 1);
    Ok(())
}

/// After End the model imports the saved image and releases tickets 1 and 2;
/// the adapter refuses the import and stays ended, and a plain Restore
/// reopens the engine with nothing released.
fn check_checkpoint_import(import: bool) -> Result<(), String> {
    let app = Fixture::Durable;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut saved = app.model();
    for command in app.setup() {
        saved.step(command);
    }
    let image = Command::RestoreFrom(Box::new(saved.into_durable()));
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    model.step(Command::End);
    engine.try_step(Command::End).unwrap();
    let recovered = model.step(if import {
        image.clone()
    } else {
        Command::Restore
    });
    assert_eq!(recovered.verdict, Verdict::Accepted);
    assert!(!recovered.observation.ended);
    let released = &recovered.records.last().unwrap().released;
    if released != &[1, 2] {
        return Err(format!("the model released {released:?} at its reopening"));
    }
    assert_unchanged_refusal(&mut engine, image, "no durable checkpoint import");
    assert!(engine.observe().ended);
    let reopened = engine.try_step(Command::Restore).unwrap();
    assert_eq!(reopened.verdict, Verdict::Accepted);
    assert!(reopened.records.last().unwrap().released.is_empty());
    Ok(())
}

fn assert_unchanged_refusal(
    engine: &mut exact_explore_engine::Subject<'_>,
    command: Command,
    reason: &str,
) {
    let before = engine.observe();
    let records = engine.records();
    let refusal = engine.try_step(command).unwrap_err();
    assert!(refusal.lacks.contains(reason), "{refusal}");
    assert_eq!(engine.observe(), before);
    assert_eq!(engine.records(), records);
}

#[test]
fn refusing_a_second_send_keeps_the_first_reply_live() {
    let app = Fixture::RetiredReply;
    let runner = Prepared::compile(app).unwrap();
    let harness = Harness::new(&runner).unwrap();
    let mut engine = harness.subject(PressMode::Posted);
    let mut model = app.model();
    for command in app.setup().into_iter().chain([
        Command::RefuseNext,
        Command::Call {
            call: exact_model::Call::Posted,
            owner: 3,
            action: 0,
        },
    ]) {
        model.step(command.clone());
        engine.try_step(command).unwrap();
    }
    let initial = engine.observe().state;
    let actual = engine.try_step(Command::Drain).unwrap();
    assert_eq!(actual.verdict, Verdict::CommitRefused);
    assert_eq!(actual.verdict, model.step(Command::Drain).verdict);
    assert_eq!(actual.observation.state, initial);
    assert!(actual.records.last().unwrap().released.is_empty());
    assert!(engine.problems().is_empty());

    let reply = Command::Deliver {
        ticket: 1,
        completion: Completion {
            sequence: 0,
            answer: Answer::Value(1),
        },
    };
    let expected = model.step(reply.clone());
    let actual = engine.try_step(reply).unwrap();
    assert_eq!(expected.verdict, Verdict::Accepted);
    assert_eq!(actual.verdict, expected.verdict);
    assert_eq!(actual.observation.state, expected.observation.state);
    assert_eq!(actual.observation.state[&0], 1);
}

#[test]
fn session_suspension_schedule_and_control_agree() {
    let row = support::comparisons()
        .into_iter()
        .find(|row| row.name == "session-suspend-resume")
        .unwrap();
    let mut matched = 0;
    let mut suspended = 0;
    for app in row.fixtures.iter().copied() {
        for (label, tail) in [("schedule", &row.schedule), ("control", &row.control)] {
            let prepared = Prepared::compile(app).unwrap();
            let harness = Harness::new(&prepared).unwrap();
            let mut model = app.model();
            let mut engine = harness.subject(PressMode::Posted);
            for command in row.commands(app, tail) {
                let expected = model.step(command.clone());
                let actual = engine.try_step(command.clone()).unwrap();
                assert_eq!(actual.verdict, expected.verdict, "{app:?} {command:?}");
                assert_eq!(actual.observation.state, expected.observation.state);
                assert_eq!(actual.observation.queued, expected.observation.queued);
                assert!(engine.problems().is_empty(), "{:?}", engine.problems());
                if actual.verdict == Verdict::Suspended {
                    suspended += 1;
                }
            }
            assert_eq!(engine.observe().state[&0], 1);
            println!("{} {app:?} {label} AGREE", row.name);
            matched += 1;
        }
    }
    assert_eq!((matched, suspended), (4, 4));
}

#[test]
fn armed_timer_reload_has_no_live_plan_replacement_input() {
    let row = support::contracts()
        .into_iter()
        .find(|row| row.name == "armed-timer-reload")
        .unwrap();
    assert_eq!(row.fixtures, [Fixture::Timer]);
    let app = row.fixtures[0];
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let commands = row.commands(app, &row.schedule);
    let (setup, schedule) = commands.split_at(app.setup().len());
    for command in setup {
        let expected = model.step(command.clone());
        let actual = engine.try_step(command.clone()).unwrap();
        assert_eq!(actual.verdict, expected.verdict);
        assert_eq!(actual.observation.state, expected.observation.state);
    }
    assert_eq!(model.observe().capabilities.len(), 1);
    let before = engine.observe();
    let recorded = engine.records();
    let [reload, wake] = schedule else {
        panic!("reload with one captured wake");
    };
    assert_eq!(*reload, Command::Reload);
    let reloaded = model.step(reload.clone());
    assert_eq!(reloaded.verdict, Verdict::Accepted);
    assert_eq!(reloaded.observation.generation, before.generation + 1);
    let refused = engine.try_step(reload.clone()).unwrap_err();
    assert!(refused.lacks.contains("no code reload"));
    assert_eq!(engine.observe(), before);
    assert_eq!(engine.records(), recorded);
    let stale = model.step(wake.clone());
    assert_eq!(stale.verdict, Verdict::StaleGeneration);
    assert_eq!(stale.observation.state, before.state);
    let fired = engine.try_step(wake.clone()).unwrap();
    assert_eq!(fired.verdict, Verdict::Accepted);
    assert_eq!(fired.observation.state[&0], 1);
    assert_control_agrees(&row, app, &harness);
}

#[test]
fn ordered_stream_messages_have_no_numbered_receiver() {
    let row = support::contracts()
        .into_iter()
        .find(|row| row.name == "ordered-stream-message")
        .unwrap();
    assert_eq!(row.fixtures, [Fixture::Subscription]);
    let app = row.fixtures[0];
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let commands = row.commands(app, &row.schedule);
    let (setup, schedule) = commands.split_at(app.setup().len());
    for command in setup {
        let expected = model.step(command.clone());
        let actual = engine.try_step(command.clone()).unwrap();
        assert_eq!(actual.verdict, expected.verdict);
        assert_eq!(actual.observation.state, expected.observation.state);
    }
    let before = engine.observe();
    let recorded = engine.records();
    let [out_of_order, first, second] = schedule else {
        panic!("reject a gap and then accept two numbered messages in order");
    };
    for (command, verdict) in [
        (out_of_order, Verdict::OutOfOrder),
        (first, Verdict::Accepted),
        (second, Verdict::Accepted),
    ] {
        assert_eq!(model.step(command.clone()).verdict, verdict);
        let refused = engine.try_step(command.clone()).unwrap_err();
        assert!(refused.lacks.contains("no numbered stream receiver"));
        assert_eq!(engine.observe(), before);
        assert_eq!(engine.records(), recorded);
    }
    assert_eq!(model.observe().state[&0], 11);
    assert_eq!(model.observe().state[&1], 12);
    assert_control_agrees(&row, app, &harness);
}

fn assert_control_agrees(row: &support::Finding, app: Fixture, harness: &Harness) {
    let mut engine = harness.subject(PressMode::Posted);
    let mut model = app.model();
    for command in row.commands(app, &row.control) {
        let expected = model.step(command.clone());
        let actual = engine.try_step(command.clone()).unwrap();
        assert_eq!(actual.verdict, expected.verdict, "{command:?}");
        assert_eq!(actual.observation.state, expected.observation.state);
        assert!(engine.problems().is_empty(), "{:?}", engine.problems());
    }
    assert_eq!(engine.observe().state[&0], 1);
}

#[test]
fn declared_stream_transport_is_refused_during_build() {
    let source = |scheme| {
        format!(
            r#"
shape Update
  message: string
source updates() as shape Update
  url "{scheme}://example.test/updates"

component App
  resource value = updates() as shape Update else empty()
  view
    text value.message
"#
        )
    };
    let build = |scheme| {
        let file = contract_syntax::parse(&source(scheme)).unwrap();
        let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
        let analysis = contract_analyze::check(&checked).unwrap();
        contract_lower::lower(&checked, &analysis, None)
    };
    assert_eq!(build("https").unwrap().fetches.len(), 1);
    let refused = build("wss").unwrap_err();
    assert!(format!("{refused:?}").contains("the URL's scheme is `https` or `http`, not `wss`"));
}

#[test]
fn a_law_failure_before_a_refused_step_is_kept() {
    let row = findings()
        .into_iter()
        .find(|row| row.name == "cold-restore-loses-primary-durable-work")
        .unwrap();
    let app = Fixture::Durable;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let failing = row.commands(app, &row.schedule);
    let case = Schedule {
        scenario: app as u16,
        seed: 0,
        commands: [failing.clone(), vec![Command::Reload]].concat(),
    };
    let failure = check(&harness, &case).expect("the failure before the refused reload");
    let failure = failure.expect("the recorded law failure");
    assert_eq!(format!("{:?}", failure.law), "DurableOnceOrUnknown");
    assert_eq!(failure.schedule.commands, failing);
    // A refused step with no failure before it is still the refusal.
    let refused = Schedule {
        commands: [app.setup(), vec![Command::Reload]].concat(),
        ..case
    };
    let reason = check(&harness, &refused).unwrap_err();
    assert!(reason.lacks.contains("code reload"), "{reason:?}");
}

#[test]
fn a_refusal_and_a_hiding_wait_behind_a_queued_press() {
    let row = support::contracts()
        .into_iter()
        .find(|row| row.name == "posted-input-waits-behind-queued-presses")
        .unwrap();
    let mut pinned = vec![];
    for app in Fixture::ALL {
        check_waits(app, Seed::None).unwrap_or_else(|why| panic!("{app:?}: {why}"));
        pinned.push(app);
    }
    assert_eq!(row.fixtures, pinned);
    println!("pinned {pinned:?}");
    for (seed, expected) in [
        // The queued press runs before the refusal, as if the refusal overtook nothing.
        (
            Seed::DrainedFirst,
            "RefuseNext was taken with a press queued",
        ),
        // The model ignores the refusal and lets the queued increment commit.
        (
            Seed::ModelAccepts,
            "RefuseNext: the model let the queued press commit",
        ),
        // The engine applies the refusal before the press it queued.
        (
            Seed::EngineOvertakes,
            "RefuseNext: the engine's queued press did not commit first",
        ),
    ] {
        let seeded = check_waits(Fixture::Counter, seed).unwrap_err();
        assert_eq!(seeded, expected);
        println!("{seed:?} seed refused: {seeded}");
    }
    // Seed: Timer's wake after the press taken alike on both sides, as the
    // record once stated it.
    let wake = Command::Deliver {
        ticket: 1,
        completion: Completion {
            sequence: 0,
            answer: Answer::Value(1),
        },
    };
    let alike = Leg {
        model: (Some(Verdict::Accepted), vec![Verdict::Accepted], 1),
        engine: (vec![Verdict::Accepted], Verdict::Accepted, None),
        cancelled: false,
        written: 1,
    };
    let seeded = leg_after_drain(Fixture::Timer, &wake, &alike).unwrap_err();
    assert_eq!(
        seeded,
        "Timer deliver 1 0 value 1: (Some(Accepted), [Accepted], Accepted, None), not (Some(Accepted), [Accepted], OwnerGone, None)"
    );
    println!("wake-taken-alike seed refused: {seeded}");
    for app in Fixture::ALL {
        check_unreplayed(app, false).unwrap_or_else(|why| panic!("{app:?}: {why}"));
    }
    // Seed: the posted host runs the press before the refusal, so it replays.
    let seeded = check_unreplayed(Fixture::Counter, true).unwrap_err();
    assert_eq!(seeded, "the posted host replayed it");
    println!("drained-press replay seed refused: {seeded}");
}

/// A synchronous press settles at the barrier, so the step after it is taken;
/// the shared laws' posted replay of the same schedule queues the press, and
/// the refusal behind it waits as above, so the laws do not replay it.
fn check_unreplayed(app: Fixture, drained: bool) -> Result<(), String> {
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut commands = app.setup();
    let mut posted = harness.subject(PressMode::Posted);
    for command in &commands {
        posted.try_step(command.clone()).unwrap();
    }
    let queued = (0..4).find(|&action| {
        let press = Command::Call {
            call: exact_model::Call::Sync(exact_model::SyncCall::Press),
            owner: 3,
            action,
        };
        commands.push(press.clone());
        posted.try_step(press).unwrap().verdict == Verdict::Queued
    });
    queued.ok_or("no shown control queues a press")?;
    if drained {
        commands.push(Command::Drain);
    }
    commands.push(Command::RefuseNext);
    let mut synchronous = harness.subject(PressMode::Synchronous);
    for command in &commands {
        synchronous.try_step(command.clone()).unwrap();
        let problems = synchronous.problems();
        assert!(problems.is_empty(), "{app:?} {command:?}: {problems:?}");
    }
    if support::replayed(&harness, &commands) {
        return Err("the posted host replayed it".into());
    }
    let mut posted = harness.subject(PressMode::Posted);
    let (last, prefix) = commands.split_last().unwrap();
    for command in prefix {
        posted.try_step(command.clone()).unwrap();
    }
    let refused = posted.try_step(last.clone()).unwrap_err();
    assert!(refused.lacks.contains("chosen before its press is posted"));
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seed {
    None,
    DrainedFirst,
    ModelAccepts,
    EngineOvertakes,
}

fn press(action: u16) -> Command {
    Command::Call {
        call: exact_model::Call::Posted,
        owner: 3,
        action,
    }
}

/// Both sides after the fixture's setup, with the sender's first press that
/// queues posted to each, and that press's action.
fn queued_press(
    harness: &Harness,
    app: Fixture,
) -> Result<
    (
        impl DoorSubject + Clone,
        exact_explore_engine::Subject<'_>,
        u16,
    ),
    String,
> {
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    for command in app.setup() {
        model.step(command.clone());
        engine.try_step(command).unwrap();
    }
    let action = (0..4).find(|&action| {
        let posted = engine.try_step(press(action)).unwrap();
        model.step(press(action));
        posted.verdict == Verdict::Queued
    });
    let action = action.ok_or("no shown control queues a press")?;
    assert_eq!(model.observe().queued, vec![(3, action)]);
    Ok((model, engine, action))
}

/// What each side did with a step that waited behind a queued press: the
/// model's verdict applying it first, its drains and its slot 0 after; the
/// engine's drains, its verdict taking the step after them and the reason it
/// supplied only a witness; whether it cancelled work, and its slot 0.
struct Leg {
    model: (Option<Verdict>, Vec<Verdict>, i64),
    engine: (Vec<Verdict>, Verdict, Option<&'static str>),
    cancelled: bool,
    written: i64,
}

/// The record's statement of each leg after the queue drained, on both sides.
fn leg_after_drain(app: Fixture, step: &Command, leg: &Leg) -> Result<(), String> {
    use Verdict::{Accepted, CommitRefused, Dropped, OwnerGone};
    let (applied, ref model_drains, model_written) = leg.model;
    let (ref engine_drains, taken, witness) = leg.engine;
    assert_eq!(engine_drains, &[Accepted], "{app:?} {step:?}");
    let expected = match step {
        Command::RefuseNext => (
            Some(Accepted),
            vec![CommitRefused],
            Accepted,
            Some("command supplies only the schedule witness"),
        ),
        Command::Retire(_) | Command::Life { .. } => (Some(Accepted), vec![], Accepted, None),
        // Except on RetiredReply, the press's drain settles the call, or on
        // Timer replaces the arm, so the engine never performs the
        // cancellation it retries.
        Command::Drop(_) => match app {
            Fixture::RetiredReply => (Some(Dropped), vec![Accepted], Accepted, None),
            Fixture::Timer => (
                Some(Dropped),
                vec![Accepted],
                Dropped,
                Some("the arm has already retired"),
            ),
            _ => (
                Some(Dropped),
                vec![Accepted],
                Dropped,
                Some("issued call has already settled"),
            ),
        },
        // The press replaced the armed wake: the model writes it, the engine
        // answers the delivery OwnerGone.
        Command::Deliver { .. } => (Some(Accepted), vec![Accepted], OwnerGone, None),
        other => panic!("no leg for {other:?}"),
    };
    let found = (applied, model_drains.clone(), taken, witness);
    if found != expected {
        return Err(format!(
            "{app:?} {}: {found:?}, not {expected:?}",
            step.to_text()
        ));
    }
    // On RetiredReply the press leaves the call pending, and the engine
    // performs the cancellation after it.
    let cancels = app == Fixture::RetiredReply && matches!(step, Command::Drop(_));
    let delivered = matches!(step, Command::Deliver { .. });
    if leg.cancelled != cancels || (delivered && (model_written, leg.written) != (1, 0)) {
        return Err(format!(
            "{app:?} {}: cancelled {}, slot 0 model {model_written} engine {}",
            step.to_text(),
            leg.cancelled,
            leg.written
        ));
    }
    Ok(())
}

/// The verdicts of draining a side until it is idle.
fn drain(side: &mut impl DoorSubject) -> Vec<Verdict> {
    let mut verdicts = vec![];
    loop {
        match side.step(Command::Drain).verdict {
            Verdict::Idle => return verdicts,
            verdict => verdicts.push(verdict),
        }
        assert!(verdicts.len() < 8, "drain does not settle");
    }
}

/// Each step waits behind the sender's queued press, from a visible sender on
/// fresh sides. The model applies a refusal of the next commit or a hiding of
/// the sender first: its drain refuses the press's commit, or finds the press
/// dropped with its hidden sender. The engine refuses the step with its
/// observation and records unchanged, its drain commits the press, and then it
/// drives the step.
fn check_waits(app: Fixture, seed: Seed) -> Result<(), String> {
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let (probe, _, _) = queued_press(&harness, app)?;
    let mut steps = vec![(Command::RefuseNext, "chosen before its press is posted")];
    for hiding in [
        Command::Life {
            owner: 3,
            life: exact_model::Life::Inactive,
        },
        Command::Retire(3),
    ] {
        steps.push((hiding, "cannot overtake queued presses"));
    }
    // An authored cancellation of the first pending work, and on Timer the
    // delivery whose payload a press configures, wait behind the press too.
    let pending = probe.observe().capabilities.into_iter().find_map(|view| {
        matches!(view.status, exact_model::Status::Pending { .. })
            .then_some(view.work.identity.ticket)
    });
    if let Some(ticket) = pending {
        steps.push((Command::Drop(ticket), "cancellation cannot overtake"));
        if app == Fixture::Timer {
            let completion = Completion {
                sequence: 0,
                answer: Answer::Value(1),
            };
            let wake = Command::Deliver { ticket, completion };
            steps.push((wake, "payload configuration cannot overtake"));
        }
    }
    for (step, lacks) in &steps {
        let (mut model, mut engine, action) = queued_press(&harness, app)?;
        let ordered = !matches!(step, Command::Drop(_) | Command::Deliver { .. });
        let mut model_applied = None;
        if seed != Seed::ModelAccepts {
            let applied = model.step(step.clone()).verdict;
            assert!(matches!(applied, Verdict::Accepted | Verdict::Dropped));
            model_applied = Some(applied);
        }
        let model_drains = drain(&mut model);
        if seed == Seed::DrainedFirst {
            engine.try_step(Command::Drain).unwrap();
        }
        let mut engine_drains = vec![];
        if seed == Seed::EngineOvertakes {
            // A fresh engine that applies the step, then the same press.
            engine = harness.subject(PressMode::Posted);
            for command in [app.setup(), vec![step.clone(), press(action)]].concat() {
                engine.try_step(command).unwrap();
            }
            engine_drains = drain(&mut engine);
        } else {
            let (before, records) = (engine.observe(), engine.records());
            let Err(refused) = engine.try_step(step.clone()) else {
                return Err(format!("{step:?} was taken with a press queued"));
            };
            assert!(refused.lacks.contains(lacks), "{refused}");
            assert_eq!((engine.observe(), engine.records()), (before, records));
            while engine
                .can_step(step)
                .is_err_and(|why| why.lacks.contains(lacks))
            {
                let verdict = engine.try_step(Command::Drain).unwrap().verdict;
                assert_ne!(verdict, Verdict::Idle, "{step:?} still refused when idle");
                engine_drains.push(verdict);
            }
            // After the press, a hiding of a sender whose press issued work the
            // model would retire is refused under its own record.
            if let Err(after) = engine.can_step(step) {
                assert!(after.lacks.contains("root-owned work"), "{after}");
                println!("{app:?} {step:?}: after the press, {}", after.lacks);
            } else {
                let taken = engine.try_step(step.clone()).unwrap();
                let leg = Leg {
                    model: (
                        model_applied,
                        model_drains.clone(),
                        model.observe().state[&0],
                    ),
                    engine: (engine_drains.clone(), taken.verdict, engine.not_driven()),
                    cancelled: engine.cancelled_work(),
                    written: engine.observe().state[&0],
                };
                // The ordering seeds keep their own failure below.
                if seed == Seed::None {
                    leg_after_drain(app, step, &leg)?;
                }
            }
            let hiding = matches!(step, Command::Retire(_) | Command::Life { .. });
            if hiding && let Some(reason) = engine.not_driven() {
                return Err(format!("{step:?} was not driven after the press: {reason}"));
            }
            // The refusal the engine took after the press refuses the next one.
            if *step == Command::RefuseNext {
                engine.try_step(press(action)).unwrap();
                let next = drain(&mut engine);
                if next.first() != Some(&Verdict::CommitRefused) {
                    return Err(format!("the next press after the refusal drains {next:?}"));
                }
            }
        }
        if !ordered {
            continue;
        }
        let model_committed = model_drains.first() == Some(&Verdict::Accepted);
        if model_committed {
            return Err(format!("{step:?}: the model let the queued press commit"));
        }
        if engine_drains.first() != Some(&Verdict::Accepted) {
            return Err(format!(
                "{step:?}: the engine's queued press did not commit first"
            ));
        }
        println!(
            "{app:?} {step:?}: model drains {model_drains:?}, engine drains {engine_drains:?}"
        );
    }
    Ok(())
}

#[test]
fn a_live_reload_is_refused_unchanged_on_every_fixture() {
    let row = support::contracts()
        .into_iter()
        .find(|row| row.name == "reload-has-no-engine-input")
        .unwrap();
    let pinned: Vec<_> = Fixture::ALL
        .into_iter()
        .filter(|&app| app != Fixture::Timer)
        .collect();
    for &app in &pinned {
        check_reload(app, false).unwrap_or_else(|why| panic!("{app:?}: {why}"));
    }
    assert_eq!(row.fixtures, pinned);
    // Seed: a reload the adapter takes, here as the witness of an ended host.
    let seeded = check_reload(Fixture::Counter, true).unwrap_err();
    assert_eq!(seeded, "the reload was taken");
    println!("taken-reload seed refused: {seeded}");
}

fn check_reload(app: Fixture, ended: bool) -> Result<(), String> {
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let mut setup = app.setup();
    if ended {
        setup.push(Command::End);
    }
    for command in setup {
        model.step(command.clone());
        engine.try_step(command).unwrap();
    }
    let generation = model.observe().generation;
    let reloaded = model.step(Command::Reload);
    if !ended {
        assert_eq!(reloaded.verdict, Verdict::Accepted);
        assert_eq!(reloaded.observation.generation, generation + 1);
    }
    let (before, records) = (engine.observe(), engine.records());
    let Err(refused) = engine.try_step(Command::Reload) else {
        return Err("the reload was taken".into());
    };
    assert!(refused.lacks.contains("no code reload"), "{refused}");
    assert_eq!((engine.observe(), engine.records()), (before, records));
    Ok(())
}

/// The search and the differential record a failure by its cell. Seed: End
/// and Restore inserted before the edge of a recorded schedule change the
/// failing step's verdict pair, and the record no longer covers it.
#[test]
fn a_changed_cell_is_not_recorded() {
    let row = findings()
        .into_iter()
        .find(|row| row.name == "timer-drop-uses-owner-refusal")
        .unwrap();
    let app = row.fixtures[0];
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let kind = row.difference.as_deref().unwrap();
    let original = row.commands(app, &row.schedule);
    let pair = verdict_pair(&harness, app, PressMode::Synchronous, &original);
    assert_eq!(
        pair.as_deref(),
        Some("Cancelled/OwnerGone"),
        "the record's own cell"
    );
    assert!(row.records_failure(app, kind, &original, pair.as_deref()));
    let mut changed = original;
    let edge = changed.len() - 1;
    changed.splice(edge..edge, [Command::End, Command::Restore]);
    let pair = verdict_pair(&harness, app, PressMode::Synchronous, &changed);
    assert_eq!(pair.as_deref(), Some("WrongSession/WrongSession"));
    assert!(!row.records_failure(app, kind, &changed, pair.as_deref()));
    println!(
        "changed cell refused: {:?} with End, Restore before the edge answers {}",
        row.name,
        pair.unwrap()
    );
}

/// A record matches a failure by its cell and its history. The two
/// cold-restore records share DurableOrdered's cell (Restore,
/// DurableOnceOrUnknown, Accepted/Accepted); each history matches its own
/// record only. On Durable, a history whose secondary read is answered before
/// End has the primary record's cell and neither record's history; it is its
/// own record's.
#[test]
fn a_shared_cell_is_told_apart_by_history() {
    let rows = findings();
    let row = |name: &str| rows.iter().find(|row| row.name == name).unwrap();
    let primary = row("cold-restore-loses-primary-durable-work");
    let secondary = row("cold-restore-loses-secondary-durable-work");
    let answered = row("cold-restore-loses-answered-durable-read");
    let law = "DurableOnceOrUnknown";
    let matched = |app: Fixture, commands: &[Command]| {
        let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
        let pair = verdict_pair(&harness, app, PressMode::Synchronous, commands);
        assert_eq!(
            pair.as_deref(),
            Some("Accepted/Accepted"),
            "the shared cell"
        );
        [primary, secondary, answered]
            .map(|row| row.records_failure(app, law, commands, pair.as_deref()))
    };
    let app = Fixture::DurableOrdered;
    let own = primary.commands(app, &primary.schedule);
    assert_eq!(
        matched(app, &own),
        [true, false, false],
        "the primary history"
    );
    let own = secondary.commands(app, &secondary.schedule);
    assert_eq!(
        matched(app, &own),
        [false, true, false],
        "the secondary history"
    );
    let app = Fixture::Durable;
    let history = answered.commands(app, &answered.schedule);
    assert_eq!(
        matched(app, &history),
        [false, false, true],
        "the answered read"
    );
}

/// A failure's verdict pair is replayed in the press mode of the comparison
/// that found it. On Counter, a press then a drain answers Accepted on both
/// sides posted and Idle on both sides synchronous. Seed: a posted model
/// beside a synchronous engine hands the matcher Accepted/Idle, a pair
/// neither comparison produced.
#[test]
fn a_verdict_pair_is_replayed_in_its_comparison_mode() {
    let app = Fixture::Counter;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let press = Command::Call {
        call: exact_model::Call::Sync(exact_model::SyncCall::Press),
        owner: 3,
        action: 0,
    };
    let failing = [app.setup(), vec![press, Command::Drain]].concat();
    let produced = |pair: &dyn Fn(PressMode) -> Option<String>| {
        let found = [PressMode::Posted, PressMode::Synchronous].map(pair);
        let want = ["Accepted/Accepted", "Idle/Idle"].map(|pair| Some(pair.to_owned()));
        (found == want).then_some(()).ok_or(found)
    };
    produced(&|mode| verdict_pair(&harness, app, mode, &failing)).unwrap();
    let mixed = |_| {
        let mut model = app.model();
        let mut engine = harness.subject(PressMode::Synchronous);
        failing.iter().try_fold(String::new(), |_, step| {
            let expected = model.step(step.clone()).verdict;
            let actual = engine.try_step(step.clone()).ok()?.verdict;
            Some(format!("{expected:?}/{actual:?}"))
        })
    };
    let seeded = produced(&mixed).unwrap_err();
    assert_eq!(
        seeded,
        [
            Some("Accepted/Idle".to_owned()),
            Some("Accepted/Idle".to_owned())
        ]
    );
    println!("mixed-mode pair refused: {seeded:?}");
}
