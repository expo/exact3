use crate::{Boundary, CannotTake, Harness, HostPolicy, Prepared, Subject};
use exact_model::{
    Answer, Call, Command, DoorSubject, Life, Model, Observation, OwnerId, OwnerKind, PressMode,
    Response, Schedule, SyncCall, Ticket, Verdict, fixtures::Fixture,
};
use exact_plan::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Default)]
pub struct Comparison {
    pub differences: Vec<Difference>,
    pub reference_cannot_take: Option<CannotTake>,
    pub engine_cannot_take: Option<CannotTake>,
    pub not_driven: Vec<(usize, &'static str)>,
    pub compared: usize,
    pub blocked_steps: usize,
}

#[derive(Debug)]
pub struct Difference {
    pub kind: String,
    pub step: usize,
    pub detail: String,
}

/// Deterministic fixture-projection oracle over `exact_model::Model<Fixture>`.
///
/// Tracks the concrete fixture channels (slot values, authored mutation slots,
/// zero-argument app calls, timer deadline, and rendered `p0/p1/p2/valid` row)
/// implied by the model's transitions without depending on `exact-runner`.
struct FixtureOracle {
    app: Fixture,
    host: HostPolicy,
    model: Model<Fixture>,
    observed: Observation,
    /// Model ticket -> (session, target slot or timer).
    bindings: BTreeMap<Ticket, (u64, OracleWork)>,
    /// Issued work waiting for model ticket release (e.g. ordered reads held behind a send).
    waiting: VecDeque<OracleWork>,
    /// Live occupied mutation targets or `"timer"` in the current session.
    occupied: BTreeSet<String>,
    /// Current concrete slot strings matching `CoreEngine`'s turn write format.
    slots: BTreeMap<String, String>,
    /// Whether the sender is mounted/visible (`visible` slot).
    visible: bool,
    /// Timer state (`serial`, `armed`, `timerValue`, `timerFailed`, `timerRefuse`).
    serial: i64,
    armed: bool,
    timer_value: i64,
    timer_failed: bool,
    timer_refuse: bool,
    /// Mounted first sender owner (owner 3 after setup).
    mounted_owner: Option<OwnerId>,
    /// Last accepted durable slots (`p0`, `p2`) kept across `End`/`Restore`.
    stored: BTreeMap<String, String>,
    /// Whether the host is currently ended.
    ended: bool,
    /// Whether the session is currently suspended.
    suspended: bool,
}

#[derive(Clone, Debug)]
enum OracleWork {
    Mutation { target: String },
    Timer { serial: i64 },
}

struct StepExpectation {
    verdict: Verdict,
    calls: Vec<(String, String, Vec<u8>)>,
    writes: BTreeMap<String, Vec<String>>,
    deadline: Option<u64>,
    content: String,
}

impl FixtureOracle {
    fn new(app: Fixture, host: HostPolicy) -> Self {
        let model = Model::new(app, 100, PressMode::Posted);
        let observed = model.observe();
        let mut oracle = Self {
            app,
            host,
            model,
            observed,
            bindings: BTreeMap::new(),
            waiting: VecDeque::new(),
            occupied: BTreeSet::new(),
            slots: BTreeMap::new(),
            visible: true,
            serial: 0,
            armed: false,
            timer_value: 1,
            timer_failed: false,
            timer_refuse: false,
            mounted_owner: None,
            stored: BTreeMap::new(),
            ended: false,
            suspended: false,
        };
        oracle.reset_slots(false);
        oracle
    }

    fn reset_slots(&mut self, restore_persisted: bool) {
        self.slots.clear();
        self.slots.insert("p0".into(), "0".into());
        self.slots.insert("p1".into(), "0".into());
        self.slots.insert("p2".into(), "0".into());
        self.slots.insert("visible".into(), "true".into());
        self.slots.insert("divisor".into(), "1".into());
        self.visible = true;
        if restore_persisted {
            for (k, v) in &self.stored {
                self.slots.insert(k.clone(), v.clone());
            }
        }
        if self.app == Fixture::Timer {
            self.serial = 0;
            self.armed = false;
            self.timer_value = 1;
            self.timer_failed = false;
            self.timer_refuse = false;
            self.slots.insert("serial".into(), "0".into());
            self.slots.insert("armed".into(), "false".into());
            self.slots.insert("timerValue".into(), "1".into());
            self.slots.insert("timerFailed".into(), "false".into());
            self.slots.insert("timerRefuse".into(), "false".into());
        } else if self.app != Fixture::Counter {
            for slot in ["primary", "secondary"] {
                self.slots.insert(slot.into(), "null".into());
            }
            if matches!(self.app, Fixture::RetiredReply | Fixture::MutationRefetch) {
                self.slots.insert("again".into(), "null".into());
            }
        }
        self.occupied.clear();
    }

    fn valid_value(&self) -> i64 {
        match self.app {
            Fixture::Counter | Fixture::Timer => 1,
            Fixture::RetiredReply | Fixture::MutationRefetch => 4,
            _ => 3,
        }
    }

    fn content(&self) -> String {
        if self.ended {
            return String::new();
        }
        let p0 = self.slots.get("p0").map_or("0", String::as_str);
        let p1 = self.slots.get("p1").map_or("0", String::as_str);
        let p2 = self.slots.get("p2").map_or("0", String::as_str);
        format!("{p0}/{p1}/{p2}/{}", self.valid_value())
    }

    fn deadline(&self) -> Option<u64> {
        (self.app == Fixture::Timer && !self.ended && self.visible && self.armed)
            .then_some(1.0_f64.to_bits())
    }

    fn can_step(&self, command: &Command) -> Result<(), CannotTake> {
        self.check_actions(command)?;
        let lacks = match command {
            Command::Suspend | Command::Resume => Some("oracle models running sessions only"),
            Command::Life {
                life: Life::HiddenPaused,
                ..
            } => Some("the fixture has no owner-pause input"),
            Command::Call {
                call: Call::Sync(SyncCall::Press),
                ..
            } => Some("the posted comparison drives posted presses only"),
            Command::Reload => Some("the fixture has no reload input"),
            Command::RestoreFrom(_) => Some("the fixture has no durable checkpoint import"),
            Command::Retire(owner)
            | Command::Life {
                owner,
                life: Life::Inactive | Life::Retired,
            } if !matches!(
                self.app,
                Fixture::Counter | Fixture::Timer | Fixture::Subscription
            ) && self
                .mounted_owner
                .is_some_and(|sender| descends_from(&self.observed, sender, *owner)) =>
            {
                Some(
                    "Contract work belongs to the mounted root; child unmount cannot retire its request",
                )
            }
            Command::Call {
                owner, action: 0, ..
            } if self.mounted_owner.is_some_and(|sender| sender != *owner)
                && owner_refusal(&self.observed, *owner).is_none() =>
            {
                Some("the fixture has one mounted sender bound to its requesting owner")
            }
            _ => None,
        };
        match lacks {
            Some(lacks) => Err(CannotTake {
                transition: command.to_text(),
                lacks: lacks.into(),
            }),
            None => Ok(()),
        }
    }

    fn check_actions(&self, command: &Command) -> Result<(), CannotTake> {
        if !matches!(
            command,
            Command::Drain
                | Command::Call {
                    call: Call::Sync(_),
                    ..
                }
        ) {
            return Ok(());
        }
        if self.ended {
            return Ok(());
        }
        let mut occupied = self.occupied.clone();
        let mut preview = self.model.clone();
        let response = preview.step(command.clone());
        let actions = response
            .waited
            .iter()
            .enumerate()
            .map(|(index, waited)| (self.observed.queued[index].1, waited.verdict))
            .chain(std::iter::once((
                match command {
                    Command::Drain => self.observed.queued.first().map_or(2, |(_, a)| *a),
                    Command::Call { action, .. } => *action,
                    _ => unreachable!(),
                },
                response.verdict,
            )));
        for (action, verdict) in actions {
            if self.app == Fixture::Counter || action > 1 || verdict != Verdict::Accepted {
                continue;
            }
            let slots: &[&str] = match (self.app, action) {
                (Fixture::Timer, _) => &["timer"],
                (Fixture::Overlap, 0) => &["primary", "secondary"],
                (Fixture::RetiredReply, 0) if occupied.contains("primary") => &["again"],
                (Fixture::MutationRefetch, 1) if occupied.contains("secondary") => &["again"],
                (_, 0) => &["primary"],
                _ => &["secondary"],
            };
            for slot in slots {
                if !occupied.insert((*slot).into()) {
                    return Err(CannotTake {
                        transition: command.to_text(),
                        lacks: "the native task or mutation supersedes its pending instance; the fixture asks for independent work".into(),
                    });
                }
            }
        }
        Ok(())
    }

    fn set_slot(&mut self, writes: &mut BTreeMap<String, Vec<String>>, name: &str, value: String) {
        if self.slots.get(name) != Some(&value) {
            self.slots.insert(name.into(), value.clone());
            writes.entry(name.into()).or_default().push(value);
        }
    }

    fn send_target(
        &mut self,
        target: &str,
        calls: &mut Vec<(String, String, Vec<u8>)>,
        issued: &mut Vec<OracleWork>,
    ) {
        let source = match (self.app, target) {
            (Fixture::MutationRefetch | Fixture::DurableOrdered, "primary")
            | (Fixture::Subscription, "secondary") => "mutate",
            _ => "reply",
        };
        let args = Value::list(vec![]).to_bytes();
        calls.push((target.into(), source.into(), args));
        self.occupied.insert(target.into());
        issued.push(OracleWork::Mutation {
            target: target.into(),
        });
    }

    fn apply_action(
        &mut self,
        action: u16,
        writes: &mut BTreeMap<String, Vec<String>>,
        calls: &mut Vec<(String, String, Vec<u8>)>,
        issued: &mut Vec<OracleWork>,
    ) {
        let p0 = self.slot_i64("p0");
        let p1 = self.slot_i64("p1");
        match (self.app, action) {
            (_, 2) => {}
            (Fixture::Counter, 0) => self.set_slot(writes, "p0", (p0 + 1).to_string()),
            (Fixture::Counter, 3) => {
                // a3 writes p0 = before + 1 then p0 = before; net slot change is none.
            }
            (Fixture::Counter, 4) => self.set_slot(writes, "p0", (p0 * 10 + 2).to_string()),
            (Fixture::Timer, 0 | 1) => {
                self.serial += 1;
                self.armed = true;
                self.occupied.insert("timer".into());
                self.set_slot(writes, "serial", self.serial.to_string());
                self.set_slot(writes, "armed", "true".into());
                issued.push(OracleWork::Timer {
                    serial: self.serial,
                });
            }
            (Fixture::RetiredReply, 0) => {
                let target = if self.occupied.contains("primary") {
                    "again"
                } else {
                    "primary"
                };
                self.send_target(target, calls, issued);
            }
            (Fixture::RetiredReply, 3) => {
                self.send_target("primary", calls, issued);
            }
            (Fixture::MutationRefetch, 0) => {
                self.set_slot(writes, "p1", (p1 + 1).to_string());
                self.send_target("primary", calls, issued);
            }
            (Fixture::MutationRefetch, 1) => {
                let target = if self.occupied.contains("secondary") {
                    "again"
                } else {
                    "secondary"
                };
                self.send_target(target, calls, issued);
            }
            (Fixture::Overlap, 0) => {
                self.send_target("primary", calls, issued);
                self.send_target("secondary", calls, issued);
            }
            (Fixture::RefusedCommit, 0) => {
                self.set_slot(writes, "p0", (p0 + 1).to_string());
                self.send_target("primary", calls, issued);
            }
            (_, 0) => self.send_target("primary", calls, issued),
            (_, 1) => self.send_target("secondary", calls, issued),
            _ => {}
        }
    }

    fn slot_i64(&self, name: &str) -> i64 {
        self.slots
            .get(name)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    }

    fn try_step(&mut self, command: Command) -> Result<(Response, StepExpectation), CannotTake> {
        self.can_step(&command)?;
        let before = self.observed.clone();
        let mut response = self.model.step(command.clone());
        let mut writes = BTreeMap::new();
        let mut calls = Vec::new();
        let mut issued = Vec::new();
        let mut verdict = response.verdict;

        match &command {
            Command::Create {
                kind: OwnerKind::Argument,
                ..
            } if verdict == Verdict::Accepted && self.mounted_owner.is_none() => {
                self.mounted_owner = response.observation.owners.last().map(|o| o.id);
            }
            Command::End if verdict == Verdict::Accepted => {
                self.ended = true;
                self.mounted_owner = None;
                self.stored.clear();
                if matches!(
                    self.app,
                    Fixture::Durable | Fixture::Unrecoverable | Fixture::DurableOrdered
                ) {
                    for key in ["p0", "p2"] {
                        if let Some(val) = self.slots.get(key) {
                            self.stored.insert(key.into(), val.clone());
                        }
                    }
                }
                if self.host == HostPolicy::Discard {
                    self.bindings.clear();
                }
                self.waiting.clear();
                self.occupied.clear();
            }
            Command::Restore if verdict == Verdict::Accepted => {
                self.ended = false;
                self.reset_slots(false);
                for (name, value) in &self.slots {
                    writes.insert(name.clone(), vec![value.clone()]);
                }
                if !response
                    .records
                    .last()
                    .is_none_or(|r| r.released.is_empty())
                {
                    // Cold engine does not replay persisted durable calls; model releases them.
                    verdict = Verdict::AppRefused;
                }
            }
            Command::Drain if verdict == Verdict::Accepted => {
                if let Some(&(_, action)) = before.queued.first() {
                    self.apply_action(action, &mut writes, &mut calls, &mut issued);
                }
            }
            Command::Deliver { ticket, completion } => {
                if !self.ended
                    && let Some((session, work)) = self.bindings.get(ticket).cloned()
                {
                    let same_session = session == before.session;
                    if !same_session {
                        verdict = Verdict::WrongSession;
                    } else {
                        match work {
                            OracleWork::Mutation { target } => {
                                if self.occupied.contains(&target) {
                                    if before.refuse_next {
                                        verdict = Verdict::CommitRefused;
                                        self.armed = false;
                                        self.occupied.remove("timer");
                                    } else {
                                        self.occupied.remove(&target);
                                        verdict = Verdict::Accepted;
                                        let (value, failed) = match completion.answer {
                                            Answer::Value(v) => (v, false),
                                            Answer::Failed(_) => (0, true),
                                        };
                                        let encoded = format!(
                                            "[{value},{},{failed},false]",
                                            completion.sequence
                                        );
                                        self.set_slot(&mut writes, &target, encoded);
                                        if failed {
                                            let p2 = self.slot_i64("p2");
                                            self.set_slot(&mut writes, "p2", (p2 + 1).to_string());
                                        } else {
                                            let p0 = self.slot_i64("p0");
                                            self.set_slot(
                                                &mut writes,
                                                "p0",
                                                (p0 + value).to_string(),
                                            );
                                            if self.app == Fixture::Subscription {
                                                let p1 = self.slot_i64("p1");
                                                let next = p1 * 10 + completion.sequence as i64 + 1;
                                                self.set_slot(&mut writes, "p1", next.to_string());
                                            }
                                            if self.app == Fixture::MutationRefetch
                                                && target == "primary"
                                            {
                                                let next_target =
                                                    if self.occupied.contains("secondary") {
                                                        "again"
                                                    } else {
                                                        "secondary"
                                                    };
                                                self.send_target(
                                                    next_target,
                                                    &mut calls,
                                                    &mut issued,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            OracleWork::Timer { serial } => {
                                if self.armed && self.visible && self.serial == serial {
                                    let (value, failed) = match completion.answer {
                                        Answer::Value(v) => (v, false),
                                        Answer::Failed(_) => (0, true),
                                    };
                                    self.set_slot(&mut writes, "timerValue", value.to_string());
                                    self.set_slot(&mut writes, "timerFailed", failed.to_string());
                                    self.set_slot(
                                        &mut writes,
                                        "timerRefuse",
                                        before.refuse_next.to_string(),
                                    );
                                    self.timer_value = value;
                                    self.timer_failed = failed;
                                    self.timer_refuse = before.refuse_next;
                                    if before.refuse_next {
                                        verdict = Verdict::CommitRefused;
                                        self.armed = false;
                                        self.occupied.remove("timer");
                                    } else {
                                        verdict = Verdict::Accepted;
                                        self.armed = false;
                                        self.occupied.remove("timer");
                                        self.set_slot(&mut writes, "armed", "false".into());
                                        if failed {
                                            let p2 = self.slot_i64("p2");
                                            self.set_slot(&mut writes, "p2", (p2 + 1).to_string());
                                        } else {
                                            let p0 = self.slot_i64("p0");
                                            self.set_slot(
                                                &mut writes,
                                                "p0",
                                                (p0 + value).to_string(),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Command::Drop(ticket) if verdict == Verdict::Dropped && !self.ended => {
                if let Some((session, work)) = self.bindings.remove(ticket)
                    && session == before.session
                {
                    match work {
                        OracleWork::Mutation { target } => {
                            if self.occupied.remove(&target) {
                                self.set_slot(&mut writes, &target, "null".into());
                            }
                        }
                        OracleWork::Timer { serial } => {
                            if self.armed && self.serial == serial {
                                self.armed = false;
                                self.occupied.remove("timer");
                                self.set_slot(&mut writes, "armed", "false".into());
                            }
                        }
                    }
                }
            }
            Command::Retire(_) | Command::Life { .. }
                if verdict == Verdict::Accepted && !self.ended =>
            {
                if let Some(owner) = self.mounted_owner {
                    let was_live = owner_refusal(&before, owner).is_none();
                    let live = owner_refusal(&response.observation, owner).is_none();
                    if was_live != live {
                        self.visible = live;
                        self.set_slot(&mut writes, "visible", live.to_string());
                        if !live && self.app == Fixture::Timer && self.armed {
                            self.armed = false;
                            self.occupied.remove("timer");
                            self.set_slot(&mut writes, "armed", "false".into());
                        }
                        if !live && self.app == Fixture::Subscription {
                            self.occupied.remove("primary");
                            self.set_slot(&mut writes, "primary", "null".into());
                        }
                    }
                }
            }
            Command::Suspend if verdict == Verdict::Accepted => {
                self.suspended = true;
            }
            Command::Resume if verdict == Verdict::Accepted => {
                self.suspended = false;
            }
            _ => {}
        }

        self.waiting.extend(issued);
        if let Some(record) = response.records.last() {
            for &ticket in &record.released {
                if let Some(work) = self.waiting.pop_front() {
                    self.bindings
                        .insert(ticket, (response.observation.session, work));
                }
            }
        }
        response.verdict = verdict;
        self.observed = response.observation.clone();
        let expectation = StepExpectation {
            verdict,
            calls,
            writes,
            deadline: self.deadline(),
            content: self.content(),
        };
        Ok((response, expectation))
    }
}

fn descends_from(observation: &Observation, mut owner: OwnerId, ancestor: OwnerId) -> bool {
    loop {
        if owner == ancestor {
            return true;
        }
        match observation
            .owners
            .iter()
            .find(|row| row.id == owner)
            .and_then(|row| row.parent)
        {
            Some(parent) => owner = parent,
            None => return false,
        }
    }
}

fn owner_refusal(observation: &Observation, mut owner: OwnerId) -> Option<Verdict> {
    loop {
        let Some(row) = observation.owners.iter().find(|row| row.id == owner) else {
            return Some(Verdict::OwnerGone);
        };
        match row.life {
            Life::Retired => return Some(Verdict::OwnerGone),
            Life::Inactive => return Some(Verdict::OwnerInactive),
            Life::HiddenPaused => return Some(Verdict::OwnerPaused),
            Life::Active | Life::HiddenKept => {}
        }
        owner = row.parent?;
    }
}

impl Harness {
    pub fn compare(&self, prepared: &Prepared, schedule: &Schedule) -> Comparison {
        self.compare_on(prepared, schedule, self.subject(PressMode::Posted))
    }

    pub(crate) fn compare_on<E: Boundary>(
        &self,
        prepared: &Prepared,
        schedule: &Schedule,
        mut engine: Subject<'_, E>,
    ) -> Comparison {
        let mut report = Comparison::default();
        let mut oracle = FixtureOracle::new(prepared.app, prepared.host);
        for (step, command) in schedule.commands.iter().enumerate() {
            let expected = advance(&mut report.reference_cannot_take, || {
                oracle.try_step(command.clone())
            });
            let observed = advance(&mut report.engine_cannot_take, || {
                engine.try_step(command.clone())
            });
            let (Some((_, expected)), Some(observed)) = (expected, observed) else {
                report.blocked_steps += 1;
                continue;
            };
            if let Some(reason) = engine.not_driven() {
                report.not_driven.push((step, reason));
            } else {
                report.compared += 1;
                let differences = &mut report.differences;
                let mut add = |kind: &str, detail: String| {
                    differences.push(Difference {
                        kind: kind.into(),
                        step,
                        detail,
                    });
                };
                // Drop runs the fixture's cancellation action. The model's transport
                // label distinguishes Drop from a delivered reply, while the action returns Accepted.
                let expected_verdict = if engine.dropped && expected.verdict == Verdict::Dropped {
                    Verdict::Accepted
                } else {
                    expected.verdict
                };
                if observed.verdict != expected_verdict {
                    add(
                        &format!("verdict/{expected_verdict:?}/{:?}", observed.verdict),
                        format!("oracle {expected_verdict:?}, engine {:?}", observed.verdict),
                    );
                }
                if let Some(host) = &engine.host {
                    let actual = &host.effects;
                    for (kind, detail) in [
                        unequal("calls", &expected.calls, &actual.calls),
                        unequal("writes", &expected.writes, &actual.writes),
                        unequal("deadlines", &expected.deadline, &actual.deadline),
                        unequal("content", &expected.content, &host.content),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        add(kind, detail);
                    }
                }
            }
        }
        report
    }
}

fn advance<T>(
    blocked: &mut Option<CannotTake>,
    step: impl FnOnce() -> Result<T, CannotTake>,
) -> Option<T> {
    if blocked.is_some() {
        return None;
    }
    step().map_err(|reason| *blocked = Some(reason)).ok()
}

fn unequal<T: std::fmt::Debug + PartialEq>(
    kind: &'static str,
    expected: &T,
    actual: &T,
) -> Option<(&'static str, String)> {
    (expected != actual).then(|| (kind, format!("oracle {expected:?}, engine {actual:?}")))
}
