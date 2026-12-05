pub use crate::records::press;

use crate::records::{findings, inspect_subject, replayed};
use exact_explore::{Exploration, Failure, Law, alphabet};
use exact_explore_engine::{CannotTake, Harness, Subject};
use exact_model::{
    Call, Command, DoorSubject, Model, PressMode, Schedule, Verdict, fixtures::Fixture,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const BOUND: usize = 2;
pub const SEED: u64 = 4660;
pub const STEPS: usize = 80;

pub struct Search {
    pub exhaustive: Exploration,
    pub seeded: Exploration,
    pub unavailable: BTreeSet<CannotTake>,
    pub differences: Vec<Difference>,
    pub compared: usize,
    pub not_compared: BTreeMap<&'static str, usize>,
    #[allow(dead_code)] // Read by the family table only.
    pub outcomes: Vec<Outcome>,
}

pub struct Difference {
    pub kind: String,
    pub detail: String,
    pub schedule: Schedule,
}

/// What one candidate schedule did: refused at a step's index, found a difference
/// (with the schedule up to that step), or matched with the adapter's
/// reason when its last step supplied only the witness, and whether the shared
/// laws replayed it.
#[allow(dead_code)] // Read by the family table only.
#[derive(Clone)]
pub enum Outcome {
    Refused(Vec<Command>, usize, CannotTake),
    Differs(Vec<Command>, String, Vec<Command>, LastStep),
    Matched(Vec<Command>, Option<&'static str>, bool),
}

#[allow(dead_code)] // Read by the family table.
#[derive(Clone, Copy)]
pub enum LastStep {
    Driven,
    Witness,
    Refused(usize),
}

pub struct Corpus<'a> {
    pub harness: &'a Harness,
    pub app: Fixture,
}

impl Corpus<'_> {
    pub fn search(&self) -> Search {
        self.search_from(roots(self.app))
    }

    /// Explore the same bounded alphabet from a specified transition family.
    pub fn search_from(&self, roots: Vec<Vec<Command>>) -> Search {
        let mut runs = Runs::new(self.app);
        let exhaustive = self.enumerate(&roots, &mut runs);
        let seeded = self.seeded(&roots[0], &mut runs);
        Search {
            exhaustive,
            seeded,
            unavailable: runs.unavailable,
            differences: runs.failures,
            compared: runs.compared,
            not_compared: runs.not_compared,
            outcomes: runs.outcomes,
        }
    }

    #[allow(dead_code)] // Used by the search regressions.
    pub fn probe(
        &self,
        commands: Vec<Command>,
        new_from: usize,
        verdict: Option<(usize, Verdict)>,
    ) -> Vec<Difference> {
        let mut runs = Runs::new(self.app);
        self.check(&mut runs, commands, 0, new_from, verdict);
        runs.failures
    }

    fn check(
        &self,
        runs: &mut Runs,
        commands: Vec<Command>,
        seed: u64,
        new_from: usize,
        verdict: Option<(usize, Verdict)>,
    ) -> Option<Subject<'_>> {
        let schedule = self.schedule(commands, seed);
        let mode = PressMode::Synchronous;
        let mut model = Model::new(self.app, 100, mode);
        let mut reached = 0;
        let mut last = None;
        let mut presses = Vec::new();
        let inspected =
            inspect_subject(self.harness, &schedule, |index, before, subject, actual| {
                let command = &schedule.commands[index];
                let call = press::call(command);
                let model_before = call.map(|_| model.observe());
                let expected = model.step(command.clone()).verdict;
                reached = index + 1;
                last = subject.not_driven();
                if let Some(call) = call {
                    if let Some(why) = last {
                        *runs.not_compared.entry(why).or_default() += 1;
                        return;
                    }
                    runs.compared += 1;
                    let actual = verdict
                        .filter(|(at, _)| *at == index)
                        .map_or(actual, |(_, v)| v);
                    let (cell, detail) = match press::compare(
                        mode,
                        call,
                        &model_before.expect("press observation"),
                        before,
                        expected,
                        actual,
                    ) {
                        Ok(None) => return,
                        Ok(Some(cell)) if runs.press_records.contains(cell.name()) => {
                            (Some(cell), format!("model {expected:?}, engine {actual:?}"))
                        }
                        Ok(Some(cell)) => (
                            None,
                            format!(
                                "model {expected:?}, engine {actual:?}; {} does not list {:?}",
                                cell.name(),
                                self.app
                            ),
                        ),
                        Err(detail) => (None, detail),
                    };
                    presses.push((index, cell, detail));
                }
            });
        let (law, subject) = match inspected {
            Ok((failure, subject)) => (failure, Some(subject)),
            Err((index, reason)) => {
                runs.refuse(schedule.commands.clone(), index, reason);
                (None, None)
            }
        };

        // The shared law returns QueueFull as an equivalence failure before it
        // checks settlement. Only the same checked full-queue cell explains it.
        let mut attributed = None;
        let mut differences = Vec::new();
        if let Some(failure) = law {
            let index = failure.schedule.commands.len() - 1;
            if failure.law == Law::PressEquivalence
                && presses
                    .iter()
                    .any(|(at, cell, _)| *at == index && cell.is_some_and(press::Cell::full_sync))
            {
                attributed = Some(index);
            } else {
                differences.push((
                    false,
                    Difference {
                        kind: format!("{:?}", failure.law),
                        detail: failure.detail,
                        schedule: failure.schedule,
                    },
                ));
            }
        }
        // A recorded cell in the steps this candidate inherits was reported with
        // the shorter candidate. It still makes this one differ in the table.
        let inherited = presses
            .iter()
            .filter(|(index, cell, _)| {
                cell.is_some() && *index < new_from && attributed != Some(*index)
            })
            .map(|(index, cell, _)| (*index, cell.expect("recorded cell").name()))
            .next_back();
        for (index, cell, detail) in presses {
            if cell.is_none() || index >= new_from || attributed == Some(index) {
                let kind = cell.map_or_else(
                    || "press verdict".into(),
                    |cell| format!("press verdict/{}", cell.name()),
                );
                differences.push((
                    cell.is_some(),
                    Difference {
                        kind,
                        detail,
                        schedule: self.schedule(schedule.commands[..=index].to_vec(), seed),
                    },
                ));
            }
        }
        // A candidate has one outcome for the family table. Keep every
        // difference in the search report and use the last recorded cell on
        // the candidate unless there is an unrecorded difference or a law.
        let open = differences.iter().find(|(recorded, _)| !recorded);
        if let Some((_, difference)) = open.or_else(|| differences.last())
            && subject.is_some()
        {
            let step = if reached < schedule.commands.len() {
                LastStep::Refused(reached)
            } else if last.is_some() {
                LastStep::Witness
            } else {
                LastStep::Driven
            };
            runs.outcomes.push(Outcome::Differs(
                schedule.commands.clone(),
                difference.kind.clone(),
                difference.schedule.commands.clone(),
                step,
            ));
        } else if let (Some((index, name)), true) = (inherited, subject.is_some()) {
            let step = if last.is_some() {
                LastStep::Witness
            } else {
                LastStep::Driven
            };
            runs.outcomes.push(Outcome::Differs(
                schedule.commands.clone(),
                format!("press verdict/{name}"),
                schedule.commands[..=index].to_vec(),
                step,
            ));
        } else if subject.is_some() {
            let replayed = replayed(self.harness, &schedule.commands);
            runs.outcomes
                .push(Outcome::Matched(schedule.commands, last, replayed));
        }
        let keep = open.is_none();
        runs.failures
            .extend(differences.into_iter().map(|(_, difference)| difference));
        subject.filter(|_| keep)
    }

    fn enumerate(&self, roots: &[Vec<Command>], runs: &mut Runs) -> Exploration {
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::new();
        let mut transitions = 0;
        for commands in roots {
            if let Some(subject) = self.check(runs, commands.clone(), 0, 0, None)
                && seen.insert(subject.state_key())
            {
                queue.push_back((commands.clone(), 0, subject));
            }
        }
        while let Some((commands, depth, prefix)) = queue.pop_front() {
            for command in alphabet(&prefix.observe(), self.app) {
                let mut next = commands.clone();
                next.push(command);
                if let Err(reason) = prefix.can_step(next.last().unwrap()) {
                    runs.refuse(next, commands.len(), reason);
                    continue;
                }
                transitions += 1;
                if let Some(subject) = self.check(runs, next.clone(), 0, commands.len(), None)
                    && seen.insert(subject.state_key())
                    && depth + 1 < BOUND
                {
                    queue.push_back((next, depth + 1, subject));
                }
            }
        }
        result(&seen, transitions, BOUND, None)
    }

    fn seeded(&self, root: &[Command], runs: &mut Runs) -> Exploration {
        let mut rng = SEED;
        let mut schedule = self.schedule(root.to_vec(), SEED);
        let mut seen = BTreeSet::new();
        let Some(mut subject) = self.check(runs, root.to_vec(), SEED, 0, None) else {
            return result(&seen, 0, 0, None);
        };
        seen.insert(subject.state_key());
        for index in 0..STEPS {
            let before = subject.observe();
            let choices: Vec<_> = alphabet(&before, self.app)
                .into_iter()
                .filter(|command| match subject.can_step(command) {
                    Ok(()) => true,
                    Err(reason) => {
                        let mut next = schedule.commands.clone();
                        next.push(command.clone());
                        runs.refuse(next, schedule.commands.len(), reason);
                        false
                    }
                })
                .collect();
            if choices.is_empty() {
                return result(&seen, index, index, None);
            }
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            let choice = rng.wrapping_mul(0x2545f4914f6cdd1d) % choices.len() as u64;
            schedule.commands.push(choices[choice as usize].clone());
            match self.check(
                runs,
                schedule.commands.clone(),
                SEED,
                schedule.commands.len() - 1,
                None,
            ) {
                Some(reached) => {
                    subject = reached;
                    seen.insert(subject.state_key());
                }
                None => {
                    schedule.commands.pop();
                }
            }
        }
        result(&seen, STEPS, STEPS, None)
    }

    fn schedule(&self, commands: Vec<Command>, seed: u64) -> Schedule {
        Schedule {
            scenario: self.app as u16,
            seed,
            commands,
        }
    }
}

#[derive(Default)]
struct Runs {
    unavailable: BTreeSet<CannotTake>,
    failures: Vec<Difference>,
    outcomes: Vec<Outcome>,
    compared: usize,
    not_compared: BTreeMap<&'static str, usize>,
    press_records: BTreeSet<String>,
}

impl Runs {
    fn new(app: Fixture) -> Self {
        Self {
            press_records: findings()
                .into_iter()
                .filter(|row| row.fixtures.contains(&app))
                .map(|row| row.name)
                .collect(),
            ..Self::default()
        }
    }

    fn refuse(&mut self, commands: Vec<Command>, index: usize, reason: CannotTake) {
        self.unavailable.insert(reason.clone());
        self.outcomes
            .push(Outcome::Refused(commands, index, reason));
    }
}

fn result(
    seen: &BTreeSet<Vec<u8>>,
    transitions: usize,
    bound: usize,
    failure: Option<Failure>,
) -> Exploration {
    Exploration {
        states: seen.len(),
        transitions,
        bound,
        failure,
    }
}

// Extra roots match the copied runner's checked search.
fn roots(app: Fixture) -> Vec<Vec<Command>> {
    let setup = app.setup();
    let post = |action| Command::Call {
        call: Call::Posted,
        owner: 3,
        action,
    };
    let mut roots = vec![setup.clone()];
    match app {
        Fixture::Counter => roots.push([setup, vec![post(4); press::MODEL_CAPACITY]].concat()),
        Fixture::Durable => {
            let mut model = app.model();
            for command in &setup {
                model.step(command.clone());
            }
            roots.push([setup, vec![Command::End, Command::Restore, Command::End]].concat());
            roots.push(vec![Command::RestoreFrom(Box::new(model.into_durable()))]);
        }
        Fixture::DurableOrdered => {
            roots.push([setup, vec![post(1), Command::Drain, Command::End]].concat())
        }
        Fixture::MutationRefetch => {
            roots.push([setup, vec![Command::Reload, post(1), Command::Drain]].concat())
        }
        _ => {}
    }
    roots
}
