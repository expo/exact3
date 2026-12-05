#[allow(dead_code)]
#[path = "search/press.rs"]
mod press;

use exact_explore_engine::Prepared;
use exact_explore_engine::{Harness, Subject};
use exact_model::{
    Call, Command, DoorSubject, Model, PressMode, Response, SyncCall,
    Verdict::{self, Accepted, Idle, QueueFull, Queued, Suspended},
    fixtures::Fixture,
};
use press::{CAPACITY, ENGINE_CAPACITY, MODEL_CAPACITY, SYNC_GAP};

const SYNC: Call = Call::Sync(SyncCall::Press);
const FIXTURES: [(Fixture, u16, u16); 3] = [
    (Fixture::Counter, 0, 4),
    (Fixture::MutationRefetch, 2, 2),
    (Fixture::Overlap, 2, 2),
];

fn press(call: Call, action: u16) -> Command {
    Command::Call {
        call,
        owner: 3,
        action,
    }
}

struct Run<'a> {
    app: Fixture,
    mode: PressMode,
    engine: Subject<'a>,
    model: Model<Fixture>,
}

impl<'a> Run<'a> {
    fn new(harness: &'a Harness, app: Fixture, mode: PressMode) -> Self {
        let mut engine = harness.subject(mode);
        let mut model = Model::new(app, 100, mode);
        for command in app.setup() {
            engine.try_step(command.clone()).unwrap();
            model.step(command);
        }
        Self {
            app,
            mode,
            engine,
            model,
        }
    }

    fn step(&mut self, command: Command) -> (Response, Response) {
        let engine = self.engine.try_step(command.clone()).unwrap();
        assert_eq!(self.engine.not_driven(), None, "{:?} {command:?}", self.app);
        (engine, self.model.step(command))
    }

    fn fill(&mut self, action: u16, count: usize) {
        assert_eq!(self.posts(action, count, |_, verdict| verdict), Ok(()));
    }

    fn posts(
        &mut self,
        action: u16,
        count: usize,
        report: impl Fn(usize, Verdict) -> Verdict,
    ) -> Result<(), String> {
        for attempt in 1..=count {
            let before = self.engine.observe();
            let model_before = self.model.observe();
            let (engine, model) = self.step(press(Call::Posted, action));
            let record = press::compare(
                self.mode,
                Call::Posted,
                &model_before,
                &before,
                model.verdict,
                report(attempt, engine.verdict),
            )
            .map_err(|error| format!("posted press {attempt}: {error}"))?;
            assert_eq!(
                record.map(press::Cell::name),
                (MODEL_CAPACITY + 1..=ENGINE_CAPACITY)
                    .contains(&attempt)
                    .then_some(CAPACITY),
                "posted press {attempt}"
            );
            assert_eq!(
                model.verdict,
                if attempt <= MODEL_CAPACITY {
                    Queued
                } else {
                    QueueFull
                }
            );
            for (response, capacity) in [(&engine, ENGINE_CAPACITY), (&model, MODEL_CAPACITY)] {
                assert_eq!(
                    response.observation.queued,
                    vec![(3, action); attempt.min(capacity)]
                );
                assert_eq!(response.observation.state[&0], 0);
            }
        }
        Ok(())
    }

    fn change_activity(&mut self, command: Command) {
        let (engine, model) = self.step(command);
        assert_eq!((engine.verdict, model.verdict), (Accepted, Accepted));
    }

    fn probe(
        &mut self,
        action: u16,
        expected_record: Option<&str>,
        verdicts: (Verdict, Verdict),
    ) -> (Response, Response) {
        let before = self.engine.observe();
        let model_before = self.model.observe();
        let (engine, model) = self.step(press(SYNC, action));
        assert_eq!(
            press::compare(
                self.mode,
                SYNC,
                &model_before,
                &before,
                model.verdict,
                engine.verdict
            )
            .map(|cell| cell.map(press::Cell::name)),
            Ok(expected_record),
            "{:?} {:?} {:?}, {} queued, suspended {}",
            expected_record,
            self.app,
            self.mode,
            before.queued.len(),
            before.suspended
        );
        assert_eq!(
            (engine.verdict, model.verdict),
            verdicts,
            "{expected_record:?}"
        );
        (engine, model)
    }

    fn drain(&mut self, engine_count: usize, model_count: usize, settled: (i64, i64)) {
        for turn in 0..=engine_count.max(model_count) {
            let (engine, model) = self.step(Command::Drain);
            for (response, count) in [(&engine, engine_count), (&model, model_count)] {
                assert_eq!(response.verdict, if turn < count { Accepted } else { Idle });
                assert_eq!(
                    response.observation.queued.len(),
                    count.saturating_sub(turn + 1)
                );
            }
        }
        assert_eq!(
            (
                self.engine.observe().state[&0],
                self.model.observe().state[&0]
            ),
            settled
        );
    }

    fn values(&self, counter: (i64, i64)) -> (i64, i64) {
        if self.app == Fixture::Counter {
            counter
        } else {
            (0, 0)
        }
    }
}

#[test]
fn posted_press_queue_capacity() {
    for (app, post, sync) in FIXTURES {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        for mode in [PressMode::Posted, PressMode::Synchronous] {
            let mut run = Run::new(&harness, app, mode);
            run.fill(post, ENGINE_CAPACITY + 1);
            run.drain(ENGINE_CAPACITY, MODEL_CAPACITY, run.values((16, 8)));
        }
        for suspended in [false, true] {
            for queued in [MODEL_CAPACITY, ENGINE_CAPACITY] {
                let mut run = Run::new(&harness, app, PressMode::Posted);
                run.fill(post, queued);
                if suspended {
                    run.change_activity(Command::Suspend);
                }
                let room = queued == MODEL_CAPACITY;
                run.probe(
                    sync,
                    room.then_some(CAPACITY),
                    (if room { Queued } else { QueueFull }, QueueFull),
                );
                if suspended {
                    run.change_activity(Command::Resume);
                }
                let (count, value) = if room { (9, 82) } else { (16, 16) };
                run.drain(count, MODEL_CAPACITY, run.values((value, 8)));
            }
        }
    }
}

#[test]
fn no_synchronous_press_receiver_at_capacity() {
    for (app, post, sync) in FIXTURES {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        for suspended in [false, true] {
            let mut run = Run::new(&harness, app, PressMode::Synchronous);
            run.fill(post, ENGINE_CAPACITY);
            if suspended {
                run.change_activity(Command::Suspend);
            }
            let before = run.engine.observe();
            let (engine, model) = run.probe(
                sync,
                Some(SYNC_GAP),
                (QueueFull, if suspended { Queued } else { Accepted }),
            );
            assert_eq!(engine.observation, before, "{SYNC_GAP}");
            let remaining = if suspended {
                assert!(model.waited.is_empty(), "{SYNC_GAP}");
                assert_eq!(
                    model.observation.queued.last(),
                    Some(&(3, sync)),
                    "{SYNC_GAP}"
                );
                run.change_activity(Command::Resume);
                MODEL_CAPACITY + 1
            } else {
                assert_eq!(model.waited.len(), MODEL_CAPACITY, "{SYNC_GAP}");
                assert!(model.observation.queued.is_empty(), "{SYNC_GAP}");
                0
            };
            run.drain(ENGINE_CAPACITY, remaining, run.values((16, 82)));
        }
        let mut control = Run::new(&harness, app, PressMode::Synchronous);
        control.fill(post, MODEL_CAPACITY);
        let (_, model) = control.probe(sync, None, (Accepted, Accepted));
        assert_eq!(model.waited.len(), MODEL_CAPACITY);
        control.drain(0, 0, control.values((82, 82)));
    }
}

#[test]
fn no_synchronous_press_receiver_while_suspended_with_room() {
    for (app, post, sync) in FIXTURES {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        for queued in [0, MODEL_CAPACITY] {
            let mut run = Run::new(&harness, app, PressMode::Synchronous);
            run.fill(post, queued);
            run.change_activity(Command::Suspend);
            let (engine, model) = run.probe(sync, Some(SYNC_GAP), (Suspended, Queued));
            assert_eq!(
                engine.observation.queued, model.observation.queued,
                "{SYNC_GAP}"
            );
            assert_eq!(engine.observation.queued.len(), queued + 1, "{SYNC_GAP}");
            let (held_engine, held_model) = run.step(Command::Drain);
            assert_eq!(
                (held_engine.verdict, held_model.verdict),
                (Suspended, Suspended),
                "{SYNC_GAP}"
            );
            assert_eq!(held_engine.observation, engine.observation, "{SYNC_GAP}");
            assert_eq!(held_model.observation, model.observation, "{SYNC_GAP}");
            run.change_activity(Command::Resume);
            let value = queued as i64 * 10 + 2;
            run.drain(queued + 1, queued + 1, run.values((value, value)));
        }
    }
}

#[test]
fn a_false_admission_verdict_is_refused_at_the_engine_limit() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut run = Run::new(&harness, app, PressMode::Posted);
    let error = run
        .posts(0, ENGINE_CAPACITY + 1, |attempt, actual| {
            if attempt == ENGINE_CAPACITY + 1 {
                assert_eq!(actual, QueueFull);
                Queued
            } else {
                actual
            }
        })
        .unwrap_err();
    assert_eq!(
        error,
        "posted press 17: press verdict: engine reported Queued, expected QueueFull (model QueueFull, model queue 8, engine queue 16)"
    );
    println!("seed refused: {error}");
}

#[test]
fn a_false_refusal_at_the_model_limit_is_refused_by_record_name() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut run = Run::new(&harness, app, PressMode::Posted);
    let error = run
        .posts(0, MODEL_CAPACITY + 1, |attempt, actual| {
            if attempt == MODEL_CAPACITY + 1 {
                assert_eq!(actual, Queued);
                QueueFull
            } else {
                actual
            }
        })
        .unwrap_err();
    assert_eq!(
        error,
        "posted press 9: posted-press-queue-capacity: engine reported QueueFull, expected Queued (model QueueFull, model queue 8, engine queue 8)"
    );
    println!("seed refused: {error}");
}
