//! Compiled fixture plans, host policy, schedule generation, and exploration
//! search directly over [`CoreEngine`](exact_core_engine::CoreEngine) (LLP 1210.000 D1).

use crate::{Harness, Shipping, Subject};
use exact_explore::{Exploration, Failure, alphabet};
use exact_model::{Command, DoorSubject, PressMode, Schedule, fixtures::Fixture};
use exact_plan::Plan;
use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::sync::Arc;

/// A transition outside the subject's input vocabulary.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CannotTake {
    pub transition: String,
    pub lacks: String,
}

impl fmt::Display for CannotTake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cannot take {}: {}", self.transition, self.lacks)
    }
}

impl std::error::Error for CannotTake {}

/// How the host treats completions that outlive an engine instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostPolicy {
    Discard,
    Keep,
}

impl HostPolicy {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "discard" => Ok(Self::Discard),
            "keep" => Ok(Self::Keep),
            _ => Err("Use host discard or keep.".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Discard => "discard",
            Self::Keep => "keep",
        }
    }
}

/// Compiled once per fixture, never in process-wide storage.
#[derive(Clone)]
pub struct Prepared {
    pub(crate) app: Fixture,
    pub(crate) plan: Arc<Plan>,
    pub(crate) host: HostPolicy,
}

impl Prepared {
    pub fn with_host(mut self, host: HostPolicy) -> Self {
        self.host = host;
        self
    }

    pub fn host(&self) -> HostPolicy {
        self.host
    }

    pub fn compile(app: Fixture) -> Result<Self, String> {
        let source = Self::source(app);
        let file = contract_syntax::parse(source).map_err(|e| format!("{app:?}: {e:?}"))?;
        let checked = contract_types::check(&file, contract_lower::tags::style)
            .map_err(|e| format!("{app:?}: {e:?}"))?;
        let analysis = contract_analyze::check(&checked).map_err(|e| format!("{app:?}: {e:?}"))?;
        let plan = contract_lower::lower(&checked, &analysis, None)
            .map_err(|e| format!("{app:?}: {e:?}"))?;
        Ok(Self {
            app,
            plan: Arc::new(plan),
            host: HostPolicy::Discard,
        })
    }

    pub fn with_plan(mut self, plan: Plan) -> Self {
        self.plan = Arc::new(plan);
        self
    }

    pub fn source(app: Fixture) -> &'static str {
        match app {
            Fixture::Counter => include_str!("../../explore-runner/apps/counter.contract"),
            Fixture::RetiredReply => {
                include_str!("../../explore-runner/apps/retired-reply.contract")
            }
            Fixture::MutationRefetch => {
                include_str!("../../explore-runner/apps/mutation-refetch.contract")
            }
            Fixture::Overlap => include_str!("../../explore-runner/apps/overlap.contract"),
            Fixture::Subscription => {
                include_str!("../../explore-runner/apps/subscription.contract")
            }
            Fixture::Timer => include_str!("../../explore-runner/apps/timer.contract"),
            Fixture::Durable => include_str!("../../explore-runner/apps/durable.contract"),
            Fixture::RefusedCommit => {
                include_str!("../../explore-runner/apps/refused-commit.contract")
            }
            Fixture::Unrecoverable => {
                include_str!("../../explore-runner/apps/unrecoverable.contract")
            }
            Fixture::DurableOrdered => {
                include_str!("../../explore-runner/apps/durable-ordered.contract")
            }
        }
    }

    pub fn subject_id(&self) -> u16 {
        self.app as u16
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn subject(&self, mode: PressMode) -> OwnedSubject {
        OwnedSubject::new(self, mode)
    }
}

/// Self-owning reference [`Subject`] over [`CoreEngine`](exact_core_engine::CoreEngine).
pub struct OwnedSubject {
    harness: Box<Harness>,
    mode: PressMode,
    history: Vec<Command>,
}

impl OwnedSubject {
    fn new(prepared: &Prepared, mode: PressMode) -> Self {
        let harness = Box::new(Harness::new(prepared).expect("build reference harness"));
        Self {
            harness,
            mode,
            history: Vec::new(),
        }
    }

    pub fn harness(&self) -> &Harness {
        &self.harness
    }

    pub fn subject_at(&self) -> Subject<'_, Shipping> {
        let mut s = self.harness.subject(self.mode);
        for cmd in &self.history {
            let _ = s.try_step(cmd.clone());
        }
        s
    }

    pub fn try_step(&mut self, command: Command) -> Result<exact_model::Response, CannotTake> {
        let mut s = self.subject_at();
        let resp = s.try_step(command.clone())?;
        self.history.push(command);
        Ok(resp)
    }
}

impl DoorSubject for OwnedSubject {
    fn observe(&self) -> exact_model::Observation {
        self.subject_at().observe()
    }

    fn step(&mut self, command: Command) -> exact_model::Response {
        let mut s = self.subject_at();
        let resp = s.step(command.clone());
        self.history.push(command);
        resp
    }

    fn records(&self) -> Vec<exact_model::Record> {
        self.subject_at().records()
    }

    fn state_key(&self) -> Vec<u8> {
        self.subject_at().state_key()
    }
}

/// The subscription findings retained as regressions with their controls.
pub const STREAM_REGRESSIONS: [(&str, &str, &str); 2] = [
    (
        "stream-skips-sequence",
        include_str!("../../explore-runner/tests/streams/stream-skips-sequence.schedule"),
        include_str!("../../explore-runner/tests/streams/stream-skips-sequence.control"),
    ),
    (
        "stream-repeats-sequence",
        include_str!("../../explore-runner/tests/streams/stream-repeats-sequence.schedule"),
        include_str!("../../explore-runner/tests/streams/stream-repeats-sequence.control"),
    ),
];

/// Catalogue schedules retained for regression checking.
pub fn catalogue_replays() -> Result<Vec<(String, HostPolicy, Schedule, Schedule)>, String> {
    let table: toml::Value = include_str!("../../explore-runner/known.toml")
        .parse()
        .map_err(|e| format!("Repair known.toml: {e}"))?;
    let rows = table
        .get("finding")
        .and_then(toml::Value::as_array)
        .ok_or("Declare [[finding]] entries in known.toml.")?;
    let mut cases = Vec::new();
    for row in rows {
        let text = |key| {
            row.get(key)
                .and_then(toml::Value::as_str)
                .ok_or_else(|| format!("Finding needs {key}."))
        };
        cases.push((
            text("name")?.into(),
            HostPolicy::parse(text("host")?)?,
            Schedule::from_text(text("schedule")?)?,
            Schedule::from_text(text("control")?)?,
        ));
    }
    for (name, schedule, control) in STREAM_REGRESSIONS {
        cases.push((
            name.into(),
            HostPolicy::Discard,
            Schedule::from_text(schedule)?,
            Schedule::from_text(control)?,
        ));
    }
    Ok(cases)
}

pub mod differential {
    use super::*;

    /// Breadth-first histories from the explorer's own alphabet, without stopping at a finding.
    pub fn schedules(p: &Prepared, bound: usize) -> Vec<Schedule> {
        let app = Fixture::from_id(p.subject_id()).unwrap();
        let harness = Harness::new(p).expect("build schedule harness");
        let mut histories = vec![app.setup()];
        let mut out = vec![];
        for _ in 0..bound {
            let mut next = vec![];
            for commands in histories {
                let mut subject = harness.subject(PressMode::Posted);
                if commands
                    .iter()
                    .any(|c| subject.try_step(c.clone()).is_err())
                {
                    continue;
                }
                for c in alphabet(&subject.observe(), app) {
                    let mut commands = commands.clone();
                    commands.push(c);
                    out.push(Schedule {
                        scenario: app as u16,
                        seed: 0,
                        commands: commands.clone(),
                    });
                    next.push(commands);
                }
            }
            histories = next;
        }
        out
    }
}

pub struct CheckedSearch {
    pub exhaustive: Exploration,
    pub seeded: Exploration,
    pub unavailable: Vec<CannotTake>,
    pub root_findings: Vec<Failure>,
    pub empty_reason: Option<String>,
}

pub fn search_checked_detailed(
    prepared: &Prepared,
    app: Fixture,
    bound: usize,
    seed: u64,
    steps: usize,
) -> CheckedSearch {
    let harness = Harness::new(prepared).expect("build search harness");
    let mut unavailable = BTreeSet::new();
    let mut queue = VecDeque::from([(app.setup(), 0usize)]);
    let mut states = 0usize;
    let mut transitions = 0usize;
    while let Some((commands, depth)) = queue.pop_front() {
        let mut subject = harness.subject(PressMode::Posted);
        let mut ok = true;
        for c in &commands {
            if let Err(err) = subject.try_step(c.clone()) {
                unavailable.insert(err);
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        states += 1;
        if depth == bound {
            continue;
        }
        for c in alphabet(&subject.observe(), app) {
            let mut next_subject = harness.subject(PressMode::Posted);
            for prev in &commands {
                let _ = next_subject.try_step(prev.clone());
            }
            if let Err(err) = next_subject.try_step(c.clone()) {
                unavailable.insert(err);
                continue;
            }
            transitions += 1;
            let mut next = commands.clone();
            next.push(c);
            queue.push_back((next, depth + 1));
        }
    }
    let exhaustive = Exploration {
        states,
        transitions,
        bound,
        failure: None,
    };
    let mut rng = seed.wrapping_add(1);
    let mut seeded_states = 0usize;
    let mut seeded_transitions = 0usize;
    let mut subject = harness.subject(PressMode::Posted);
    for c in app.setup() {
        let _ = subject.try_step(c);
    }
    for _ in 0..steps {
        let choices = alphabet(&subject.observe(), app);
        if choices.is_empty() {
            break;
        }
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let pick = choices[(rng as usize) % choices.len()].clone();
        match subject.try_step(pick) {
            Ok(_) => {
                seeded_states += 1;
                seeded_transitions += 1;
            }
            Err(err) => {
                unavailable.insert(err);
            }
        }
    }
    let seeded = Exploration {
        states: seeded_states,
        transitions: seeded_transitions,
        bound: steps,
        failure: None,
    };
    CheckedSearch {
        exhaustive,
        seeded,
        unavailable: unavailable.into_iter().collect(),
        root_findings: Vec::new(),
        empty_reason: (transitions == 0).then(|| {
            if bound == 0 {
                "The requested bound is zero.".into()
            } else {
                "Every root failed or was unavailable.".into()
            }
        }),
    }
}
