#[path = "../search/press.rs"]
#[allow(dead_code)]
pub mod press;

use exact_explore::{Failure, Law, replay};
use exact_explore_engine::{Boundary, CannotTake, Harness, Shipping, Subject};
use exact_model::{
    Answer, Call, Command, Completion, DoorSubject, Life, Model, Observation, OwnerKind, PressMode,
    Schedule, SyncCall, Verdict, fixtures::Fixture,
};

/// One arm per family: the pattern that classifies a command, the family's
/// name and one command of it. `family` and `alphabet` are both made from the
/// arms, so the alphabet names every family the match returns; the match is
/// exhaustive over the model's `Command` and the call, life and owner kind it
/// carries, so a new variant fails to compile until it has an arm.
macro_rules! families {
    ($family:ident, $alphabet:ident;
     $($pattern:pat $(if $guard:expr)? => $name:literal, $example:expr;)*) => {
        #[allow(dead_code)]
        pub fn $family(command: &Command) -> &'static str {
            match command {
                $($pattern $(if $guard)? => $name,)*
            }
        }
        #[allow(dead_code)]
        pub fn $alphabet() -> Vec<(&'static str, Command)> {
            vec![$(($name, $example)),*]
        }
    };
}

/// The model's families, after the arms given first.
macro_rules! model_families {
    ($family:ident, $alphabet:ident; $($first:tt)*) => {
        families! { $family, $alphabet; $($first)*
            Command::Call { call: Call::Posted, .. } => "Call Posted", call(Call::Posted);
            Command::Call { call: Call::Sync(SyncCall::Boot), .. } => "Call Sync Boot",
                call(Call::Sync(SyncCall::Boot));
            Command::Call { call: Call::Sync(SyncCall::PlanSwap), .. } => "Call Sync PlanSwap",
                call(Call::Sync(SyncCall::PlanSwap));
            Command::Call { call: Call::Sync(SyncCall::Resize), .. } => "Call Sync Resize",
                call(Call::Sync(SyncCall::Resize));
            Command::Call { call: Call::Sync(SyncCall::Agent), .. } => "Call Sync Agent",
                call(Call::Sync(SyncCall::Agent));
            Command::Call { call: Call::Sync(SyncCall::Press), .. } => "Call Sync Press",
                call(Call::Sync(SyncCall::Press));
            Command::Life { life: Life::Active, .. } => "Life Active", life(Life::Active);
            Command::Life { life: Life::HiddenKept, .. } => "Life HiddenKept",
                life(Life::HiddenKept);
            Command::Life { life: Life::HiddenPaused, .. } => "Life HiddenPaused",
                life(Life::HiddenPaused);
            Command::Life { life: Life::Inactive, .. } => "Life Inactive", life(Life::Inactive);
            Command::Life { life: Life::Retired, .. } => "Life Retired", life(Life::Retired);
            Command::Create { kind: OwnerKind::Session, .. } => "Create Session",
                create(OwnerKind::Session);
            Command::Create { kind: OwnerKind::Visit, .. } => "Create Visit",
                create(OwnerKind::Visit);
            Command::Create { kind: OwnerKind::Component, .. } => "Create Component",
                create(OwnerKind::Component);
            Command::Create { kind: OwnerKind::Argument, .. } => "Create Argument",
                create(OwnerKind::Argument);
            Command::Drain => "Drain", Command::Drain;
            Command::Deliver { .. } => "Deliver", Command::Deliver { ticket: 1, completion: reply() };
            Command::ForeignDelivery { .. } => "ForeignDelivery",
                Command::ForeignDelivery { session: 1, ticket: 1, completion: reply() };
            Command::Delay => "Delay", Command::Delay;
            Command::Drop(_) => "Drop", Command::Drop(1);
            Command::Retire(_) => "Retire", Command::Retire(0);
            Command::Suspend => "Suspend", Command::Suspend;
            Command::Resume => "Resume", Command::Resume;
            Command::Reload => "Reload", Command::Reload;
            Command::RefuseNext => "RefuseNext", Command::RefuseNext;
            Command::End => "End", Command::End;
            Command::Restore => "Restore", Command::Restore;
            Command::RestoreFrom(_) => "RestoreFrom",
                Command::RestoreFrom(Box::new(Fixture::Durable.model().into_durable()));
        }
    };
}

model_families!(family, alphabet;);

#[allow(dead_code)]
pub fn call(call: Call) -> Command {
    Command::Call {
        call,
        owner: 0,
        action: 0,
    }
}

#[allow(dead_code)]
pub fn life(life: Life) -> Command {
    Command::Life { owner: 0, life }
}

#[allow(dead_code)]
pub fn create(kind: OwnerKind) -> Command {
    Command::Create {
        parent: 0,
        kind,
        key: 0,
    }
}

#[allow(dead_code)]
pub fn reply() -> Completion {
    Completion {
        sequence: 0,
        answer: Answer::Value(1),
    }
}

#[allow(dead_code)] // The named and corpus checks read different fields of the same records.
pub struct Finding {
    pub name: String,
    pub class: String,
    pub fixtures: Vec<Fixture>,
    pub law: Option<String>,
    pub difference: Option<String>,
    /// The family table's cell: the failing step's family and the model's
    /// and the engine's verdicts there.
    family: Option<String>,
    verdicts: Option<String>,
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

    #[allow(dead_code)]
    pub fn schedules(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.schedule.as_str()).chain(self.alternatives.iter().map(String::as_str))
    }

    /// The search and the differential record a failure by its cell, as the
    /// family table does (the fixture, the failing step's family, the law or
    /// difference kind, and the model's and the engine's verdicts there), and
    /// by its history: the record's schedule or one of its alternatives ends
    /// in the failing step and is an ordered subsequence of the steps before.
    #[allow(dead_code)]
    pub fn records_failure(
        &self,
        app: Fixture,
        kind: &str,
        commands: &[Command],
        pair: Option<&str>,
    ) -> bool {
        if matches!(self.name.as_str(), press::CAPACITY | press::SYNC_GAP) {
            return self.fixtures.contains(&app)
                && kind.strip_prefix("press verdict/") == Some(self.name.as_str());
        }
        let family = family(commands.last().expect("a failing step"));
        self.fixtures.contains(&app)
            && [self.difference.as_deref(), self.law.as_deref()].contains(&Some(kind))
            && self.family.as_deref() == Some(family)
            && pair.is_some_and(|pair| self.verdicts.as_deref() == Some(pair))
            && self.extended_by(app, commands)
    }

    /// One of the record's schedules is the failing history's last step and
    /// an ordered subsequence of the steps before it.
    fn extended_by(&self, app: Fixture, commands: &[Command]) -> bool {
        self.schedules()
            .any(|tail| extends(commands, &self.commands(app, tail)))
    }
}

fn extends(candidate: &[Command], reproducer: &[Command]) -> bool {
    let (Some((edge, prefix)), Some((known_edge, required))) =
        (candidate.split_last(), reproducer.split_last())
    else {
        return false;
    };
    let mut steps = prefix.iter();
    edge == known_edge
        && required
            .iter()
            .all(|command| steps.any(|step| step == command))
}

impl Finding {
    /// The family table records a difference by its cell and its history:
    /// the record lists the fixture and names the failing step's family, the
    /// law and the verdicts there, and one of its schedules is extended by the
    /// failing history.
    #[allow(dead_code)] // Read by the family table only.
    pub fn records_cell(
        &self,
        family: &str,
        app: Fixture,
        law: &str,
        verdicts: &str,
        failing: &[Command],
    ) -> bool {
        self.fixtures.contains(&app)
            && if matches!(self.name.as_str(), press::CAPACITY | press::SYNC_GAP) {
                law.strip_prefix("press verdict/") == Some(self.name.as_str())
            } else {
                self.family.as_deref() == Some(family)
                    && self.law.as_deref() == Some(law)
                    && self.verdicts.as_deref() == Some(verdicts)
                    && self.extended_by(app, failing)
            }
    }
}

/// The model's and the engine's verdicts at a failing schedule's last step,
/// replayed from a fresh start with both sides in the press mode of the
/// comparison that found it; none where the adapter refuses a step.
#[allow(dead_code)]
pub fn verdict_pair(
    harness: &Harness,
    app: Fixture,
    mode: PressMode,
    failing: &[Command],
) -> Option<String> {
    let mut model = Model::new(app, 100, mode);
    let mut engine = harness.subject(mode);
    failing.iter().try_fold(String::new(), |_, step| {
        let expected = model.step(step.clone()).verdict;
        let actual = engine.try_step(step.clone()).ok()?.verdict;
        Some(format!("{expected:?}/{actual:?}"))
    })
}

fn parse_tail(app: Fixture, tail: &str) -> Vec<Command> {
    Schedule::from_text(&format!("exact-schedule 2 {} 0\n{tail}", app as u16))
        .unwrap()
        .commands
}

pub fn findings() -> Vec<Finding> {
    rows("finding").chain(rows("contract")).collect()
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
    let table: toml::Value = toml::from_str(include_str!("../../findings.toml")).unwrap();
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
                family: string("family"),
                verdicts: string("verdicts"),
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

/// What a press schedule the shared laws do not replay lacks, as the family table states it.
#[allow(dead_code)] // Read by the family table only.
pub const UNREPLAYED: &str = "a replay of the shared laws: a posted-press host cannot take a refusal, cancellation or hiding behind the press it queued";

pub fn presses(command: &Command) -> bool {
    matches!(
        command,
        Command::Call {
            call: Call::Sync(SyncCall::Press),
            ..
        }
    )
}

/// The shared laws also run a press schedule under a posted-press host, where
/// the press queues. They replay it when that host takes every step.
pub fn replayed(harness: &Harness, commands: &[Command]) -> bool {
    replayed_on(&|mode| harness.subject(mode), commands)
}

pub fn replayed_on<'a, E: Boundary>(
    open: &impl Fn(PressMode) -> Subject<'a, E>,
    commands: &[Command],
) -> bool {
    let mut posted = open(PressMode::Posted);
    !commands.iter().any(presses)
        || commands
            .iter()
            .all(|command| posted.try_step(command.clone()).is_ok())
}

/// A refusal carries the index of the step the adapter could not take; a law
/// failure before that step is the outcome instead.
#[allow(dead_code)]
pub fn checked_subject<'a>(
    harness: &'a Harness,
    schedule: &Schedule,
) -> Result<(Option<Failure>, Subject<'a>), (usize, CannotTake)> {
    inspect_subject(harness, schedule, |_, _, _, _| {})
}

/// `checked_subject` over any engine behind the boundary: `open` builds the subject for a press mode.
#[allow(dead_code)]
pub fn checked_subject_on<'a, E: Boundary>(
    open: &impl Fn(PressMode) -> Subject<'a, E>,
    schedule: &Schedule,
) -> Result<(Option<Failure>, Subject<'a, E>), (usize, CannotTake)> {
    inspect_subject_on(open, schedule, |_, _, _, _| {})
}

#[allow(dead_code)] // The search inspects the actual verdict before shared law replay.
pub fn inspect_subject<'a>(
    harness: &'a Harness,
    schedule: &Schedule,
    inspect: impl FnMut(usize, &Observation, &Subject<'a>, Verdict),
) -> Result<(Option<Failure>, Subject<'a>), (usize, CannotTake)> {
    inspect_subject_on(&|mode| harness.subject(mode), schedule, inspect)
}

#[allow(dead_code)]
pub fn inspect_subject_on<'a, E: Boundary>(
    open: &impl Fn(PressMode) -> Subject<'a, E>,
    schedule: &Schedule,
    mut inspect: impl FnMut(usize, &Observation, &Subject<'a, E>, Verdict),
) -> Result<(Option<Failure>, Subject<'a, E>), (usize, CannotTake)> {
    let mut subject = open(PressMode::Synchronous);
    let mut failure = None;
    for (index, command) in schedule.commands.iter().enumerate() {
        let before = subject.observe();
        let response = match subject.try_step(command.clone()) {
            Ok(response) => response,
            Err(reason) => {
                return match failure {
                    Some(failure) => Ok((Some(failure), subject)),
                    None => Err((index, reason)),
                };
            }
        };
        inspect(index, &before, &subject, response.verdict);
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
    if failure.is_none() && replayed_on(open, &schedule.commands) {
        failure = replay(&|mode| Laws(open(mode), vec![]), schedule);
    }
    Ok((failure, subject))
}

// The shared transport law uses Dropped for a successful withdrawal. Only an observed
// cancellation or disarmed wake provides that evidence; callers see the control's verdict.
struct Laws<'a, E: Boundary = Shipping>(Subject<'a, E>, Vec<exact_model::Record>);

impl<E: Boundary> DoorSubject for Laws<'_, E> {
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
