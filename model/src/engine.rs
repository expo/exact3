use crate::*;
#[allow(unused_imports)]
use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Owner,
    Generation,
    EarlyEffect,
    RefusedCapability,
    OneShot,
    Subscription,
    OutboxCheckpoint,
    Suspension,
    Session,
    LostDurable,
    DoubleDurable,
    InlineAnswer,
    Evaluation,
    NoopRevision,
    Cancellation,
    NetworkOrder,
    ReadLedger,
    Record,
    LostEffect,
    LostAck,
    Press,
    Revive,
    PauseDropsQueue,
    KeepCancelledQueue,
    RefuseAll,
    SupersededAttempt,
    StaleBarrier,
    TerminalOutcome,
    SyncOvertake,
    LostHeld,
    RestoreRecord,
    ReloadHeld,
    LostHeldRecovery,
    PausedHeld,
    PrematureRecovery,
    EndBarrier,
    SuspendedPress,
    FullQueuePress,
    UnrecordedCreate,
    HistoryRecord,
    NetRevision,
    HeldIssueTurn,
    RestoreIssueTurn,
    DropVerdict,
    ReloadCancellationRecord,
    RefusedKeeps,
    SilentSpend,
    DoorSpends,
}

macro_rules! faulty {
    ($model:expr, $fault:ident) => {{
        #[cfg(test)]
        {
            $model.fault == Some(Fault::$fault)
        }
        #[cfg(not(test))]
        {
            false
        }
    }};
}

/// The complete declared durable world. UI owners, queues, suspension and UI
/// capabilities are deliberately absent. A store implementation may encode this
/// value; this model makes no storage-crash atomicity claim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurableState {
    pub(crate) session: u64,
    pub(crate) state: State,
    pub(crate) capabilities: Vec<CapabilityView>,
    pub(crate) requests: Vec<RequestRecord>,
    pub(crate) held: Vec<HeldWork>,
    pub(crate) next_ticket: u64,
    pub(crate) next_operation: u64,
}

/// All mutable state, including identity allocation, belongs to this session.
#[derive(Clone)]
pub struct Model<A: App> {
    app: A,
    session: u64,
    generation: u64,
    owners: BTreeMap<OwnerId, Owner>,
    next_owner: u64,
    state: State,
    revision: u64,
    capabilities: BTreeMap<Ticket, CapabilityView>,
    outbox: Vec<Work>,
    held: Vec<HeldWork>,
    requests: BTreeMap<u64, RequestRecord>,
    next_ticket: u64,
    next_operation: u64,
    queue: VecDeque<(OwnerId, u16)>,
    records: Vec<Record>,
    suspended: bool,
    ended: bool,
    refuse_next: bool,
    press: PressMode,
    durable: Option<DurableState>,
    #[cfg(test)]
    pub(crate) fault: Option<Fault>,
}

impl<A: App> Model<A> {
    /// The host supplies a unique session namespace; restoration advances it.
    /// Namespaces must leave room for the explored number of restorations.
    pub fn new(app: A, session: u64, press: PressMode) -> Self {
        Self {
            state: app.initial(),
            app,
            session,
            generation: 0,
            owners: BTreeMap::from([(
                0,
                Owner {
                    id: 0,
                    parent: None,
                    kind: OwnerKind::Session,
                    key: 0,
                    life: Life::Active,
                },
            )]),
            next_owner: 1,
            revision: 0,
            capabilities: BTreeMap::new(),
            outbox: vec![],
            held: vec![],
            requests: BTreeMap::new(),
            next_ticket: 1,
            next_operation: 1,
            queue: VecDeque::new(),
            records: vec![],
            suspended: false,
            ended: false,
            refuse_next: false,
            press,
            durable: None,
            #[cfg(test)]
            fault: None,
        }
    }

    fn create_owner(
        &mut self,
        parent: OwnerId,
        kind: OwnerKind,
        key: u64,
    ) -> Result<OwnerId, Verdict> {
        let parent_owner = self.owners.get(&parent).ok_or(Verdict::InvalidOwner)?;
        let valid_child = matches!(
            (parent_owner.kind, kind),
            (OwnerKind::Session, OwnerKind::Visit)
                | (OwnerKind::Visit, OwnerKind::Component)
                | (
                    OwnerKind::Component,
                    OwnerKind::Component | OwnerKind::Argument
                )
        );
        if self.ended || parent_owner.life != Life::Active || !valid_child {
            return Err(Verdict::InvalidOwner);
        }
        if let Some(owner) = self.owners.values().find(|o| {
            o.parent == Some(parent) && o.kind == kind && o.key == key && o.life != Life::Retired
        }) {
            return Ok(owner.id);
        }
        let id = self.next_owner;
        self.next_owner += 1;
        self.owners.insert(
            id,
            Owner {
                id,
                parent: Some(parent),
                kind,
                key,
                life: Life::Active,
            },
        );
        Ok(id)
    }

    /// End and consume this session. Only the returned world survives.
    pub fn into_durable(mut self) -> DurableState {
        if !self.ended {
            self.step(Command::End);
        }
        self.durable
            .take()
            .expect("ended session has a durable world")
    }

    /// Restore after the old session value has been destroyed. The caller
    /// supplies the same app contract and keeps old carrier capabilities.
    pub fn from_durable(app: A, durable: DurableState, press: PressMode) -> Self {
        let mut model = Self::new(app, durable.session, press);
        model.step(Command::RestoreFrom(Box::new(durable)));
        model
    }

    fn load_checkpoint(&mut self, durable: DurableState, record: &mut Record) {
        self.session = durable.session;
        self.capabilities = durable
            .capabilities
            .iter()
            .map(|v| (v.work.identity.ticket, v.clone()))
            .collect();
        self.outbox = durable
            .capabilities
            .iter()
            .map(|v| v.work.clone())
            .collect();
        // Checkpoint tickets are adopted into this trace, not transmitted again.
        record
            .released
            .extend(self.outbox.iter().map(|w| w.identity.ticket));
        self.requests = durable
            .requests
            .iter()
            .map(|r| (r.operation, r.clone()))
            .collect();
        if !faulty!(self, RestoreIssueTurn) {
            for request in self.requests.values_mut() {
                request.issued_turn = record.index;
            }
        }
        self.held = durable.held.clone();
        self.next_ticket = durable.next_ticket;
        self.next_operation = durable.next_operation;
        self.next_owner = 1;
        self.revision = 0;
        self.queue.clear();
        self.durable = Some(durable);
        self.ended = true;
    }

    fn owner_verdict(&self, mut id: OwnerId) -> Result<(), Verdict> {
        loop {
            let owner = self.owners.get(&id).ok_or(Verdict::OwnerGone)?;
            match owner.life {
                Life::Retired => return Err(Verdict::OwnerGone),
                Life::Inactive => return Err(Verdict::OwnerInactive),
                Life::HiddenPaused => return Err(Verdict::OwnerPaused),
                Life::Active | Life::HiddenKept => {}
            }
            match owner.parent {
                Some(parent) => id = parent,
                None => return Ok(()),
            }
        }
    }

    fn change_life(&mut self, id: OwnerId, life: Life) -> Verdict {
        if id == 0 {
            return Verdict::InvalidOwner;
        }
        let Some(owner) = self.owners.get(&id) else {
            return Verdict::OwnerGone;
        };
        if owner.life == Life::Retired {
            return Verdict::OwnerGone;
        }
        let mut affected = vec![id];
        if matches!(life, Life::Inactive | Life::Retired) {
            let mut cursor = 0;
            while cursor < affected.len() {
                let parent = affected[cursor];
                affected.extend(
                    self.owners
                        .values()
                        .filter(|o| o.parent == Some(parent))
                        .map(|o| o.id),
                );
                cursor += 1;
            }
        }
        let revive = faulty!(self, Revive);
        for affected_id in &affected {
            let owner = self.owners.get_mut(affected_id).expect("known descendant");
            if owner.life != Life::Retired || revive {
                owner.life = life;
            }
        }
        if matches!(life, Life::Inactive | Life::Retired) && !faulty!(self, Cancellation) {
            if !faulty!(self, KeepCancelledQueue) {
                self.queue.retain(|(owner, _)| !affected.contains(owner));
            }
            self.held.retain(|work| {
                let keep = matches!(work.intent.kind, Kind::Durable(_))
                    || !affected.contains(&work.intent.owner);
                if !keep {
                    self.requests
                        .get_mut(&work.operation)
                        .expect("held request")
                        .outcome = Outcome::Unknown;
                }
                keep
            });
            for view in self.capabilities.values_mut() {
                if view.work.identity.class() == Class::Ui
                    && affected.contains(&view.work.identity.owner)
                    && matches!(view.status, Status::Pending { .. })
                {
                    view.status = Status::Cancelled;
                    let request = self
                        .requests
                        .get_mut(&view.work.operation)
                        .expect("issued request");
                    if request.outcome == Outcome::Pending {
                        request.outcome = Outcome::Unknown;
                    }
                }
            }
        }
        Verdict::Accepted
    }

    fn hold_or_release(&mut self, intent: Intent, record: &mut Record) {
        let operation = self.next_operation;
        self.next_operation += 1;
        let mut intent = intent;
        if matches!(intent.kind, Kind::Durable(_)) {
            intent.owner = 0;
        }
        self.requests.insert(
            operation,
            RequestRecord {
                operation,
                issued_turn: record.index,
                tickets: vec![],
                accepted: vec![],
                outcome: Outcome::Pending,
                source: intent.source,
            },
        );
        self.held.push(HeldWork { operation, intent });
        self.release_ready(record);
    }

    fn release_ready(&mut self, record: &mut Record) {
        let held = core::mem::take(&mut self.held);
        for work in held {
            let blocked = match work.intent.ordering {
                Ordering::Independent => false,
                Ordering::Read(key) | Ordering::Send(key) => {
                    self.capabilities.values().any(|v| {
                        v.transport_pending
                            && v.work.operation < work.operation
                            && v.work.intent.ordering == Ordering::Send(key)
                    }) || self.held.iter().any(|v| {
                        v.operation < work.operation && v.intent.ordering == Ordering::Send(key)
                    })
                }
            };
            let paused = !matches!(work.intent.kind, Kind::Durable(_))
                && self.owner_verdict(work.intent.owner) == Err(Verdict::OwnerPaused);
            if (paused && !faulty!(self, PausedHeld)) || (blocked && !faulty!(self, NetworkOrder)) {
                if !faulty!(self, LostHeld) {
                    self.held.push(work);
                }
            } else {
                self.release(work.intent, Some(work.operation), record);
            }
        }
    }

    fn finish_transport(&mut self, ticket: Ticket, outcome: Outcome, record: &mut Record) {
        let terminal_fault = faulty!(self, TerminalOutcome);
        let view = self.capabilities.get_mut(&ticket).expect("issued work");
        view.transport_pending = false;
        view.status = Status::Cancelled;
        let request = self
            .requests
            .get_mut(&view.work.operation)
            .expect("issued request");
        if request.outcome == Outcome::Pending || terminal_fault {
            request.outcome = outcome;
        }
        self.release_ready(record);
    }

    fn release(&mut self, intent: Intent, operation: Option<u64>, record: &mut Record) -> Work {
        let operation = operation.unwrap_or_else(|| {
            let operation = self.next_operation;
            self.next_operation += 1;
            operation
        });
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        let owner = if matches!(intent.kind, Kind::Durable(_)) {
            0
        } else {
            intent.owner
        };
        let work = Work {
            identity: CapabilityInfo {
                ticket,
                session: self.session,
                generation: self.generation,
                owner,
                kind: intent.kind,
            },
            intent: Intent { owner, ..intent },
            operation,
        };
        self.capabilities.insert(
            ticket,
            CapabilityView {
                work: work.clone(),
                status: Status::Pending { next: 0 },
                transport_pending: true,
            },
        );
        self.outbox.push(work.clone());
        let held_issue_fault = faulty!(self, HeldIssueTurn);
        let restore_issue_fault = faulty!(self, RestoreIssueTurn);
        let request = self.requests.entry(operation).or_insert(RequestRecord {
            operation,
            issued_turn: record.index,
            tickets: vec![],
            accepted: vec![],
            outcome: Outcome::Pending,
            source: work.intent.source,
        });
        if !(held_issue_fault && request.tickets.is_empty()
            || restore_issue_fault && !request.tickets.is_empty())
        {
            request.issued_turn = record.index;
        }
        request.tickets.push(ticket);
        record.released.push(ticket);
        work
    }

    fn turn(
        &mut self,
        input: Input,
        consumed: Option<(Ticket, Completion)>,
        record: &mut Record,
    ) -> Verdict {
        let mut reads = Reads::new(&self.state);
        let proposed = self.app.propose(input, &mut reads);
        record.reads = reads.finish();
        if faulty!(self, ReadLedger)
            && let Some(value) = record.reads.values_mut().next()
        {
            *value += 1;
        }
        let proposal = match proposed {
            Ok(proposal) => proposal,
            Err(verdict) => return verdict,
        };
        record.proposal = proposal.clone();
        for intent in &proposal.effects {
            if !matches!(intent.kind, Kind::Durable(_))
                && let Err(verdict) = self.owner_verdict(intent.owner)
            {
                return verdict;
            }
        }
        if self.refuse_next || faulty!(self, RefuseAll) {
            self.refuse_next = false;
            if faulty!(self, EarlyEffect)
                || faulty!(self, RefusedCapability)
                || faulty!(self, OutboxCheckpoint)
            {
                let outbox = self.outbox.clone();
                let capabilities = self.capabilities.clone();
                for intent in &proposal.effects {
                    self.release(intent.clone(), None, record);
                }
                if faulty!(self, RefusedCapability) {
                    self.outbox = outbox;
                }
                if faulty!(self, OutboxCheckpoint) {
                    self.capabilities = capabilities;
                }
            }
            return Verdict::CommitRefused;
        }
        let final_values: State = proposal.writes.iter().map(|w| (w.key, w.value)).collect();
        let mut changed = final_values
            .iter()
            .any(|(key, value)| self.state.get(key).copied().unwrap_or(0) != *value);
        for write in &proposal.writes {
            if self.state.get(&write.key) != Some(&write.value) {
                self.state.insert(write.key, write.value);
                if faulty!(self, NetRevision) {
                    changed = true;
                }
            }
        }
        if faulty!(self, Evaluation)
            && let Some(write) = proposal.writes.first()
        {
            self.state.insert(write.key, write.value + 1);
        }
        if changed || faulty!(self, NoopRevision) {
            self.revision += 1;
        }
        if let Some((ticket, completion)) = consumed {
            let one_shot_fault = faulty!(self, OneShot);
            let view = self
                .capabilities
                .get_mut(&ticket)
                .expect("validated capability");
            view.status = match view.work.identity.kind {
                Kind::Subscription => Status::Pending {
                    next: completion.sequence + 1,
                },
                _ if one_shot_fault => Status::Pending { next: 0 },
                _ => Status::Consumed,
            };
            if !matches!(view.work.identity.kind, Kind::Subscription) {
                view.transport_pending = false;
            }
            let request = self
                .requests
                .get_mut(&view.work.operation)
                .expect("issued request");
            request.accepted.push(completion);
            if !matches!(view.work.identity.kind, Kind::Subscription) {
                request.outcome = Outcome::Landed(completion.answer);
            }
        }
        self.release_ready(record);
        for intent in proposal.effects {
            if faulty!(self, LostEffect) {
                continue;
            }
            self.hold_or_release(intent, record);
            if faulty!(self, InlineAnswer) {
                let work = self.outbox.last().expect("released effect");
                let mut reads = Reads::new(&self.state);
                if let Ok(answer) = self.app.propose(
                    Input::Completion {
                        owner: work.identity.owner,
                        handler: work.intent.handler,
                        completion: Completion {
                            sequence: 0,
                            answer: Answer::Value(1),
                        },
                    },
                    &mut reads,
                ) {
                    for write in answer.writes {
                        self.state.insert(write.key, write.value);
                    }
                }
            }
        }
        Verdict::Accepted
    }

    /// Delivery and drop share continuation validation; carrier cleanup is separate.
    fn ticket_verdict(
        &self,
        cap: &Capability,
        completion: Option<Completion>,
    ) -> Result<(), Verdict> {
        self.check_session(cap.session)?;
        if cap.class() == Class::Ui
            && cap.generation != self.generation
            && !faulty!(self, Generation)
        {
            return Err(Verdict::StaleGeneration);
        }
        if self.ended {
            return Err(Verdict::Ended);
        }
        if self.suspended && !faulty!(self, Suspension) {
            return Err(Verdict::Suspended);
        }
        if !faulty!(self, Owner) {
            self.owner_verdict(cap.owner)?;
        }
        let view = self
            .capabilities
            .get(&cap.ticket)
            .ok_or(Verdict::UnknownCapability)?;
        if view.work.identity != cap.info() {
            return Err(Verdict::UnknownCapability);
        }
        match view.status {
            Status::Consumed => Err(Verdict::Consumed),
            Status::Cancelled => Err(Verdict::Cancelled),
            Status::Pending { next }
                if completion.is_some_and(|c| c.sequence != next)
                    && !faulty!(self, Subscription) =>
            {
                Err(Verdict::OutOfOrder)
            }
            _ => Ok(()),
        }
    }

    fn finish_refused_transport(
        &mut self,
        cap: &Capability,
        verdict: Verdict,
        record: &mut Record,
    ) {
        if matches!(
            verdict,
            Verdict::StaleGeneration
                | Verdict::OwnerGone
                | Verdict::OwnerInactive
                | Verdict::Cancelled
        ) && self
            .capabilities
            .get(&cap.ticket)
            .is_some_and(|v| v.transport_pending)
            && !(verdict == Verdict::StaleGeneration && faulty!(self, StaleBarrier))
        {
            self.finish_transport(cap.ticket, Outcome::Unknown, record);
        }
    }

    fn accept_delivery(
        &mut self,
        cap: Capability,
        completion: Completion,
        record: &mut Record,
    ) -> Verdict {
        if let Err(verdict) = self.ticket_verdict(&cap, Some(completion)) {
            self.finish_refused_transport(&cap, verdict, record);
            if faulty!(self, DoorSpends) && verdict == Verdict::Suspended {
                self.spend(cap.ticket, verdict, record);
            }
            return verdict;
        }
        let view = self
            .capabilities
            .get(&cap.ticket)
            .expect("validated capability");
        let handler = view.work.intent.handler;
        let verdict = self.turn(
            Input::Completion {
                owner: cap.owner,
                handler,
                completion,
            },
            Some((cap.ticket, completion)),
            record,
        );
        if verdict != Verdict::Accepted && !faulty!(self, RefusedKeeps) {
            self.spend(cap.ticket, verdict, record);
        }
        verdict
    }

    /// The door admitted this completion and its commit was refused: its
    /// capability is spent, a subscription's included, since a later element
    /// would land past a gap, and its request reports the cause (LLP 1172.005
    /// E12). Finishing its transport releases work an earlier commit held
    /// behind it; nothing the refused turn proposed is released.
    fn spend(&mut self, ticket: Ticket, cause: Verdict, record: &mut Record) {
        let silent = faulty!(self, SilentSpend);
        let view = self
            .capabilities
            .get_mut(&ticket)
            .expect("admitted capability");
        view.status = Status::Consumed;
        view.transport_pending = false;
        if !silent {
            let request = self
                .requests
                .get_mut(&view.work.operation)
                .expect("issued request");
            request.outcome = Outcome::Refused(cause);
        }
        self.release_ready(record);
    }

    /// Direct delivery has the same validation and recording as transport delivery.
    pub fn deliver(&mut self, capability: Capability, completion: Completion) -> Verdict {
        let input = if capability.session != self.session {
            Command::ForeignDelivery {
                session: capability.session,
                ticket: capability.ticket,
                completion,
            }
        } else {
            Command::Deliver {
                ticket: capability.ticket,
                completion,
            }
        };
        let mut record = Record::new(self.records.len() as u64, input);
        record.verdict = self.accept_delivery(capability, completion, &mut record);
        let verdict = record.verdict;
        self.records.push(record);
        verdict
    }

    pub fn capability(&self, ticket: Ticket) -> Option<Capability> {
        self.capabilities.get(&ticket).map(|view| {
            let c = &view.work.identity;
            Capability {
                ticket: c.ticket,
                session: c.session,
                generation: c.generation,
                owner: c.owner,
                kind: c.kind,
            }
        })
    }

    fn check_session(&self, session: u64) -> Result<(), Verdict> {
        if session != self.session && !faulty!(self, Session) {
            Err(Verdict::WrongSession)
        } else {
            Ok(())
        }
    }

    fn restore(&mut self, record: &mut Record) -> Verdict {
        if !self.ended {
            return Verdict::NotEnded;
        }
        self.session += 1;
        self.generation = 0;
        let durable = self
            .durable
            .as_ref()
            .expect("ended session has a durable world");
        self.state = self.app.initial();
        self.state.extend(durable.state.clone());
        if faulty!(self, LostAck) {
            self.state = self.app.initial();
        }
        self.suspended = false;
        self.ended = false;
        self.refuse_next = false;
        self.owners.retain(|id, _| *id == 0);
        self.owners.get_mut(&0).expect("session owner").life = Life::Active;
        let pending: Vec<_> = durable
            .capabilities
            .iter()
            .filter(|v| {
                matches!(v.work.identity.kind, Kind::Durable(_))
                    && self.requests[&v.work.operation].outcome == Outcome::Pending
            })
            .map(|v| v.work.clone())
            .collect();
        let held = durable.held.clone();
        self.held.clear();
        let mut recovered = BTreeMap::new();
        for work in pending {
            if !faulty!(self, SupersededAttempt) || !recovered.contains_key(&work.operation) {
                let view = self
                    .capabilities
                    .get_mut(&work.identity.ticket)
                    .expect("known work");
                view.status = Status::Cancelled;
                view.transport_pending = false;
            }
            recovered.entry(work.operation).or_insert(work.intent);
        }
        if !faulty!(self, LostHeldRecovery) {
            for work in held {
                recovered.entry(work.operation).or_insert(work.intent);
            }
        }
        for (operation, intent) in recovered {
            match intent.kind {
                Kind::Durable(Recovery::Idempotent) if !faulty!(self, LostDurable) => {
                    if faulty!(self, PrematureRecovery) {
                        self.release(intent, Some(operation), record);
                    } else {
                        self.held.push(HeldWork { operation, intent });
                    }
                }
                Kind::Durable(Recovery::Unknown) => {
                    self.requests
                        .get_mut(&operation)
                        .expect("known request")
                        .outcome = Outcome::Unknown;
                }
                _ => {}
            }
        }
        self.release_ready(record);
        if faulty!(self, DoubleDurable) {
            let landed: Vec<_> = self
                .capabilities
                .values()
                .filter(|v| {
                    matches!(v.work.identity.kind, Kind::Durable(_))
                        && matches!(self.requests[&v.work.operation].outcome, Outcome::Landed(_))
                })
                .map(|v| v.work.clone())
                .collect();
            for work in landed {
                self.release(work.intent, Some(work.operation), record);
            }
        }
        Verdict::Accepted
    }

    fn execute(&mut self, command: Command, record: &mut Record) -> Verdict {
        if self.ended
            && !matches!(
                command,
                Command::Restore
                    | Command::RestoreFrom(_)
                    | Command::Drop(_)
                    | Command::Deliver { .. }
                    | Command::ForeignDelivery { .. }
                    | Command::Delay
            )
        {
            return Verdict::Ended;
        }
        match command {
            Command::ForeignDelivery { session, .. } => match self.check_session(session) {
                Err(verdict) => verdict,
                Ok(()) => Verdict::UnknownCapability,
            },
            Command::Call {
                call,
                owner,
                action,
            } => {
                if let Err(verdict) = self.owner_verdict(owner) {
                    return verdict;
                }
                let posted = matches!(call, Call::Posted)
                    || (call == Call::Sync(SyncCall::Press) && self.press == PressMode::Posted);
                if posted
                    || (!self.queue.is_empty() && !faulty!(self, SyncOvertake))
                    || (self.suspended && !faulty!(self, SuspendedPress))
                {
                    if posted && self.queue.len() >= 8 {
                        return Verdict::QueueFull;
                    }
                    self.queue.push_back((owner, action));
                    Verdict::Queued
                } else if self.suspended {
                    Verdict::Suspended
                } else {
                    let action = if call == Call::Sync(SyncCall::Press) && faulty!(self, Press) {
                        2
                    } else {
                        action
                    };
                    self.turn(Input::Action { owner, action }, None, record)
                }
            }
            Command::Drain => {
                if self.suspended {
                    return Verdict::Suspended;
                }
                let Some(&(owner, action)) = self.queue.front() else {
                    return Verdict::Idle;
                };
                if let Err(verdict) = self.owner_verdict(owner) {
                    if verdict != Verdict::OwnerPaused || faulty!(self, PauseDropsQueue) {
                        self.queue.pop_front();
                    }
                    return verdict;
                }
                self.queue.pop_front();
                self.turn(Input::Action { owner, action }, None, record)
            }
            Command::Deliver { ticket, completion } => {
                if !self.capabilities.contains_key(&ticket) {
                    return Verdict::UnknownCapability;
                }
                self.accept_delivery(
                    self.capability(ticket).expect("issued capability"),
                    completion,
                    record,
                )
            }
            Command::Delay => Verdict::Delayed,
            Command::Drop(ticket) => {
                let Some(cap) = self.capability(ticket) else {
                    return Verdict::UnknownCapability;
                };
                if faulty!(self, DropVerdict) && !self.capabilities[&ticket].transport_pending {
                    return Verdict::Consumed;
                }
                let overwrite_terminal = faulty!(self, TerminalOutcome)
                    && matches!(
                        self.requests[&self.capabilities[&ticket].work.operation].outcome,
                        Outcome::Landed(_)
                    );
                if !overwrite_terminal && let Err(verdict) = self.ticket_verdict(&cap, None) {
                    self.finish_refused_transport(&cap, verdict, record);
                    return verdict;
                }
                self.finish_transport(ticket, Outcome::Unknown, record);
                Verdict::Dropped
            }
            Command::Retire(owner) => self.change_life(owner, Life::Retired),
            Command::Life { owner, life } => {
                let verdict = self.change_life(owner, life);
                if verdict == Verdict::Accepted {
                    self.release_ready(record);
                }
                verdict
            }
            Command::Create { parent, kind, key } => match self.create_owner(parent, kind, key) {
                Ok(_) => Verdict::Accepted,
                Err(verdict) => verdict,
            },
            Command::Suspend => {
                self.suspended = true;
                Verdict::Accepted
            }
            Command::Resume => {
                self.suspended = false;
                Verdict::Accepted
            }
            Command::Reload => {
                let omit_cancellation = faulty!(self, ReloadCancellationRecord);
                if !faulty!(self, ReloadHeld) {
                    self.held.retain(|work| {
                        let keep = matches!(work.intent.kind, Kind::Durable(_));
                        if !keep {
                            if !omit_cancellation {
                                record.cancelled.push(work.operation);
                            }
                            self.requests
                                .get_mut(&work.operation)
                                .expect("held request")
                                .outcome = Outcome::Unknown;
                        }
                        keep
                    });
                }
                self.generation += 1;
                Verdict::Accepted
            }
            Command::RefuseNext => {
                self.refuse_next = true;
                Verdict::Accepted
            }
            Command::End => {
                let state = self
                    .app
                    .durable_keys()
                    .into_iter()
                    .filter_map(|key| self.state.get(&key).map(|v| (key, *v)))
                    .collect();
                let capabilities: Vec<_> = self
                    .capabilities
                    .values()
                    .filter(|v| v.work.identity.class() == Class::Durable)
                    .cloned()
                    .collect();
                let requests = self
                    .requests
                    .values()
                    .filter(|r| {
                        capabilities.iter().any(|v| v.work.operation == r.operation)
                            || self.held.iter().any(|v| {
                                v.operation == r.operation
                                    && matches!(v.intent.kind, Kind::Durable(_))
                            })
                    })
                    .cloned()
                    .collect();
                self.durable = Some(DurableState {
                    session: self.session,
                    state,
                    capabilities,
                    requests,
                    held: self
                        .held
                        .iter()
                        .filter(|v| matches!(v.intent.kind, Kind::Durable(_)))
                        .cloned()
                        .collect(),
                    next_ticket: self.next_ticket,
                    next_operation: self.next_operation,
                });
                let faulty_end_barrier = faulty!(self, EndBarrier);
                for view in self.capabilities.values_mut() {
                    if view.work.identity.class() == Class::Ui
                        && (!faulty_end_barrier || matches!(view.status, Status::Pending { .. }))
                    {
                        if matches!(view.status, Status::Pending { .. }) {
                            view.status = Status::Cancelled;
                        }
                        view.transport_pending = false;
                        let request = self
                            .requests
                            .get_mut(&view.work.operation)
                            .expect("known request");
                        if request.outcome == Outcome::Pending {
                            request.outcome = Outcome::Unknown;
                        }
                    }
                }
                for work in &self.held {
                    if !matches!(work.intent.kind, Kind::Durable(_)) {
                        self.requests
                            .get_mut(&work.operation)
                            .expect("held request")
                            .outcome = Outcome::Unknown;
                    }
                }
                self.held
                    .retain(|work| matches!(work.intent.kind, Kind::Durable(_)));
                self.queue.clear();
                self.ended = true;
                Verdict::Accepted
            }
            Command::Restore => self.restore(record),
            Command::RestoreFrom(durable) => {
                self.load_checkpoint(*durable, record);
                self.restore(record)
            }
        }
    }
}

impl<A: App> DoorSubject for Model<A> {
    fn step(&mut self, command: Command) -> Response {
        let start = self.records.len();
        let synchronous = matches!(command, Command::Call { call: Call::Sync(s), .. }
            if s != SyncCall::Press || self.press == PressMode::Synchronous);
        let mut waited = vec![];
        let press_overloaded = matches!(
            command,
            Command::Call {
                call: Call::Sync(SyncCall::Press),
                ..
            }
        ) && self.queue.len() >= 8
            && faulty!(self, FullQueuePress);
        if synchronous && press_overloaded {
            let mut record = Record::new(start as u64, command);
            record.verdict = Verdict::QueueFull;
            self.records.push(record.clone());
            return Response {
                verdict: Verdict::QueueFull,
                observation: self.observe(),
                records: vec![record],
                waited,
            };
        }
        if synchronous
            && !press_overloaded
            && !self.ended
            && !self.suspended
            && !faulty!(self, SyncOvertake)
        {
            while let Some(&(owner, _)) = self.queue.front() {
                if self.owner_verdict(owner).is_err() {
                    break;
                }
                let mut response = self.step(Command::Drain);
                for request in self.requests.values_mut().filter(|r| {
                    response.records[0]
                        .released
                        .iter()
                        .any(|t| r.tickets.last() == Some(t))
                }) {
                    request.issued_turn = start as u64;
                }
                response.observation = self.observe();
                response.records[0].index = waited.len() as u64;
                waited.push(response);
            }
            self.records.truncate(start);
            for request in self.requests.values_mut().filter(|r| {
                waited.iter().any(|w| {
                    w.records[0]
                        .released
                        .iter()
                        .any(|t| r.tickets.last() == Some(t))
                })
            }) {
                request.issued_turn = start as u64;
            }
        }
        let mut record = Record::new(start as u64, command.clone());
        record.waited = waited.iter().flat_map(|r| r.records.clone()).collect();
        record.verdict = self.execute(command, &mut record);
        if faulty!(self, RestoreRecord) && matches!(record.input, Command::RestoreFrom(_)) {
            record.input = Command::Restore;
        }
        if faulty!(self, Record) {
            record.input = Command::Delay;
        }
        let verdict = record.verdict;
        if !(faulty!(self, UnrecordedCreate) && matches!(record.input, Command::Create { .. })) {
            self.records.push(record.clone());
        }
        Response {
            verdict,
            observation: self.observe(),
            records: vec![record],
            waited,
        }
    }
    fn observe(&self) -> Observation {
        Observation {
            session: self.session,
            generation: self.generation,
            ended: self.ended,
            suspended: self.suspended,
            state: self.state.clone(),
            revision: self.revision,
            owners: self.owners.values().cloned().collect(),
            capabilities: self.capabilities.values().cloned().collect(),
            outbox: self.outbox.clone(),
            requests: self.requests.values().cloned().collect(),
            held: self.held.clone(),
            queued: self.queue.iter().copied().collect(),
            refuse_next: self.refuse_next,
        }
    }
    fn records(&self) -> Vec<Record> {
        let mut records = self.records.clone();
        if faulty!(self, HistoryRecord) && records.len() > 1 {
            records.remove(0);
            for (index, record) in records.iter_mut().enumerate() {
                record.index = index as u64;
            }
        }
        records
    }
    fn state_key(&self) -> Vec<u8> {
        // All maps are ordered. History is excluded only where it cannot affect
        // transitions; allocation counters and pending durable data remain.
        let mut observation = self.observe();
        for request in &mut observation.requests {
            request.issued_turn = 0;
        }
        format!(
            "{:?}|{:?}|{}|{}|{}|{}|{:?}",
            observation,
            self.durable,
            self.next_owner,
            self.next_ticket,
            self.next_operation,
            self.press as u8,
            self.app.durable_keys()
        )
        .into_bytes()
    }
}
