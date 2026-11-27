use crate::records::checked_subject;
use exact_explore::{Exploration, Failure, alphabet};
use exact_explore_engine::{Harness, Subject};
use exact_explore_runner::CannotTake;
use exact_model::{Call, Command, DoorSubject, Schedule, fixtures::Fixture};
use std::collections::{BTreeSet, VecDeque};

pub const BOUND: usize = 2;
pub const SEED: u64 = 4660;
pub const STEPS: usize = 80;

pub struct Search {
    pub exhaustive: Exploration,
    pub seeded: Exploration,
    pub unavailable: BTreeSet<CannotTake>,
    pub roots: Vec<Failure>,
    #[allow(dead_code)] // Read by the family table only.
    pub outcomes: Vec<Outcome>,
}

/// What one candidate schedule did: refused at a step's index, failed a law
/// (with the schedule up to the failing step), or matched with the adapter's
/// reason when its last step supplied only the witness.
#[allow(dead_code)] // Read by the family table only.
#[derive(Clone)]
pub enum Outcome {
    Refused(Vec<Command>, usize, CannotTake),
    Differs(Vec<Command>, String, Vec<Command>),
    Matched(Vec<Command>, Option<&'static str>),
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
        let mut runs = Runs::default();
        let exhaustive = self.enumerate(&roots, &mut runs);
        let seeded = self.seeded(&roots[0], &mut runs);
        Search {
            exhaustive,
            seeded,
            unavailable: runs.unavailable,
            roots: runs.failures,
            outcomes: runs.outcomes,
        }
    }

    fn check(&self, runs: &mut Runs, commands: Vec<Command>, seed: u64) -> Option<Subject<'_>> {
        let schedule = self.schedule(commands, seed);
        match checked_subject(self.harness, &schedule) {
            Err((index, reason)) => runs.refuse(schedule.commands, index, reason),
            Ok((Some(failure), _)) => {
                let law = format!("{:?}", failure.law);
                let failing = failure.schedule.commands.clone();
                runs.outcomes
                    .push(Outcome::Differs(schedule.commands, law, failing));
                runs.failures.push(failure);
            }
            Ok((None, subject)) => {
                let edge = subject.not_driven();
                runs.outcomes
                    .push(Outcome::Matched(schedule.commands, edge));
                return Some(subject);
            }
        }
        None
    }

    fn enumerate(&self, roots: &[Vec<Command>], runs: &mut Runs) -> Exploration {
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::new();
        let mut transitions = 0;
        for commands in roots {
            if let Some(subject) = self.check(runs, commands.clone(), 0)
                && seen.insert(subject.state_key())
            {
                queue.push_back((commands.clone(), 0));
            }
        }
        while let Some((commands, depth)) = queue.pop_front() {
            if depth == BOUND {
                continue;
            }
            let prefix = checked_subject(self.harness, &self.schedule(commands.clone(), 0))
                .expect("accepted frontier")
                .1;
            for command in alphabet(&prefix.observe(), self.app) {
                let mut next = commands.clone();
                next.push(command);
                if let Err(reason) = prefix.can_step(next.last().unwrap()) {
                    runs.refuse(next, commands.len(), reason);
                    continue;
                }
                transitions += 1;
                if let Some(subject) = self.check(runs, next.clone(), 0)
                    && seen.insert(subject.state_key())
                {
                    queue.push_back((next, depth + 1));
                }
            }
        }
        result(&seen, transitions, BOUND, None)
    }

    fn seeded(&self, root: &[Command], runs: &mut Runs) -> Exploration {
        let mut rng = SEED;
        let mut schedule = self.schedule(root.to_vec(), SEED);
        let mut seen = BTreeSet::new();
        let Some(mut subject) = self.check(runs, root.to_vec(), SEED) else {
            return result(&seen, 0, 0, None);
        };
        seen.insert(subject.state_key());
        for index in 0..STEPS {
            let choices: Vec<_> = alphabet(&subject.observe(), self.app)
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
            match self.check(runs, schedule.commands.clone(), SEED) {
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
    failures: Vec<Failure>,
    outcomes: Vec<Outcome>,
}

impl Runs {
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
        Fixture::Counter => roots.push([setup, vec![post(4); 8]].concat()),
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
