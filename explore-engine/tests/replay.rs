use exact_explore::replay;
use exact_explore_engine::{Harness, Prepared};
use exact_model::{Call, Command, DoorSubject, PressMode, Schedule, fixtures::Fixture};

#[test]
fn counter_press_replays_through_the_boundary() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let mut commands = app.setup();
    commands.extend([
        Command::Call {
            call: Call::Posted,
            owner: 3,
            action: 0,
        },
        Command::Drain,
    ]);
    let schedule = Schedule {
        scenario: app as u16,
        seed: 0,
        commands,
    };
    let harness = Harness::new(&prepared).unwrap();
    let mut engine = harness.subject(PressMode::Posted);
    let mut runner = prepared.subject(PressMode::Posted);
    for command in &schedule.commands {
        let runner = runner.try_step(command.clone()).unwrap();
        let engine = engine.step(command.clone());
        assert_eq!(engine.observation.state, runner.observation.state);
        assert_eq!(engine.verdict, runner.verdict);
    }
    assert_eq!(engine.observe().state[&0], 1);
    assert_eq!(
        replay(&|mode| harness.subject(mode), &schedule).map(|f| f.law),
        replay(&|mode| prepared.subject(mode), &schedule).map(|f| f.law)
    );
}

#[test]
fn released_calls_and_timer_arms_reach_their_issuing_engine() {
    for app in [Fixture::RetiredReply, Fixture::Timer, Fixture::Overlap] {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        let mut subject = harness.subject(PressMode::Posted);
        let mut runner = prepared.subject(PressMode::Posted);
        for command in app.setup().into_iter().chain([Command::Deliver {
            ticket: 1,
            completion: exact_model::Completion {
                sequence: 0,
                answer: exact_model::Answer::Value(1),
            },
        }]) {
            let expected = runner.try_step(command.clone()).unwrap();
            let actual = subject.try_step(command.clone()).unwrap();
            assert_eq!(
                (actual.verdict, actual.observation.state),
                (expected.verdict, expected.observation.state),
                "{app:?}: {command:?}; {:?}",
                subject.problems(),
            );
        }
        assert_eq!(subject.observe().state[&0], 1, "{app:?}");
        assert!(
            subject.problems().is_empty(),
            "{app:?}: {:?}",
            subject.problems()
        );
    }
}

#[test]
fn refusal_after_post_does_not_hide_the_queued_turn() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut commands = app.setup();
    commands.extend([
        Command::Call {
            call: Call::Posted,
            owner: 3,
            action: 0,
        },
        Command::RefuseNext,
        Command::Drain,
    ]);
    let schedule = Schedule {
        scenario: app as u16,
        seed: 0,
        commands,
    };
    let report = harness.compare(&prepared, &schedule);
    assert!(report.engine_cannot_take.is_some(), "{report:?}");
    let mut subject = harness.subject(PressMode::Posted);
    for command in &schedule.commands[..schedule.commands.len() - 2] {
        subject.try_step(command.clone()).unwrap();
    }
    let before = subject.observe();
    let records = subject.records();
    assert!(subject.try_step(Command::RefuseNext).is_err());
    assert_eq!(subject.observe(), before);
    assert_eq!(subject.records(), records);
    assert_eq!(subject.step(Command::Drain).observation.state[&0], 1);
}

#[test]
fn ninth_press_gets_its_verdict_from_the_engine() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut subject = harness.subject(PressMode::Posted);
    for command in app.setup() {
        subject.try_step(command).unwrap();
    }
    let post = Command::Call {
        call: Call::Posted,
        owner: 3,
        action: 2,
    };
    for _ in 0..16 {
        assert_eq!(
            subject.try_step(post.clone()).unwrap().verdict,
            exact_model::Verdict::Queued
        );
    }
    assert_eq!(
        subject.try_step(post).unwrap().verdict,
        exact_model::Verdict::QueueFull
    );
}

#[test]
fn a_trapped_press_returns_the_engines_commit_refusal() {
    use exact_model::Verdict;

    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut subject = harness.subject(PressMode::Posted);
    for command in app.setup() {
        subject.try_step(command).unwrap();
    }
    assert_eq!(
        subject
            .step(Command::Call {
                call: Call::Posted,
                owner: 3,
                action: 1
            })
            .verdict,
        Verdict::Queued,
    );
    assert_eq!(subject.step(Command::Drain).verdict, Verdict::CommitRefused);
    assert_eq!(subject.observe().state[&0], 0);
    assert_eq!(subject.step(Command::Drain).verdict, Verdict::Idle);
}

#[test]
fn trapped_replies_report_the_models_commit_verdict() {
    check_trapped_replies(|verdict| verdict).unwrap();
}

#[test]
fn seeded_trapped_replies_reporting_acceptance_are_refused() {
    use exact_model::Verdict;

    let differences = check_trapped_replies(|verdict| match verdict {
        Verdict::CommitRefused => Verdict::Accepted,
        other => other,
    })
    .unwrap_err();
    assert_eq!(differences.len(), 21, "{differences:?}");
    assert!(
        differences
            .iter()
            .all(|difference| difference.ends_with("expected CommitRefused, got Accepted"))
    );
}

fn check_trapped_replies(
    reported: impl Fn(exact_model::Verdict) -> exact_model::Verdict,
) -> Result<(), Vec<String>> {
    use exact_model::{Answer, Completion, Verdict};

    let mut differences = vec![];
    let mut refusals = 0;
    let mut agreements = 0;
    for app in [
        Fixture::RetiredReply,
        Fixture::MutationRefetch,
        Fixture::Overlap,
        Fixture::Durable,
        Fixture::Unrecoverable,
        Fixture::DurableOrdered,
    ] {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        let cases = (1..=2).flat_map(|ticket| {
            [Answer::Value(1), Answer::Value(-1), Answer::Failed(503)]
                .into_iter()
                .map(move |answer| (true, ticket, answer))
        });
        for (refuse, ticket, answer) in cases.chain([(false, 1, Answer::Value(1))]) {
            let mut model = app.model();
            let mut engine = harness.subject(PressMode::Posted);
            let delivery = Command::Deliver {
                ticket,
                completion: Completion {
                    sequence: 0,
                    answer,
                },
            };
            for step in app
                .setup()
                .into_iter()
                .chain(refuse.then_some(Command::RefuseNext))
            {
                model.step(step.clone());
                engine.step(step);
            }
            let expected = model.step(delivery.clone()).verdict;
            let actual = reported(engine.step(delivery.clone()).verdict);
            refusals += usize::from(expected == Verdict::CommitRefused);
            if expected == actual {
                agreements += usize::from(expected == Verdict::CommitRefused);
            } else {
                differences.push(format!(
                    "{app:?} {delivery:?}: expected {expected:?}, got {actual:?}"
                ));
            }
        }
    }
    assert_eq!(refusals, 21);
    println!(
        "{agreements}/{refusals} admitted refusal schedules agree; {} differences in 42 schedules",
        differences.len()
    );
    if differences.is_empty() {
        Ok(())
    } else {
        Err(differences)
    }
}

#[test]
fn active_sender_can_stay_active_with_an_input_queued() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut subject = harness.subject(PressMode::Posted);
    for command in app.setup().into_iter().chain([
        Command::Call {
            call: Call::Posted,
            owner: 3,
            action: 2,
        },
        Command::Life {
            owner: 3,
            life: exact_model::Life::Active,
        },
        Command::Drain,
    ]) {
        assert!(subject.try_step(command.clone()).is_ok(), "{command:?}");
    }
}

#[test]
fn observation_stays_at_the_host_boundary() {
    let host = include_str!("../src/host.rs");
    let subject = include_str!("../src/lib.rs");
    for code in [host, subject] {
        for forbidden in ["exact_engine_interim", ".construction", ".map_firing("] {
            assert!(!code.contains(forbidden), "host read {forbidden}");
        }
    }
    assert!(
        !host.contains("arm.owner"),
        "the host must use the captured arm as a value"
    );
}
