use alloc::{boxed::Box, collections::BTreeMap, string::String, vec::Vec};

pub type State = BTreeMap<u16, i64>;
pub type OwnerId = u64;
pub type Ticket = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OwnerKind {
    Session,
    Visit,
    Component,
    Argument,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Life {
    Active,
    HiddenKept,
    HiddenPaused,
    Inactive,
    Retired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub id: OwnerId,
    pub parent: Option<OwnerId>,
    pub kind: OwnerKind,
    pub key: u64,
    pub life: Life,
}

/// Recursive component instance identity mapped to `Owner { kind: Component }`
/// (LLP 1191 S0, consumed by LLP 1192 S1).
///
/// Distinctness is conditional on the caller supplying distinct
/// `(parent_instance, use_or_slot_site, keyed_row_path, mount_incarnation)`
/// inputs (such as a distinct `use_or_slot_site`, loop `row_key`, or
/// `mount_incarnation` for repeated slot fills or remounts). `owner_key`
/// applies deterministic length-prefixed 64-bit structural framing (not a
/// cryptographic hash).
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct InstanceKey {
    pub parent_instance: OwnerId,
    pub use_or_slot_site: u32,
    pub keyed_row_path: Vec<String>,
    pub mount_incarnation: u64,
}

impl InstanceKey {
    pub fn new(
        parent_instance: OwnerId,
        use_or_slot_site: u32,
        keyed_row_path: Vec<String>,
        mount_incarnation: u64,
    ) -> Self {
        Self {
            parent_instance,
            use_or_slot_site,
            keyed_row_path,
            mount_incarnation,
        }
    }

    /// Derives a nested component or repeated slot-fill instance key under
    /// `child_parent_instance`, appending `row_key` when inside a keyed loop.
    /// When `row_key` is `None`, the parent's `keyed_row_path` is inherited
    /// unchanged; callers distinguish repeated unkeyed placements via
    /// `use_or_slot_site` or `mount_incarnation`.
    pub fn child(
        &self,
        child_parent_instance: OwnerId,
        use_or_slot_site: u32,
        row_key: Option<String>,
        mount_incarnation: u64,
    ) -> Self {
        let mut keyed_row_path = self.keyed_row_path.clone();
        if let Some(key) = row_key {
            keyed_row_path.push(key);
        }
        Self {
            parent_instance: child_parent_instance,
            use_or_slot_site,
            keyed_row_path,
            mount_incarnation,
        }
    }

    /// Deterministic domain-separated 64-bit owner key with length-prefixed
    /// segment framing so `["a", "bc"]` and `["ab", "c"]` never alias.
    pub fn owner_key(&self) -> u64 {
        fn mix_bytes(mut h: u64, bytes: &[u8]) -> u64 {
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x100000001b3);
            }
            h
        }
        let mut h = 0xcbf29ce484222325_u64;
        h = mix_bytes(h, b"exact.instance-key.v1\0");
        h = mix_bytes(h, &self.parent_instance.to_le_bytes());
        h = mix_bytes(h, &self.use_or_slot_site.to_le_bytes());
        h = mix_bytes(h, &(self.keyed_row_path.len() as u64).to_le_bytes());
        for segment in &self.keyed_row_path {
            h = mix_bytes(h, &(segment.len() as u64).to_le_bytes());
            h = mix_bytes(h, segment.as_bytes());
        }
        h = mix_bytes(h, &self.mount_incarnation.to_le_bytes());
        // SplitMix64 finalizer for uniform avalanche into the 64-bit owner key.
        h ^= h >> 30;
        h = h.wrapping_mul(0xbf58476d1ce4e5b9);
        h ^= h >> 27;
        h = h.wrapping_mul(0x94d049bb133111eb);
        h ^ (h >> 31)
    }

    /// Builds the door creation command for this component instance.
    pub fn create_command(&self) -> Command {
        Command::Create {
            parent: self.parent_instance,
            kind: OwnerKind::Component,
            key: self.owner_key(),
        }
    }

    /// Structural match across hot reload (ignoring transient `mount_incarnation`).
    pub fn reload_compatible(&self, other: &Self) -> bool {
        self.parent_instance == other.parent_instance
            && self.use_or_slot_site == other.use_or_slot_site
            && self.keyed_row_path == other.keyed_row_path
    }

    /// Full hot-reload compatibility: structural identity AND declared local-slot types
    /// must both match (LLP 1191 S0).
    pub fn reload_compatible_with_slots(
        &self,
        other: &Self,
        declared_local_slot_types: &[&str],
        other_local_slot_types: &[&str],
    ) -> bool {
        self.reload_compatible(other) && declared_local_slot_types == other_local_slot_types
    }
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Recovery {
    Idempotent,
    Unknown,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Kind {
    OneShot,
    Subscription,
    Durable(Recovery),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    Ui,
    Durable,
}

/// Only an accepted effect can produce this value. A transport uses a ticket
/// to look up an issued capability; decoding a ticket never constructs one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capability {
    pub(crate) ticket: Ticket,
    pub(crate) session: u64,
    pub(crate) generation: u64,
    pub(crate) owner: OwnerId,
    pub(crate) kind: Kind,
}

impl Capability {
    pub fn ticket(&self) -> Ticket {
        self.ticket
    }
    pub fn session(&self) -> u64 {
        self.session
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn owner(&self) -> OwnerId {
        self.owner
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn class(&self) -> Class {
        self.info().class()
    }
}

/// Serializable metadata is not authority. Process adapters can construct an
/// observation without being able to manufacture an engine capability.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CapabilityInfo {
    pub ticket: Ticket,
    pub session: u64,
    pub generation: u64,
    pub owner: OwnerId,
    pub kind: Kind,
}

impl CapabilityInfo {
    pub fn ticket(&self) -> Ticket {
        self.ticket
    }
    pub fn session(&self) -> u64 {
        self.session
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn owner(&self) -> OwnerId {
        self.owner
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn class(&self) -> Class {
        if matches!(self.kind, Kind::Durable(_)) {
            Class::Durable
        } else {
            Class::Ui
        }
    }
}

impl Capability {
    pub fn info(&self) -> CapabilityInfo {
        CapabilityInfo {
            ticket: self.ticket,
            session: self.session,
            generation: self.generation,
            owner: self.owner,
            kind: self.kind,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Source {
    pub file: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    pub key: u16,
    pub value: i64,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ordering {
    Independent,
    Read(u16),
    Send(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    pub owner: OwnerId,
    pub kind: Kind,
    pub handler: u16,
    pub ordering: Ordering,
    pub source: Source,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proposal {
    pub writes: Vec<Write>,
    pub effects: Vec<Intent>,
}

/// An app can read only through this ledger. Unread state is never evaluated.
pub struct Reads<'a> {
    state: &'a State,
    read: State,
}

impl<'a> Reads<'a> {
    pub fn new(state: &'a State) -> Self {
        Self {
            state,
            read: State::new(),
        }
    }
    pub fn get(&mut self, key: u16) -> i64 {
        let value = self.state.get(&key).copied().unwrap_or(0);
        self.read.insert(key, value);
        value
    }
    pub fn finish(self) -> State {
        self.read
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Value(i64),
    Failed(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub sequence: u64,
    pub answer: Answer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Action {
        owner: OwnerId,
        action: u16,
    },
    Completion {
        owner: OwnerId,
        handler: u16,
        completion: Completion,
    },
}

/// App dispatch is supplied by the app; the door knows no handler names.
pub trait App: Clone {
    fn initial(&self) -> State;
    fn durable_keys(&self) -> Vec<u16>;
    fn propose(&self, input: Input, reads: &mut Reads<'_>) -> Result<Proposal, Verdict>;
    fn laws(&self, state: State) -> Result<(), String>;
}

// This declaration is the closed synchronous set (LLP 1172.005 E4).
macro_rules! synchronous_calls {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum SyncCall { $($name),+ }
        impl SyncCall { pub const ALL: &'static [Self] = &[$(Self::$name),+]; }
    };
}
synchronous_calls!(Boot, PlanSwap, Resize, Agent, Press);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressMode {
    Posted,
    Synchronous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    Posted,
    Sync(SyncCall),
}

/// The transport schedule contains values only. Tickets refer to issued work,
/// including retained old work, so a duplicate uses exactly the old capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Call {
        call: Call,
        owner: OwnerId,
        action: u16,
    },
    Drain,
    Deliver {
        ticket: Ticket,
        completion: Completion,
    },
    /// Records a rejected capability from another session. This carries no
    /// authority: selecting the current session with this command is unknown.
    ForeignDelivery {
        session: u64,
        ticket: Ticket,
        completion: Completion,
    },
    Delay,
    Drop(Ticket),
    Retire(OwnerId),
    Life {
        owner: OwnerId,
        life: Life,
    },
    Create {
        parent: OwnerId,
        kind: OwnerKind,
        key: u64,
    },
    Suspend,
    Resume,
    Reload,
    RefuseNext,
    End,
    Restore,
    /// A complete durable checkpoint for replay after destruction.
    RestoreFrom(Box<DurableState>),
}

/// Refusals are closed, named and carry a repair through fix().
macro_rules! verdicts {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub enum Verdict { $($name),+ }
        impl Verdict { pub const ALL: &'static [Self] = &[$(Self::$name),+]; }
    };
}
verdicts! {
    Accepted, Queued, Idle, Delayed, Dropped,
    WrongSession, StaleGeneration, Suspended, OwnerGone, OwnerPaused,
    OwnerInactive, UnknownCapability, Consumed, OutOfOrder, Cancelled,
    CommitRefused, AppRefused, Ended, NotEnded,
    InvalidOwner, QueueFull, ReplyRefused,
}

impl Verdict {
    /// Whether a reply was admitted and spent.
    pub const fn delivered(self) -> bool {
        matches!(
            self,
            Self::Accepted | Self::CommitRefused | Self::ReplyRefused
        )
    }

    pub fn fix(self) -> &'static str {
        match self {
            Self::WrongSession => "Use work issued by the current session.",
            Self::StaleGeneration => "Ask again in the current generation.",
            Self::Suspended => "Resume, then deliver the held completion.",
            Self::OwnerGone => "Create a new owner and ask again.",
            Self::OwnerPaused => "Activate the owner, then deliver the held completion.",
            Self::OwnerInactive => "Activate the owner and ask again.",
            Self::UnknownCapability => "Use a ticket from issued work.",
            Self::Consumed => "Do not deliver this one-shot again.",
            Self::OutOfOrder => "Deliver the next subscription sequence.",
            Self::Cancelled => "Ask again under an active owner.",
            Self::ReplyRefused => "Use the declared reply kind and type for a new request.",
            Self::CommitRefused => "Repair the commit and retry the input.",
            Self::AppRefused => "Repair the app input.",
            Self::Ended => "Restore the session before posting work.",
            Self::NotEnded => "End the session before restoring it.",
            Self::InvalidOwner => "Use a live parent and the next owner kind.",
            Self::QueueFull => "Drain posted calls before posting more.",
            _ => "No repair required.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Pending { next: u64 },
    Consumed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    pub identity: CapabilityInfo,
    pub intent: Intent,
    /// Stable across durable recovery attempts.
    pub operation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityView {
    pub work: Work,
    pub status: Status,
    /// The carrier may finish after continuation authority is cancelled.
    pub transport_pending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    Landed(Answer),
    Unknown,
    /// The answer arrived and its commit was refused with this cause: spent,
    /// never delivered or asked again (LLP 1172.005 E12).
    Refused(Verdict),
}

/// Exactly one record per logical request, including recovery attempts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRecord {
    pub operation: u64,
    pub issued_turn: u64,
    pub tickets: Vec<Ticket>,
    pub accepted: Vec<Completion>,
    pub outcome: Outcome,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldWork {
    pub operation: u64,
    pub intent: Intent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub session: u64,
    pub generation: u64,
    pub ended: bool,
    pub suspended: bool,
    pub state: State,
    pub revision: u64,
    pub owners: Vec<Owner>,
    pub capabilities: Vec<CapabilityView>,
    /// A release ledger, not a queue to acknowledge.
    pub outbox: Vec<Work>,
    pub requests: Vec<RequestRecord>,
    pub held: Vec<HeldWork>,
    pub queued: Vec<(OwnerId, u16)>,
    pub refuse_next: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub verdict: Verdict,
    pub observation: Observation,
    pub records: Vec<Record>,
    /// Posted turns drained before a synchronous member, in FIFO order.
    pub waited: Vec<Response>,
}

use crate::{DurableState, Record};

/// The door as a test subject sees it. A process adapter owns its ticket table
/// and maps these owned values to its wire; no model references cross it.
pub trait DoorSubject {
    fn step(&mut self, command: Command) -> Response;
    fn observe(&self) -> Observation;
    fn records(&self) -> Vec<Record>;
    /// Canonical future-relevant state, excluding causal history. Implementors
    /// must include every hidden field that can change a future transition.
    fn state_key(&self) -> Vec<u8>;
}
