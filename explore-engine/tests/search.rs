#[path = "support/findings.rs"]
mod records;
#[path = "search/support.rs"]
mod support;

use exact_explore_engine::{Harness, Prepared, search_checked_detailed};
use exact_model::{
    Answer, Call, Command, Completion, DoorSubject, Life, Model, OwnerKind, PressMode, SyncCall,
    Verdict, fixtures::Fixture,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
use support::{BOUND, Corpus, SEED, STEPS, press};

#[test]
fn ten_counterparts_at_runner_bounds() {
    let started = Instant::now();
    let mut total = (0, 0);
    let mut runner_total = (0, 0);
    let mut found = BTreeSet::new();
    let mut unrecorded = BTreeMap::new();
    let table = records::findings();
    for app in Fixture::ALL {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        let result = Corpus {
            harness: &harness,
            app,
        }
        .search();
        assert!(result.compared > 0, "{app:?} has driven press comparisons");
        assert_eq!(result.exhaustive.bound, BOUND, "{app:?} exhaustive");
        assert_eq!(result.seeded.transitions, STEPS, "{app:?} seeded");
        let runner = search_checked_detailed(&prepared, app, BOUND, SEED, STEPS);
        let states = result.exhaustive.states + result.seeded.states;
        let edges = result.exhaustive.transitions + result.seeded.transitions;
        let runner_states = runner.exhaustive.states + runner.seeded.states;
        let runner_edges = runner.exhaustive.transitions + runner.seeded.transitions;
        total.0 += states;
        total.1 += edges;
        runner_total.0 += runner_states;
        runner_total.1 += runner_edges;
        println!(
            "{app:?}: engine ({states}, {edges}), runner ({runner_states}, {runner_edges}), {} unavailable kinds, {} failed edges",
            result.unavailable.len(),
            result.differences.len()
        );
        println!(
            "  presses compared {}, not compared {}: {:?}",
            result.compared,
            result.not_compared.values().sum::<usize>(),
            result.not_compared,
        );
        println!(
            "  exhaustive engine ({}, {}), runner ({}, {}), seeded engine ({}, {}), runner ({}, {})",
            result.exhaustive.states,
            result.exhaustive.transitions,
            runner.exhaustive.states,
            runner.exhaustive.transitions,
            result.seeded.states,
            result.seeded.transitions,
            runner.seeded.states,
            runner.seeded.transitions
        );
        for failure in result.differences {
            let law = failure.kind;
            if found.insert((
                law.clone(),
                failure
                    .schedule
                    .commands
                    .iter()
                    .map(Command::to_text)
                    .collect::<Vec<_>>(),
                app as u16,
            )) && !{
                let commands = &failure.schedule.commands;
                let pair = records::verdict_pair(&harness, app, PressMode::Synchronous, commands);
                table
                    .iter()
                    .any(|row| row.records_failure(app, &law, commands, pair.as_deref()))
            } {
                let text = failure.schedule.to_text();
                let key = (app as u16, law);
                let entry = unrecorded
                    .entry(key)
                    .or_insert_with(|| (0, text.clone(), failure.detail.clone()));
                entry.0 += 1;
                if text.len() < entry.1.len() {
                    entry.1 = text;
                    entry.2 = failure.detail;
                }
            }
        }
    }
    for ((app, law), (count, schedule, detail)) in &unrecorded {
        println!("Unrecorded {app} {law} ({count}): {detail}\n{schedule}");
    }
    println!(
        "Engine {total:?}, runner {runner_total:?}, {} distinct failing histories, {:.3}s",
        found.len(),
        started.elapsed().as_secs_f64()
    );
    assert!(total.0 >= 2_000 && total.1 >= 3_000);
    assert!(
        unrecorded.is_empty(),
        "{} unrecorded fixture and law pairs",
        unrecorded.len()
    );
}

fn post(owner: u64) -> Command {
    Command::Call {
        call: Call::Posted,
        owner,
        action: 0,
    }
}

fn reply(ticket: u64) -> Command {
    Command::Deliver {
        ticket,
        completion: Completion {
            sequence: 0,
            answer: Answer::Value(1),
        },
    }
}

#[test]
fn search_rejects_a_wrong_eighth_counter_post() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let corpus = Corpus {
        harness: &harness,
        app,
    };
    let command = Command::Call {
        call: Call::Posted,
        owner: 3,
        action: 4,
    };
    let commands = [app.setup(), vec![command; 8]].concat();
    assert!(corpus.probe(commands.clone(), 0, None).is_empty());
    let index = commands.len() - 1;
    let failures = corpus.probe(commands.clone(), 0, Some((index, Verdict::QueueFull)));
    assert!(
        failures.iter().any(|failure| {
            failure.kind == "press verdict"
                && failure.schedule.commands == commands
                && failure
                    .detail
                    .contains("engine reported QueueFull, expected Queued")
        }),
        "the eighth Counter post must report the seeded QueueFull"
    );
}

#[test]
fn search_rejects_a_wrong_timer_post_after_drain() {
    let app = Fixture::Timer;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let corpus = Corpus {
        harness: &harness,
        app,
    };
    let commands = [app.setup(), vec![post(3)]].concat();
    let index = commands.len() - 1;
    assert!(corpus.probe(commands.clone(), index, None).is_empty());
    let failures = corpus.probe(commands.clone(), index, Some((index, Verdict::QueueFull)));
    assert!(
        failures.iter().any(|failure| {
            failure.kind == "press verdict"
                && failure.schedule.commands == commands
                && failure
                    .detail
                    .contains("engine reported QueueFull, expected Queued")
        }),
        "the Timer post after the drain must report the seeded QueueFull"
    );
}

#[test]
fn search_attributes_full_queue_press_equivalence_to_its_cell() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let corpus = Corpus {
        harness: &harness,
        app,
    };
    for suspended in [false, true] {
        let mut commands = [app.setup(), vec![post(3); press::ENGINE_CAPACITY]].concat();
        if suspended {
            commands.push(Command::Suspend);
        }
        commands.push(Command::Call {
            call: Call::Sync(SyncCall::Press),
            owner: 3,
            action: 0,
        });
        let failures = corpus.probe(commands.clone(), 0, None);
        let kinds: Vec<_> = failures
            .iter()
            .filter(|failure| failure.schedule.commands == commands)
            .map(|failure| failure.kind.as_str())
            .collect();
        assert_eq!(
            kinds,
            [format!("press verdict/{}", press::SYNC_GAP)],
            "suspended={suspended}"
        );
        let index = commands.len() - 1;
        let failures = corpus.probe(commands.clone(), index, Some((index, Verdict::Idle)));
        assert!(
            failures.iter().any(|failure| {
                failure.kind == "PressEquivalence" && failure.schedule.commands == commands
            }),
            "a different verdict pair still leaves the law failure visible"
        );
    }
}

#[test]
fn fixture_controls_take_the_representable_families() {
    let app = Fixture::RetiredReply;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut subject = harness.subject(PressMode::Posted);
    for command in app.setup() {
        subject.try_step(command).unwrap();
    }
    subject
        .try_step(Command::Create {
            parent: 2,
            kind: OwnerKind::Argument,
            key: 4,
        })
        .unwrap();
    assert_eq!(subject.try_step(post(4)).unwrap().verdict, Verdict::Queued);
    assert_eq!(subject.not_driven(), None);
    assert_eq!(
        subject.try_step(Command::Drain).unwrap().verdict,
        Verdict::Accepted
    );
    assert_eq!(
        subject.try_step(Command::Drop(1)).unwrap().verdict,
        Verdict::Accepted
    );
    assert_eq!(
        subject.try_step(reply(1)).unwrap().verdict,
        Verdict::Cancelled
    );
    assert_eq!(subject.try_step(reply(2)).unwrap().observation.state[&0], 1);

    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut subject = harness.subject(PressMode::Synchronous);
    for command in app.setup() {
        subject.try_step(command).unwrap();
    }
    assert_eq!(subject.try_step(post(3)).unwrap().verdict, Verdict::Queued);
    let response = subject
        .try_step(Command::Call {
            call: Call::Sync(SyncCall::Press),
            owner: 3,
            action: 4,
        })
        .unwrap();
    assert_eq!(response.verdict, Verdict::Accepted);
    assert_eq!(response.observation.state[&0], 12);
    assert_eq!(
        subject.try_step(Command::Drain).unwrap().verdict,
        Verdict::Idle
    );
}

#[test]
fn press_mode_keeps_refusal_and_queue_in_lockstep() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let press = Command::Call {
        call: Call::Sync(SyncCall::Press),
        owner: 3,
        action: 0,
    };

    // Posted mode queues Sync(Press) until Drain, consuming RefuseNext once.
    let mut posted = harness.subject(PressMode::Posted);
    for command in app.setup() {
        posted.try_step(command).unwrap();
    }
    posted.try_step(Command::RefuseNext).unwrap();
    let queued = posted.try_step(press.clone()).unwrap();
    assert_eq!(queued.verdict, Verdict::Queued);
    assert_eq!(queued.observation.queued, vec![(3, 0)]);
    assert!(queued.observation.refuse_next);
    let drained = posted.try_step(Command::Drain).unwrap();
    assert_eq!(drained.verdict, Verdict::CommitRefused);
    assert!(!drained.observation.refuse_next);
    assert_eq!(drained.observation.state[&0], 0);
    posted.try_step(post(3)).unwrap();
    let next = posted.try_step(Command::Drain).unwrap();
    assert_eq!(next.verdict, Verdict::Accepted);
    assert_eq!(next.observation.state[&0], 1);

    // Synchronous mode runs Sync(Press) immediately and consumes RefuseNext once.
    let mut sync = harness.subject(PressMode::Synchronous);
    for command in app.setup() {
        sync.try_step(command).unwrap();
    }
    sync.try_step(Command::RefuseNext).unwrap();
    let refused = sync.try_step(press.clone()).unwrap();
    assert_eq!(refused.verdict, Verdict::CommitRefused);
    assert!(!refused.observation.refuse_next);
    assert!(refused.observation.queued.is_empty());
    sync.try_step(post(3)).unwrap();
    let next = sync.try_step(Command::Drain).unwrap();
    assert_eq!(next.verdict, Verdict::Accepted);
    assert_eq!(next.observation.state[&0], 1);

    // Repeated synchronous presses leave no stale queued turns in the witness model.
    let mut sync = harness.subject(PressMode::Synchronous);
    for command in app.setup() {
        sync.try_step(command).unwrap();
    }
    for expected in 1..=9 {
        let step = sync.try_step(press.clone()).unwrap();
        assert_eq!(step.verdict, Verdict::Accepted);
        assert_eq!(step.observation.state[&0], expected);
        assert!(step.observation.queued.is_empty());
    }
    let idle = sync.try_step(Command::Drain).unwrap();
    assert_eq!(idle.verdict, Verdict::Idle);
    assert!(idle.records[0].proposal.writes.is_empty());
}

#[test]
fn checked_subject_enforces_model_laws_on_schedules_with_sync_press() {
    use exact_engine_api::*;
    use exact_explore::Law;
    use exact_explore_engine::{Shipping, open};
    use exact_model::Schedule;

    struct RefusingRun(Shipping);

    impl RefusingRun {
        fn open(plan: &[u8], session: u64) -> Self {
            Self(open(plan, session))
        }
    }

    impl Engine for RefusingRun {
        type Capability = <Shipping as Engine>::Capability;
        fn info(capability: &Self::Capability) -> CapabilityInfo {
            <Shipping as Engine>::info(capability)
        }
        fn post(&mut self, event: Event) -> Verdict {
            self.0.post(event)
        }
        fn run(&mut self) -> Verdict {
            let verdict = self.0.run();
            if verdict == Verdict::Accepted {
                Verdict::AppRefused
            } else {
                verdict
            }
        }
        fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
            self.0.sync(question)
        }
        fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
            self.0.deliver(capability, reply)
        }
        fn take_work(&mut self) -> Vec<exact_engine_api::Work<Self::Capability>> {
            self.0.take_work()
        }
        fn take_cancelled(&mut self) -> Vec<Ticket> {
            self.0.take_cancelled()
        }
        fn resize(&mut self, viewport: Viewport) -> Verdict {
            self.0.resize(viewport)
        }
        fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
            self.0.acknowledge(shown)
        }
        fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
            self.0.refuse(shown)
        }
        fn take_revision(&mut self) -> Result<Option<exact_scene::Revision>, String> {
            self.0.take_revision()
        }
        fn open(&mut self, url: &str) -> Result<String, Refusal> {
            self.0.open(url)
        }
        fn url(&self) -> String {
            self.0.url()
        }
        fn turns(&self, from: u64) -> Vec<Turn> {
            self.0.turns(from)
        }
    }

    impl ShownInputs for RefusingRun {
        fn shown_identity(&mut self) -> ShownIdentity {
            self.0.shown_identity()
        }
        fn post_shown(
            &mut self,
            id: ShownIdentity,
            revision: u64,
            generation: u32,
            input: impl Into<exact_engine_api::ShownInput>,
        ) -> Verdict {
            self.0.post_shown(id, revision, generation, input)
        }
    }

    impl Calls for RefusingRun {
        fn take_calls(&mut self) -> Vec<exact_engine_api::Call<Self::Capability>> {
            self.0.take_calls()
        }
    }

    impl Deadlines for RefusingRun {
        fn live_clock(&mut self, now: Box<dyn FnMut() -> f64>) -> Verdict {
            self.0.live_clock(now)
        }
        fn deadline(&self) -> Option<Deadline> {
            self.0.deadline()
        }
        fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
            self.0.armed_deadline()
        }
        fn post_deadline(&mut self, arm: ArmedDeadline, now: f64) -> Verdict {
            self.0.post_deadline(arm, now)
        }
    }

    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let schedule = Schedule {
        scenario: app as u16,
        seed: 0,
        commands: [
            app.setup(),
            vec![
                Command::Call {
                    call: exact_model::Call::Sync(SyncCall::Press),
                    owner: 3,
                    action: 0,
                },
                Command::Drain,
            ],
        ]
        .concat(),
    };
    let (clean, _) = records::checked_subject(&harness, &schedule).unwrap();
    assert_eq!(clean, None);
    let (fault, _) = records::checked_subject_on(
        &|mode| harness.subject_with(mode, RefusingRun::open),
        &schedule,
    )
    .unwrap();
    let failure = fault.expect("checked_subject must run model laws when Sync(Press) is present");
    assert_eq!(failure.law, Law::CommitVerdict);
}

#[test]
fn unsupported_lifecycle_and_stream_steps_leave_explorer_records_unchanged() {
    for (app, command, why) in [
        (
            Fixture::RetiredReply,
            Command::Life {
                owner: 3,
                life: Life::HiddenPaused,
            },
            "pause",
        ),
        (Fixture::Timer, Command::Reload, "reload"),
        (Fixture::Subscription, reply(1), "stream"),
    ] {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        let mut subject = harness.subject(PressMode::Posted);
        for command in app.setup() {
            subject.try_step(command).unwrap();
        }
        let before = subject.observe();
        let records = subject.records();
        assert!(subject.try_step(command).unwrap_err().lacks.contains(why));
        assert_eq!(subject.observe(), before);
        assert_eq!(subject.records(), records);
    }
}

#[test]
fn recorded_press_schedules_and_controls_reproduce() {
    use Verdict::{Accepted, QueueFull, Queued, Suspended};

    let table = records::contracts();
    for (name, mode, class, pairs, control) in [
        (
            press::CAPACITY,
            PressMode::Posted,
            "interface-coarser-than-model",
            &[(QueueFull, Queued)][..],
            Queued,
        ),
        (
            press::SYNC_GAP,
            PressMode::Synchronous,
            "boundary-gap",
            &[
                (Accepted, QueueFull),
                (Queued, QueueFull),
                (Queued, Suspended),
            ],
            Accepted,
        ),
    ] {
        let row = table.iter().find(|row| row.name == name).expect(name);
        assert_eq!(row.class, class, "{name}");
        let fixtures = if name == press::CAPACITY {
            &[Fixture::Counter, Fixture::MutationRefetch, Fixture::Overlap][..]
        } else {
            &[Fixture::Counter, Fixture::Overlap][..]
        };
        assert_eq!(row.fixtures, fixtures, "{name}");
        assert_eq!(row.schedules().count(), pairs.len(), "{name}");
        for &app in &row.fixtures {
            let prepared = Prepared::compile(app).unwrap();
            let harness = Harness::new(&prepared).unwrap();
            for (tail, expected, verdicts) in row
                .schedules()
                .zip(pairs.iter().copied())
                .map(|(tail, pair)| (tail, Some(name), pair))
                .chain([(row.control.as_str(), None, (control, control))])
            {
                let mut engine = harness.subject(mode);
                let mut model = Model::new(app, 100, mode);
                let commands = row.commands(app, tail);
                let (last, prefix) = commands.split_last().expect(name);
                for command in prefix {
                    engine.try_step(command.clone()).unwrap();
                    model.step(command.clone());
                }
                let before = engine.observe();
                let model_before = model.observe();
                let actual = engine.try_step(last.clone()).unwrap().verdict;
                assert_eq!(engine.not_driven(), None, "{name}");
                let model = model.step(last.clone()).verdict;
                assert_eq!((model, actual), verdicts, "{app:?} {name}: {tail}");
                let Command::Call { call, .. } = *last else {
                    panic!("{name}: expected a press")
                };
                assert_eq!(
                    press::compare(mode, call, &model_before, &before, model, actual)
                        .map(|cell| cell.map(press::Cell::name)),
                    Ok(expected),
                    "{app:?} {name}"
                );
                if tail == row.schedule {
                    assert_eq!(
                        row.difference.as_deref(),
                        Some(format!("verdict/{model:?}/{actual:?}").as_str()),
                        "{name}"
                    );
                }
            }
        }
    }
}
