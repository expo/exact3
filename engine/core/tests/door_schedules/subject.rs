//! The model owns the fixture's transport ledger. Core owns admission, scalar
//! state, issued capabilities, document publication and the refusal cause.
#[path = "../support/interim_plan.rs"]
mod interim_plan;
use exact_core::{
    demand::{CellId, DemandValue::Int},
    door::{
        CapabilityClass::{self, *},
        CapabilityRecord, Completion, DoorVerdict, OwnerKind, SessionLifecycle,
    },
    CoreFault, CoreSession, CoreVerdict, RefusalCause,
};
use exact_model::{
    fixtures::{Fixture, SOURCE},
    Answer, Call, Command, DoorSubject, Intent, Kind, Model, Observation, Ordering, OwnerId,
    Record, Recovery, Response, Ticket, Verdict, Write,
};
use interim_plan::INTERIM_TEXT_PLAN;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Keep,
    Discard,
}
pub const HOSTS: [Host; 2] = [Host::Keep, Host::Discard];

pub struct Subject {
    pub core: CoreSession,
    pub host: Host,
    ledger: Model<Fixture>,
    fixture: Fixture,
    values: [CellId; 3],
    posted: VecDeque<(OwnerId, u16)>,
    refuse: bool,
    revision: u64,
    // A delayed packet can race cancellation of its host binding.
    packets: BTreeMap<Ticket, CapabilityRecord>,
    bindings: BTreeMap<Ticket, CapabilityRecord>,
    cancelled: BTreeSet<Ticket>,
    history: Vec<Record>,
}
pub fn reply(cap: CapabilityRecord) -> Completion {
    Completion {
        class: cap.class,
        seq: cap.expected_seq,
    }
}
impl Subject {
    pub fn new(fixture: Fixture, host: Host) -> Self {
        let mut core = CoreSession::new(100);
        core.boot_plan(INTERIM_TEXT_PLAN).unwrap();
        let values = std::array::from_fn(|_| core.source(Int(0)).unwrap());
        Self {
            core,
            host,
            ledger: fixture.model(),
            fixture,
            values,
            posted: VecDeque::new(),
            refuse: false,
            revision: 0,
            packets: BTreeMap::new(),
            bindings: BTreeMap::new(),
            cancelled: BTreeSet::new(),
            history: Vec::new(),
        }
    }
    pub fn setup(&mut self) -> Ticket {
        for command in self.fixture.setup() {
            self.step(command);
        }
        *self.packets.keys().next().unwrap()
    }
    pub fn packet(&self, ticket: Ticket) -> CapabilityRecord {
        self.packets[&ticket]
    }
    pub fn retained(&self, ticket: Ticket) -> bool {
        self.bindings.contains_key(&ticket)
    }
    fn issue(&mut self, action: u16, ticket: Ticket) {
        let door = self.core.door();
        let durable = self.fixture == Fixture::Durable && action == 0;
        let scope = if durable {
            door.durable_scope(ticket)
        } else {
            door.ui_scope()
        };
        let class = match (self.fixture, action) {
            (Fixture::Timer, 0) => Timer,
            (Fixture::Subscription, 0) => Subscription,
            _ => Resource,
        };
        let record = door.issue(scope, class).unwrap();
        self.bindings.insert(ticket, record);
        self.packets.insert(ticket, record);
    }
    fn drive(
        &mut self,
        cmd: &Command,
        record: &mut Record,
        effect: impl FnOnce(u64) -> u64,
    ) -> Verdict {
        match *cmd {
            Command::Create { .. } => Verdict::Accepted,
            Command::Call {
                call: Call::Posted,
                action,
                owner,
            } => {
                self.posted.push_back((owner, action));
                Verdict::Queued
            }
            Command::Drain => {
                let Some((owner, action)) = self.posted.pop_front() else {
                    return Verdict::Idle;
                };
                self.core
                    .turn(|t| t.propose_effect(effect(u64::from(action))))
                    .unwrap();
                for released in self.core.drain_effects() {
                    assert_eq!(released, u64::from(action), "released effect payload");
                    let ticket = self.packets.len() as u64 + 1;
                    self.issue(action, ticket);
                    let capability = self.packet(ticket);
                    record.released.push(ticket);
                    record.proposal.effects.push(Intent {
                        owner: if capability.owner_kind == OwnerKind::Durable {
                            0
                        } else {
                            owner
                        },
                        kind: match (capability.owner_kind, capability.class) {
                            (OwnerKind::Durable, _) => Kind::Durable(Recovery::Idempotent),
                            (_, Subscription) => Kind::Subscription,
                            (_, Resource | Timer) => Kind::OneShot,
                        },
                        handler: 0,
                        ordering: if action == 0 {
                            Ordering::Independent
                        } else {
                            Ordering::Read(0)
                        },
                        source: SOURCE,
                    });
                }
                Verdict::Accepted
            }
            Command::Suspend | Command::Resume => {
                self.core.door().set_lifecycle(if *cmd == Command::Suspend {
                    SessionLifecycle::Suspended
                } else {
                    SessionLifecycle::Active
                });
                Verdict::Accepted
            }
            Command::RefuseNext => {
                self.refuse = true;
                Verdict::Accepted
            }
            Command::Drop(ticket) => {
                let Some(&cap) = self.packets.get(&ticket) else {
                    return Verdict::UnknownCapability;
                };
                match self.core.door().cancel(cap) {
                    Ok(()) => {
                        self.cancelled.insert(ticket);
                        if self.host == Host::Discard {
                            self.bindings.remove(&ticket);
                        }
                        Verdict::Dropped
                    }
                    Err(DoorVerdict::InvalidIdentity) if self.cancelled.contains(&ticket) => {
                        Verdict::Cancelled
                    }
                    Err(DoorVerdict::InvalidIdentity) => Verdict::Consumed,
                    other => panic!("unexpected cancellation {other:?}"),
                }
            }
            Command::Reload => {
                self.core.reload_plan(INTERIM_TEXT_PLAN).unwrap();
                if self.host == Host::Discard {
                    self.bindings
                        .retain(|_, c| c.owner_kind == OwnerKind::Durable);
                }
                Verdict::Accepted
            }
            Command::Deliver { ticket, completion } => {
                let Some(mut cap) = self
                    .bindings
                    .get(&ticket)
                    .or_else(|| self.packets.get(&ticket))
                    .copied()
                else {
                    return Verdict::UnknownCapability;
                };
                if cap.class == Subscription {
                    cap.expected_seq = Some(completion.sequence);
                }
                let node = self.core.reader().node_at(0).unwrap().id;
                let mut admitted = false;
                let values = self.values;
                let result = self.core.deliver(cap, reply(cap), |t| {
                    admitted = true;
                    let Int(old) = t.read_cell(values[0])? else {
                        return Err(CoreFault::TypeMismatch);
                    };
                    let Answer::Value(n) = completion.answer else {
                        return Err(CoreFault::InvalidPlan);
                    };
                    let sum = old.checked_add(n).ok_or(CoreFault::IntegerOverflow)?;
                    record.reads.insert(0, old);
                    t.write_cell(values[0], Int(sum))?;
                    record.proposal.writes.push(Write {
                        key: 0,
                        value: sum,
                        source: SOURCE,
                    });
                    t.set_text(node, &sum.to_string())?;
                    if cap.class == CapabilityClass::Subscription {
                        let Int(digits) = t.read_cell(values[1])? else {
                            return Err(CoreFault::TypeMismatch);
                        };
                        let next = digits * 10 + completion.sequence as i64 + 1;
                        record.reads.insert(1, digits);
                        t.write_cell(values[1], Int(next))?;
                        record.proposal.writes.push(Write {
                            key: 1,
                            value: next,
                            source: SOURCE,
                        });
                    }
                    if self.refuse {
                        t.propose_effect(99)?;
                        return Err(CoreFault::DivByZero);
                    }
                    Ok(())
                });
                assert!(
                    self.core.effects().is_empty(),
                    "delivery released an unexpected effect"
                );
                if admitted {
                    self.refuse = false;
                    if self.host == Host::Discard && (cap.class != Subscription || result.is_err())
                    {
                        self.bindings.remove(&ticket);
                    }
                }
                match result {
                    Ok(()) => Verdict::Accepted,
                    Err(CoreVerdict::Refused(RefusalCause::Fault(CoreFault::DivByZero))) => {
                        Verdict::CommitRefused
                    }
                    Err(CoreVerdict::Door(DoorVerdict::WrongSequence)) => Verdict::OutOfOrder,
                    Err(CoreVerdict::Door(DoorVerdict::Suspended)) => Verdict::Suspended,
                    Err(CoreVerdict::Door(DoorVerdict::InvalidIdentity)) => {
                        if cap.owner_kind == OwnerKind::Ui
                            && self.core.door().ui_scope() != cap.scope_id
                        {
                            Verdict::StaleGeneration
                        } else if self.cancelled.contains(&ticket) {
                            Verdict::Cancelled
                        } else {
                            Verdict::Consumed
                        }
                    }
                    other => panic!("unexpected core outcome {other:?}"),
                }
            }
            _ => panic!("unsupported completion fixture command {cmd:?}"),
        }
    }
}
impl Subject {
    fn step_recorded(
        &mut self,
        cmd: Command,
        effect: impl FnOnce(u64) -> u64,
    ) -> (Response, Response) {
        let expected = self.ledger.step(cmd.clone());
        let mut record = Record {
            index: self.history.len() as u64,
            input: cmd.clone(),
            reads: Default::default(),
            proposal: Default::default(),
            verdict: Verdict::Idle,
            released: Vec::new(),
            waited: Vec::new(),
            cancelled: Vec::new(),
        };
        record.verdict = self.drive(&cmd, &mut record, effect);
        if record.verdict == Verdict::Accepted
            && record
                .proposal
                .writes
                .iter()
                .any(|w| record.reads.get(&w.key) != Some(&w.value))
        {
            self.revision += 1;
        }
        let actual = Response {
            verdict: record.verdict,
            observation: self.observe(),
            records: vec![record.clone()],
            waited: Vec::new(),
        };
        self.history.push(record);
        (actual, expected)
    }
}
impl DoorSubject for Subject {
    fn step(&mut self, cmd: Command) -> Response {
        let (actual, expected) = self.step_recorded(cmd.clone(), |effect| effect);
        assert_eq!(
            actual.verdict, expected.verdict,
            "{cmd:?} under {:?}",
            self.host
        );
        assert_eq!(
            actual.records, expected.records,
            "{cmd:?} under {:?}",
            self.host
        );
        assert_eq!(
            actual.observation.state, expected.observation.state,
            "{cmd:?}"
        );
        assert_eq!(
            actual.observation.revision, expected.observation.revision,
            "{cmd:?}"
        );
        actual
    }
    fn observe(&self) -> Observation {
        let mut obs = self.ledger.observe();
        obs.state.clear();
        obs.revision = self.revision;
        obs.queued = self.posted.iter().copied().collect();
        obs.refuse_next = self.refuse;
        for (key, id) in self.values.into_iter().enumerate() {
            let Int(value) = self.core.committed(id).unwrap().value else {
                panic!("scalar fixture")
            };
            obs.state.insert(key as u16, value);
        }
        obs
    }
    fn records(&self) -> Vec<Record> {
        self.history.clone()
    }
    fn state_key(&self) -> Vec<u8> {
        let inputs: Vec<_> = self.history.iter().map(|r| r.input.to_text()).collect();
        format!("{:?} {:?} {}", self.fixture, self.host, inputs.join("\n")).into_bytes()
    }
}

#[test]
fn record_observer_rejects_a_wrong_released_effect_with_the_same_count() {
    for host in HOSTS {
        for (posted, replacement) in [(0, 1), (1, 2)] {
            let mut subject = Subject::new(Fixture::Durable, host);
            if posted == 0 {
                let mut setup = Fixture::Durable.setup();
                assert_eq!(setup.pop(), Some(Command::Drain));
                for command in setup {
                    subject.step(command);
                }
            } else {
                subject.setup();
                subject.step(Command::Call {
                    call: Call::Posted,
                    owner: 3,
                    action: posted,
                });
            }
            let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                subject.step_recorded(Command::Drain, |_| replacement)
            }))
            .unwrap_err();
            let message = failure.downcast_ref::<String>().unwrap();
            assert!(message.contains("released effect payload"), "{message}");
            assert!(
                message.contains(&format!("left: {replacement}")),
                "{message}"
            );
            assert!(message.contains(&format!("right: {posted}")), "{message}");
        }
    }
}
