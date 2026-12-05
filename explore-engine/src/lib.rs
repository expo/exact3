#![forbid(unsafe_code)]

mod check;
mod fixture;
mod host;
mod prepared;
#[cfg(test)]
mod tests;

pub use check::{Comparison, Difference};
pub use fixture::{Harness, Shipping, open};
pub use host::Boundary;
pub use prepared::{
    CannotTake, CheckedSearch, HostPolicy, OwnedSubject, Prepared, catalogue_replays, differential,
    search_checked_detailed,
};

use exact_model::{fixtures::Fixture, *};
use host::{Effects, Host, TurnOutcome, Work};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

enum Driven {
    Turn(Verdict),
    Barrier(Vec<TurnOutcome>),
}

impl Driven {
    /// The step's verdict: a barrier answers with its last turn's.
    fn verdict(&self) -> Verdict {
        match self {
            Self::Turn(verdict) => *verdict,
            Self::Barrier(turns) => turns.last().map_or(Verdict::Idle, |turn| turn.verdict),
        }
    }
}

pub struct Subject<'a, E: Boundary = Shipping> {
    harness: &'a Harness,
    build: fn(&[u8], u64) -> E,
    post_activity: Option<fn(&mut E, exact_engine_api::SessionActivity) -> Verdict>,
    model: Model<Fixture>,
    press: PressMode,
    observed: Observation,
    host: Option<Host<E>>,
    senders: Vec<OwnerId>,
    bindings: BTreeMap<Ticket, (u64, Work<E::Capability>)>,
    waiting: VecDeque<Work<E::Capability>>,
    settled: BTreeSet<Ticket>,
    dropped: bool,
    queue: VecDeque<(OwnerId, u16, bool)>,
    records: Vec<Record>,
    problems: Vec<String>,
    not_driven: Option<&'static str>,
}

impl<'a, E: Boundary> Subject<'a, E> {
    fn open(
        harness: &'a Harness,
        mode: PressMode,
        build: fn(&[u8], u64) -> E,
        post_activity: Option<fn(&mut E, exact_engine_api::SessionActivity) -> Verdict>,
    ) -> Self {
        let model = Model::new(harness.app, 100, mode);
        let observed = model.observe();
        let host = Host::new(
            build(&harness.plan, observed.session),
            harness.app == Fixture::Timer,
        );
        Self {
            harness,
            build,
            post_activity,
            model,
            press: mode,
            observed,
            host: Some(host),
            senders: vec![],
            bindings: BTreeMap::new(),
            waiting: VecDeque::new(),
            settled: BTreeSet::new(),
            dropped: false,
            queue: VecDeque::new(),
            records: vec![],
            problems: vec![],
            not_driven: None,
        }
    }

    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub fn cancelled_work(&self) -> bool {
        self.dropped
    }

    pub fn not_driven(&self) -> Option<&'static str> {
        self.not_driven
    }

    pub fn can_step(&self, command: &Command) -> Result<(), CannotTake> {
        // An ended host has no engine to refuse: each step but a checkpoint
        // import supplies the model's witness, as the steps the adapter drives do.
        if self.observed.ended && !matches!(command, Command::RestoreFrom(_)) {
            return Ok(());
        }
        let queued = !self.queue.is_empty();
        let hidden = match *command {
            Command::Retire(owner)
            | Command::Life {
                owner,
                life: Life::Inactive | Life::Retired,
            } => Some(owner),
            _ => None,
        };
        let hides = |holder: OwnerId| {
            hidden.is_some_and(|owner| {
                owner_live(&self.observed, holder, None)
                    && !owner_live(&self.observed, holder, Some(owner))
            })
        };
        // The model retires a hidden owner's pending, held and queued work; the
        // engine's root owns that work, so the step is driven only without any.
        let pending = self.observed.capabilities.iter().filter_map(|view| {
            matches!(view.status, Status::Pending { .. }).then_some(view.work.identity.owner)
        });
        let held = self.observed.held.iter().map(|work| work.intent.owner);
        let retires_work = pending.chain(held).any(hides);
        let hiding = self.senders.iter().any(|&sender| hides(sender));
        // On Counter and Timer a hiding retires the sender's work on both sides.
        let retires_on_both = matches!(self.harness.app, Fixture::Counter | Fixture::Timer);
        let visibility = matches!(command, Command::Retire(_) | Command::Life { .. });
        let lacks = match command {
            Command::Suspend | Command::Resume if self.post_activity.is_none() => {
                "Engine has no selected lifecycle receiver"
            }
            Command::Life {
                life: Life::HiddenPaused,
                ..
            } => "Engine has no entry to pause one owner",
            // The observation carries the subject's press, but not a queued
            // visibility control.
            _ if visibility && self.observed.suspended => {
                "a fixture control is a press, which a suspended session queues until resume"
            }
            Command::Drop(_) if self.observed.suspended => "no host cancellation door",
            Command::Reload => {
                "Engine has no code reload preserving state and advancing generation"
            }
            Command::RestoreFrom(_) => "Engine has no durable checkpoint import",
            Command::Call {
                call: Call::Sync(call),
                ..
            } if *call != SyncCall::Press => {
                "the fixture has no action attached to this synchronous question"
            }
            Command::Deliver { ticket, .. }
                if self.observed.capabilities.iter().any(|view| {
                    view.work.identity.ticket == *ticket
                        && view.work.identity.kind == Kind::Subscription
                }) =>
            {
                "the completion door has no numbered stream receiver"
            }
            Command::RefuseNext if queued => {
                "a fixture refusal must be chosen before its press is posted"
            }
            Command::Deliver { .. } if self.queue.iter().any(|&(_, _, refuse)| refuse) => {
                "a queued press already carries the fixture refusal"
            }
            Command::Deliver { .. } if queued && self.harness.app == Fixture::Timer => {
                "fixture timer payload configuration cannot overtake queued presses"
            }
            _ if visibility && self.hides_beyond_owner(command) => {
                "the fixture's visibility control covers a sibling sender the model's step leaves as it was"
            }
            _ if visibility && self.hides_only_a_sibling(command) => {
                "the fixture has no control for a sibling sender's visibility alone"
            }
            _ if hiding && queued => "fixture visibility cannot overtake queued presses",
            _ if hiding && retires_work && !retires_on_both => {
                "hiding the sender cannot retire or inactivate its root-owned work"
            }
            Command::Drop(_) if queued => {
                "authored cancellation cannot overtake earlier queued presses"
            }
            _ => return Ok(()),
        };
        Err(CannotTake {
            transition: command.to_text(),
            lacks: lacks.into(),
        })
    }

    /// Whether the model's step changes each sender's visibility. The
    /// fixture's one visibility control shows or hides every sender at once
    /// and follows the first sender, so a step that changes some senders and
    /// not others is not that control.
    fn sender_changes(&self, command: &Command) -> Vec<bool> {
        if self.senders.len() < 2 {
            return Vec::new();
        }
        let after = self.model.clone().step(command.clone()).observation;
        self.senders
            .iter()
            .map(|&sender| {
                owner_live(&self.observed, sender, None) != owner_live(&after, sender, None)
            })
            .collect()
    }

    fn hides_beyond_owner(&self, command: &Command) -> bool {
        let changes = self.sender_changes(command);
        changes.first() == Some(&true) && changes[1..].contains(&false)
    }

    fn hides_only_a_sibling(&self, command: &Command) -> bool {
        let changes = self.sender_changes(command);
        changes.first() == Some(&false) && changes[1..].contains(&true)
    }

    pub fn try_step(&mut self, command: Command) -> Result<Response, CannotTake> {
        self.can_step(&command)?;
        let before = self.observed.clone();
        let mut response = self.model.step(command.clone());
        self.not_driven = None;
        self.dropped = false;
        self.problems.clear();
        if let Some(host) = &mut self.host {
            host.effects = Effects::default();
        }
        let barrier = match self.drive(&command, &before, &response) {
            Ok(driven) => {
                response.verdict = driven.verdict();
                match driven {
                    Driven::Turn(_) => None,
                    Driven::Barrier(turns) => Some(turns),
                }
            }
            Err(reason) => {
                self.not_driven = Some(reason);
                None
            }
        };
        self.project(&mut response, &before, barrier.as_deref());
        let record = response.records.last_mut().expect("witness record");
        record.verdict = response.verdict;
        record.waited = response
            .waited
            .iter()
            .flat_map(|waited| waited.records.clone())
            .collect();
        self.records.push(record.clone());
        Ok(response)
    }

    fn drive(
        &mut self,
        command: &Command,
        before: &Observation,
        witness: &Response,
    ) -> Result<Driven, &'static str> {
        match *command {
            Command::End if !before.ended => {
                self.host = None;
                self.senders.clear();
                self.queue.clear();
                self.waiting.clear();
                self.settled.clear();
                if self.harness.host == HostPolicy::Discard {
                    self.bindings.clear();
                }
                return Err("host destruction has no engine entry");
            }
            Command::Restore if before.ended => {
                self.host = Some(Host::new(
                    (self.build)(&self.harness.plan, witness.observation.session),
                    self.harness.app == Fixture::Timer,
                ));
                return Ok(Driven::Turn(Verdict::Accepted));
            }
            Command::Create {
                kind: OwnerKind::Argument,
                ..
            } => {
                let available = if self.harness.app == Fixture::RetiredReply {
                    2
                } else {
                    1
                };
                if self.senders.len() < available && witness.verdict == Verdict::Accepted {
                    self.senders
                        .push(witness.observation.owners.last().expect("created owner").id);
                }
                return Err("fixture owner creation is a witness step");
            }
            _ => {}
        }

        // An ended host answers nothing; the model's step is its witness only
        // where the model's own answer is that the host has ended.
        let host = match self.host.as_mut() {
            Some(host) => host,
            None if witness.verdict == Verdict::Ended => return Err("no live engine receiver"),
            None => return Err("no live engine receiver, and the model answers other than Ended"),
        };
        match *command {
            Command::Call {
                call,
                owner,
                action,
            } => {
                let sender = self
                    .senders
                    .iter()
                    .position(|&id| id == owner)
                    .filter(|_| owner_live(before, owner, None))
                    .ok_or("no shown control for that owner")?;
                // Only a press reaches here (`can_step` refuses the other synchronous
                // calls), and it meets the barrier when the subject's press is synchronous.
                let at_barrier = call != Call::Posted && self.press == PressMode::Synchronous;
                let mut turns = Vec::new();
                let refuse = self.queue.is_empty() && before.refuse_next;
                let posted = host
                    .action(action, refuse, sender == 1)
                    .ok_or("no shown control for that action")?;
                if posted == Verdict::Queued {
                    self.queue.push_back((owner, action, refuse));
                }
                if posted != Verdict::Queued || !at_barrier {
                    return Ok(Driven::Turn(posted));
                }
                Ok(match host.barrier() {
                    Ok(drained) => {
                        self.queue.clear();
                        turns.extend(drained);
                        Driven::Barrier(turns)
                    }
                    Err(verdict) => Driven::Turn(verdict),
                })
            }
            Command::Suspend | Command::Resume => {
                let activity = if *command == Command::Suspend {
                    exact_engine_api::SessionActivity::Suspended
                } else {
                    exact_engine_api::SessionActivity::Running
                };
                Ok(Driven::Turn(host.post_activity(
                    activity,
                    self.post_activity.expect("selected lifecycle"),
                )))
            }
            Command::Drain => {
                let verdict = host.run();
                if !matches!(verdict, Verdict::Idle | Verdict::Suspended) {
                    self.queue.pop_front();
                }
                Ok(Driven::Turn(verdict))
            }
            Command::Deliver { ticket, completion } => {
                let (session, work) = self
                    .bindings
                    .get(&ticket)
                    .ok_or("no retained issued capability for this ticket")?;
                let current = *session == before.session;
                let verdict = host.deliver(work, completion, before.refuse_next, current);
                if current
                    && (verdict.delivered()
                        || matches!(verdict, Verdict::Consumed | Verdict::Cancelled))
                    && let Work::Source(call) = work
                {
                    self.settled.insert(E::info(&call.capability).ticket);
                }
                Ok(Driven::Turn(verdict))
            }
            Command::ForeignDelivery {
                session,
                ticket: 1,
                completion,
            } if session != before.session => {
                let mut foreign = Host::new((self.build)(&self.harness.foreign, session), false);
                if foreign.action(0, false, false) == Some(Verdict::Queued) {
                    foreign.run();
                }
                let work = foreign
                    .deliveries()
                    .pop()
                    .ok_or("foreign engine issued no capability")?;
                Ok(Driven::Turn(host.deliver(&work, completion, false, false)))
            }
            Command::Drop(_) if witness.verdict == Verdict::Suspended => {
                Ok(Driven::Turn(Verdict::Suspended))
            }
            Command::Drop(ticket) => {
                let (session, work) = self
                    .bindings
                    .get(&ticket)
                    .ok_or("no held work for the authored cancellation")?;
                if *session != before.session {
                    return Err("the prior session has no cancellation receiver");
                }
                let control = match work {
                    Work::Source(call)
                        if self.settled.contains(&E::info(&call.capability).ticket) =>
                    {
                        return Err("issued call has already settled");
                    }
                    Work::Source(call) => match call.target.as_str() {
                        "primary" => "cancelPrimary",
                        "secondary" => "cancelSecondary",
                        "again" => "cancelAgain",
                        _ => return Err("no authored control for this cancellation"),
                    },
                    Work::Clock { .. } if host.holds_timer(work) => "disarm",
                    Work::Clock { .. } => return Err("the arm has already retired"),
                };
                let verdict = host.control(control);
                let cancelled = host.cancelled();
                self.dropped = verdict == Verdict::Accepted
                    && match work {
                        Work::Source(call) => cancelled.contains(&E::info(&call.capability).ticket),
                        Work::Clock { .. } => !host.holds_timer(work),
                    };
                self.settled.extend(cancelled);
                Ok(Driven::Turn(verdict))
            }
            Command::Retire(_) | Command::Life { .. } => {
                let sender = *self.senders.first().ok_or("no fixture sender")?;
                let visible = owner_live(&witness.observation, sender, None);
                if visible == owner_live(before, sender, None) {
                    return Err("no change to a fixture sender's visibility");
                }
                Ok(Driven::Turn(host.control(if visible {
                    "activate"
                } else {
                    "retire"
                })))
            }
            _ => Err("command supplies only the schedule witness"),
        }
    }

    fn project(
        &mut self,
        response: &mut Response,
        before: &Observation,
        barrier: Option<&[TurnOutcome]>,
    ) {
        if let Some(host) = &mut self.host {
            self.waiting.extend(host.deliveries());
            self.settled.extend(host.cancelled());
        }
        self.project_collected(response, before, barrier);
    }

    /// Projects the step onto the witness. `barrier` holds the turns a synchronous
    /// press drained, its own turn last; each earlier one fills a waited response.
    fn project_collected(
        &mut self,
        response: &mut Response,
        before: &Observation,
        barrier: Option<&[TurnOutcome]>,
    ) {
        if self.host.is_some() {
            let mut missing = BTreeSet::new();
            for record in response
                .waited
                .iter_mut()
                .filter_map(|waited| waited.records.last_mut())
                .chain(response.records.last_mut())
            {
                for &ticket in &record.released {
                    if let Some(work) = self.waiting.pop_front() {
                        self.bindings
                            .insert(ticket, (response.observation.session, work));
                    } else {
                        missing.insert(ticket);
                    }
                }
                if !missing.is_empty() {
                    record.released.retain(|id| !missing.contains(id));
                }
            }
            if !missing.is_empty() {
                self.problems
                    .push(format!("Engine issued no work for {missing:?}"));
                for observation in response
                    .waited
                    .iter_mut()
                    .map(|waited| &mut waited.observation)
                    .chain(std::iter::once(&mut response.observation))
                {
                    observation
                        .outbox
                        .retain(|w| !missing.contains(&w.identity.ticket));
                    observation
                        .capabilities
                        .retain(|w| !missing.contains(&w.work.identity.ticket));
                }
            }
            if self.waiting.len() > response.observation.held.len() {
                self.problems
                    .push("Engine issued work without a released fixture intent".into());
            }
        }
        if let Some(turns) = barrier {
            let mut state = self.observed.state.clone();
            let mut revision = self.observed.revision;
            let drained = turns.len().saturating_sub(1);
            for (index, turn) in turns[..drained].iter().enumerate() {
                let prev = state.clone();
                if turn.verdict == Verdict::Accepted {
                    for &(key, value) in &turn.writes {
                        state.insert(key, value);
                    }
                }
                revision += u64::from(state != prev);
                if let Some(waited) = response.waited.get_mut(index) {
                    waited.verdict = turn.verdict;
                    waited.observation.state = state.clone();
                    waited.observation.revision = revision;
                    waited.observation.queued =
                        before.queued.get(index + 1..).unwrap_or_default().to_vec();
                    waited
                        .records
                        .last_mut()
                        .expect("waited witness record")
                        .verdict = waited.verdict;
                }
            }
        }
        let observed = &mut response.observation;
        if let Some(host) = &self.host {
            observed.state = host.state();
        } else {
            observed.state.clone_from(&self.observed.state);
        }
        observed.queued = self
            .queue
            .iter()
            .map(|&(owner, action, _)| (owner, action))
            .collect();
        // Each settled turn that changed a rendered slot advances the revision,
        // the turns a barrier drained among them.
        let changed = u64::from(observed.state != self.observed.state);
        let turns = self.host.as_ref().map_or(0, |host| host.effects.changes);
        observed.revision = self.observed.revision + turns.max(changed);
        self.observed = observed.clone();
    }
}

fn owner_live(observation: &Observation, mut id: OwnerId, hidden: Option<OwnerId>) -> bool {
    loop {
        if hidden == Some(id) {
            return false;
        }
        let Some(owner) = observation.owners.iter().find(|owner| owner.id == id) else {
            return false;
        };
        if !matches!(owner.life, Life::Active | Life::HiddenKept) {
            return false;
        }
        match owner.parent {
            Some(parent) => id = parent,
            None => return true,
        }
    }
}

impl<E: Boundary> DoorSubject for Subject<'_, E> {
    fn step(&mut self, command: Command) -> Response {
        self.try_step(command)
            .unwrap_or_else(|reason| panic!("{reason}"))
    }

    fn observe(&self) -> Observation {
        self.observed.clone()
    }

    fn records(&self) -> Vec<Record> {
        self.records.clone()
    }

    fn state_key(&self) -> Vec<u8> {
        let inputs: Vec<_> = self.records.iter().map(|r| r.input.to_text()).collect();
        inputs.join("\n").into_bytes()
    }
}
