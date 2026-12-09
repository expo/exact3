use exact_model::{DoorSubject, Model, PressMode, Schedule, fixtures::Fixture};
use exact_plan::Plan;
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

    pub fn source(app: Fixture) -> &'static str {
        match app {
            Fixture::Counter => include_str!("../apps/counter.contract"),
            Fixture::RetiredReply => include_str!("../apps/retired-reply.contract"),
            Fixture::MutationRefetch => include_str!("../apps/mutation-refetch.contract"),
            Fixture::Overlap => include_str!("../apps/overlap.contract"),
            Fixture::Subscription => include_str!("../apps/subscription.contract"),
            Fixture::Timer => include_str!("../apps/timer.contract"),
            Fixture::Durable => include_str!("../apps/durable.contract"),
            Fixture::RefusedCommit => include_str!("../apps/refused-commit.contract"),
            Fixture::Unrecoverable => include_str!("../apps/unrecoverable.contract"),
            Fixture::DurableOrdered => include_str!("../apps/durable-ordered.contract"),
        }
    }

    pub fn subject_id(&self) -> u16 {
        self.app as u16
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }
}

const STREAM_REGRESSIONS: [(&str, &str, &str); 2] = [
    (
        "stream-skips-sequence",
        include_str!("../tests/streams/stream-skips-sequence.schedule"),
        include_str!("../tests/streams/stream-skips-sequence.control"),
    ),
    (
        "stream-repeats-sequence",
        include_str!("../tests/streams/stream-repeats-sequence.schedule"),
        include_str!("../tests/streams/stream-repeats-sequence.control"),
    ),
];

/// Retained findings and stream regressions used by replay checks.
pub fn catalogue_replays() -> Result<Vec<(String, HostPolicy, Schedule, Schedule)>, String> {
    let table: toml::Value = include_str!("../known.toml")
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

/// Breadth-first histories from the explorer's own alphabet, without stopping at a finding.
pub fn schedules(prepared: &Prepared, bound: usize) -> Vec<Schedule> {
    let app = prepared.app;
    let mut histories = vec![app.setup()];
    let mut out = vec![];
    for _ in 0..bound {
        let mut next = vec![];
        for commands in histories {
            let mut model = Model::new(app, 100, PressMode::Posted);
            for command in &commands {
                model.step(command.clone());
            }
            for command in exact_explore::alphabet(&model.observe(), app) {
                let mut commands = commands.clone();
                commands.push(command);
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
