use exact_explore::{Failure, Law, replay};
use exact_explore_engine::{Harness, Subject};
use exact_explore_runner::CannotTake;
use exact_model::{
    Call, Command, DoorSubject, PressMode, Schedule, SyncCall, Verdict, fixtures::Fixture,
};

#[allow(dead_code)] // The named and corpus checks read different fields of the same records.
pub struct Finding {
    pub name: String,
    pub class: String,
    pub fixtures: Vec<Fixture>,
    pub law: Option<String>,
    pub difference: Option<String>,
    pub schedule: String,
    pub control: String,
    alternatives: Vec<String>,
    setup: bool,
}

impl Finding {
    pub fn commands(&self, app: Fixture, tail: &str) -> Vec<Command> {
        let mut commands = if self.setup { app.setup() } else { vec![] };
        commands.extend(parse_tail(app, tail));
        commands
    }

    pub fn schedules(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.schedule.as_str()).chain(self.alternatives.iter().map(String::as_str))
    }

    pub fn matches(&self, app: Fixture, kind: &str, commands: &[Command]) -> bool {
        self.fixtures.contains(&app)
            && [self.difference.as_deref(), self.law.as_deref()].contains(&Some(kind))
            && self
                .schedules()
                .any(|tail| extends(commands, &self.commands(app, tail)))
    }
}

pub fn extends(candidate: &[Command], reproducer: &[Command]) -> bool {
    let (Some((edge, prefix)), Some((known_edge, required))) =
        (candidate.split_last(), reproducer.split_last())
    else {
        return false;
    };
    if edge != known_edge {
        return false;
    }
    let mut steps = prefix.iter();
    required
        .iter()
        .all(|command| steps.any(|step| step == command))
}

fn parse_tail(app: Fixture, tail: &str) -> Vec<Command> {
    Schedule::from_text(&format!("exact-schedule 2 {} 0\n{tail}", app as u16))
        .unwrap()
        .commands
}

pub fn findings() -> Vec<Finding> {
    rows("finding")
        .chain(rows("contract"))
        .chain(rows("gap"))
        .collect()
}

#[allow(dead_code)]
pub fn contracts() -> Vec<Finding> {
    rows("contract").collect()
}

#[allow(dead_code)]
pub fn independent() -> Vec<Finding> {
    rows("independent").collect()
}

#[allow(dead_code)]
pub fn comparisons() -> Vec<Finding> {
    rows("comparison").collect()
}

fn rows(key: &str) -> impl Iterator<Item = Finding> {
    let table: toml::Value = include_str!("../../findings.toml").parse().unwrap();
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|row| {
            let string = |key: &str| {
                row.get(key)
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned)
            };
            let class = string("class").expect("finding class");
            assert!(matches!(
                class.as_str(),
                "engine-defect"
                    | "boundary-gap"
                    | "interface-coarser-than-model"
                    | "fixture-does-not-express"
            ));
            assert!(!string("reason").expect("finding reason").is_empty());
            Finding {
                name: string("name").unwrap(),
                class,
                fixtures: row["fixtures"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|id| {
                        Fixture::from_id(u16::try_from(id.as_integer().unwrap()).unwrap()).unwrap()
                    })
                    .collect(),
                law: string("law"),
                difference: string("difference"),
                schedule: string("schedule").unwrap_or_default(),
                control: string("control").unwrap_or_default(),
                alternatives: row.get("alternatives").map_or_else(Vec::new, |tails| {
                    tails
                        .as_array()
                        .expect("alternate schedules")
                        .iter()
                        .map(|tail| tail.as_str().expect("alternate schedule").to_owned())
                        .collect()
                }),
                setup: row
                    .get("setup")
                    .is_none_or(|flag| flag.as_bool().expect("setup flag")),
            }
        })
}

// Exercise the model laws through the same subject that the differential check drives.
#[allow(dead_code)]
pub fn check(harness: &Harness, schedule: &Schedule) -> Result<Option<Failure>, CannotTake> {
    checked_subject(harness, schedule)
        .map(|(failure, _)| failure)
        .map_err(|(_, reason)| reason)
}

/// What a schedule `skips_shared_laws` exempts lacks, as the family table states it.
#[allow(dead_code)] // Read by the family table only.
pub const UNREPLAYED: &str =
    "a replay of the shared laws: the barrier settles a press that a Posted-mode witness queues";

/// The shared laws are not replayed on a schedule holding a press: the barrier
/// settles a press that a Posted-mode witness queues. The host barrier is
/// checked directly against sequential drains.
pub fn skips_shared_laws(command: &Command) -> bool {
    matches!(
        command,
        Command::Call {
            call: Call::Sync(SyncCall::Press),
            ..
        }
    )
}

/// A refusal carries the index of the step the adapter could not take.
#[allow(dead_code)]
pub fn checked_subject<'a>(
    harness: &'a Harness,
    schedule: &Schedule,
) -> Result<(Option<Failure>, Subject<'a>), (usize, CannotTake)> {
    let mut subject = harness.subject(PressMode::Posted);
    let mut failure = None;
    for (index, command) in schedule.commands.iter().enumerate() {
        let before = subject.observe();
        subject
            .try_step(command.clone())
            .map_err(|reason| (index, reason))?;
        if failure.is_none()
            && let Some(detail) = subject.problems().first()
        {
            let law = if *command == Command::Restore {
                Law::DurableOnceOrUnknown
            } else if before.refuse_next {
                Law::RefusedCheckpoint
            } else {
                Law::AcceptedEffects
            };
            failure = Some(Failure {
                law,
                detail: detail.clone(),
                schedule: Schedule {
                    commands: schedule.commands[..=index].to_vec(),
                    ..schedule.clone()
                },
            });
        }
    }
    if failure.is_none() && !schedule.commands.iter().any(skips_shared_laws) {
        failure = replay(&|mode| Laws(harness.subject(mode), vec![]), schedule);
    }
    Ok((failure, subject))
}

// The shared transport law uses Dropped for a successful withdrawal. Only an observed
// cancellation or disarmed wake provides that evidence; callers see the control's verdict.
struct Laws<'a>(Subject<'a>, Vec<exact_model::Record>);

impl DoorSubject for Laws<'_> {
    fn step(&mut self, command: Command) -> exact_model::Response {
        let mut response = self.0.step(command);
        if self.0.cancelled_work() {
            response.verdict = Verdict::Dropped;
            response.records.last_mut().expect("witness record").verdict = Verdict::Dropped;
        }
        self.1
            .push(response.records.last().expect("witness record").clone());
        response
    }
    fn observe(&self) -> exact_model::Observation {
        self.0.observe()
    }
    fn records(&self) -> Vec<exact_model::Record> {
        self.1.clone()
    }
    fn state_key(&self) -> Vec<u8> {
        self.0.state_key()
    }
}
