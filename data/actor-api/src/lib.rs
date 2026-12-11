//! Unified §5.1 Stateful Data-Actor Contract (LLP 1192 D1, LLP 1191 S0).
#![forbid(unsafe_code)]

pub use exact_engine_wire::{
    Ack, BudgetError, DecodeBudget, Envelope, GrantCredit, Message as WireMessage, OwnerLife,
    Prepare, RetireCarrier, StatelessCall, StatelessReply, WireError, VERSION as WIRE_VERSION_V2,
};
use std::collections::{BTreeMap, HashMap, VecDeque};

pub const DEFAULT_MAX_ORDERING_CURSORS: usize = 4_096;

impl From<BudgetError> for ActorError {
    fn from(err: BudgetError) -> Self {
        Self::BudgetExceeded {
            field: err.field,
            value: err.value,
            limit: err.limit,
        }
    }
}

pub use exact_model::InstanceKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DurableOpId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectClass {
    ReadOnly,
    RelaxedWrite,
    StrictDurable {
        op_id: DurableOpId,
        attempt_id: u64,
        idempotency_key: String,
    },
}

/// Two-stage strict effect issuance state machine (LLP 1192 D1.3).
/// Zero external bytes may be transmitted before `StrictCommitted`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StrictState {
    AcceptedIntent {
        op_id: DurableOpId,
        preconnect_prepared: bool,
    },
    StrictCommitted {
        op_id: DurableOpId,
        attempt_id: u64,
    },
    ExternalAuthorized {
        op_id: DurableOpId,
        attempt_id: u64,
    },
    RevertedDefiniteRefusal {
        op_id: DurableOpId,
    },
    /// Indeterminate storage commit before any external bytes were transmitted:
    /// must reopen store to reconcile either back to `StrictCommitted` (intent
    /// landed, still unsent) or `RevertedDefiniteRefusal` (intent absent).
    /// May NEVER jump directly to `Settled`.
    UnknownStoreCommit {
        op_id: DurableOpId,
    },
    /// Lost acknowledgement after external bytes were authorized/transmitted:
    /// must reconcile against external server state to `Settled`,
    /// `RevertedDefiniteRefusal`, or retry via `StrictCommitted`.
    UnknownExternalAttempt {
        op_id: DurableOpId,
        attempt_id: u64,
    },
    Settled {
        op_id: DurableOpId,
    },
}

impl StrictState {
    pub fn begin(op_id: DurableOpId) -> Self {
        Self::AcceptedIntent {
            op_id,
            preconnect_prepared: false,
        }
    }

    pub fn prepare_preconnect(self) -> Result<Self, ActorError> {
        match self {
            Self::AcceptedIntent { op_id, .. } => Ok(Self::AcceptedIntent {
                op_id,
                preconnect_prepared: true,
            }),
            _ => Err(ActorError::InvalidTransition(
                "preconnect requires AcceptedIntent",
            )),
        }
    }

    pub fn can_send_request_bytes(&self) -> bool {
        matches!(self, Self::ExternalAuthorized { .. })
    }

    pub fn on_store_commit_ok(self, attempt_id: u64) -> Result<Self, ActorError> {
        match self {
            Self::AcceptedIntent { op_id, .. } => Ok(Self::StrictCommitted { op_id, attempt_id }),
            _ => Err(ActorError::InvalidTransition(
                "commit ok requires AcceptedIntent",
            )),
        }
    }

    pub fn on_store_definite_refusal(self) -> Result<Self, ActorError> {
        match self {
            Self::AcceptedIntent { op_id, .. } => Ok(Self::RevertedDefiniteRefusal { op_id }),
            _ => Err(ActorError::InvalidTransition(
                "definite refusal requires AcceptedIntent",
            )),
        }
    }

    pub fn on_store_indeterminate_failure(self) -> Result<Self, ActorError> {
        match self {
            Self::AcceptedIntent { op_id, .. } => Ok(Self::UnknownStoreCommit { op_id }),
            _ => Err(ActorError::InvalidTransition(
                "indeterminate failure requires AcceptedIntent",
            )),
        }
    }

    pub fn authorize_external_attempt(self) -> Result<Self, ActorError> {
        match self {
            Self::StrictCommitted { op_id, attempt_id } => {
                Ok(Self::ExternalAuthorized { op_id, attempt_id })
            }
            _ => Err(ActorError::InvalidTransition(
                "external attempt requires strict store commit first",
            )),
        }
    }

    pub fn on_external_ack_lost(self) -> Result<Self, ActorError> {
        match self {
            Self::ExternalAuthorized { op_id, attempt_id } => {
                Ok(Self::UnknownExternalAttempt { op_id, attempt_id })
            }
            _ => Err(ActorError::InvalidTransition(
                "lost ack requires ExternalAuthorized",
            )),
        }
    }

    pub fn on_external_settled(self) -> Result<Self, ActorError> {
        match self {
            Self::ExternalAuthorized { op_id, .. } => Ok(Self::Settled { op_id }),
            _ => Err(ActorError::InvalidTransition(
                "settled requires ExternalAuthorized",
            )),
        }
    }

    /// Reconciles `UnknownStoreCommit` once reopening the store proves the durable
    /// outbox intent landed (zero external bytes sent yet) -> `StrictCommitted`.
    pub fn reconcile_store_committed(self, attempt_id: u64) -> Result<Self, ActorError> {
        match self {
            Self::UnknownStoreCommit { op_id } => Ok(Self::StrictCommitted { op_id, attempt_id }),
            _ => Err(ActorError::InvalidTransition(
                "reconcile_store_committed requires UnknownStoreCommit",
            )),
        }
    }

    /// Reconciles `UnknownExternalAttempt` once external inspection proves the
    /// effect completed -> `Settled`. Refused on `UnknownStoreCommit` because no
    /// external request bytes were ever sent.
    pub fn reconcile_settled(self) -> Result<Self, ActorError> {
        match self {
            Self::UnknownExternalAttempt { op_id, .. } => Ok(Self::Settled { op_id }),
            _ => Err(ActorError::InvalidTransition(
                "reconcile_settled requires UnknownExternalAttempt",
            )),
        }
    }

    /// Reconciles `UnknownExternalAttempt` for an idempotent retry with a new attempt id.
    pub fn reconcile_retry_committed(self, next_attempt_id: u64) -> Result<Self, ActorError> {
        match self {
            Self::UnknownExternalAttempt { op_id, .. } => Ok(Self::StrictCommitted {
                op_id,
                attempt_id: next_attempt_id,
            }),
            _ => Err(ActorError::InvalidTransition(
                "reconcile_retry_committed requires UnknownExternalAttempt",
            )),
        }
    }

    /// Reconciles either unknown state once reopening or server inspection proves
    /// the operation definitely did not take effect.
    pub fn reconcile_reverted(self) -> Result<Self, ActorError> {
        match self {
            Self::UnknownStoreCommit { op_id } | Self::UnknownExternalAttempt { op_id, .. } => {
                Ok(Self::RevertedDefiniteRefusal { op_id })
            }
            _ => Err(ActorError::InvalidTransition(
                "reconcile_reverted requires an Unknown state",
            )),
        }
    }
}

/// Generated correlation/grant registered at the engine door (NOT a capability;
/// the opaque capability never leaves the door, LLP 1192 D1.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassthroughGrant {
    pub correlation: u64,
    pub grant_id: u64,
    pub account_partition_id: String,
    pub account_partition_epoch: u64,
    pub carrier_generation: u64,
    pub permitted_shape_id: u32,
    pub stream_id: u64,
}

/// Wire v2 stream delta envelope, generated directly from `engine/wire/tables/actor_v2.toml` (P15).
pub type StreamDelta = Envelope;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeOutcome {
    pub delivered: Vec<StreamDelta>,
    pub remaining: usize,
    pub error: Option<ActorError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryVerdict {
    Accepted {
        lookups: usize,
    },
    DuplicateDropped,
    HeldPaused,
    /// Dropped because the owner is inactive/retired or this stream's grant was
    /// permanently fenced at inactivation. Does not advance `last_seq`; fresh work
    /// after reactivation requires a newly issued grant (`reissue_grant` or a new
    /// `register_stream`).
    DroppedOwnerEnded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActorError {
    VersionDisagreement {
        expected: u16,
        got: u16,
    },
    RetiredCarrier {
        carrier_generation: u64,
    },
    UnknownGrant {
        grant_id: u64,
    },
    DuplicateStream {
        stream_id: u64,
    },
    WrongPartition {
        expected: String,
        got: String,
    },
    StaleCarrierGeneration {
        expected: u64,
        got: u64,
    },
    StaleAccountEpoch {
        expected: u64,
        got: u64,
    },
    WrongShape {
        expected: u32,
        got: u32,
    },
    InvalidPayload(&'static str),
    SequenceGap {
        expected: u64,
        got: u64,
    },
    CreditExhausted {
        requested_bytes: usize,
        remaining_items: usize,
        remaining_bytes: usize,
    },
    BudgetExceeded {
        field: &'static str,
        value: usize,
        limit: usize,
    },
    InvalidTransition(&'static str),
    ProtocolViolation {
        code: &'static str,
        predicate: String,
        reason: String,
    },
}

/// Optional relational response predicate enforced at actor `deliver` (`LLP 1196` D4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorResponsePredicate {
    pub name: String,
    pub request_field: String,
    pub reply_field: String,
    pub admission: bool,
}

struct StreamState {
    grant: PassthroughGrant,
    owner_life: OwnerLife,
    grant_cancelled: bool,
    cancelled_grants: Vec<(u64, u64)>,
    last_seq: u64,
    remaining_items: usize,
    remaining_bytes: usize,
    queued: VecDeque<StreamDelta>,
    queued_bytes: usize,
    committed_deltas: usize,
}

/// Door-side stateful stream coordinator enforcing v2 sequencing, consumed
/// credits, payload validation before commit, epoch/partition fencing, owner
/// lifetimes, and carrier retirement (LLP 1192 D1).
pub struct ActorDoor {
    pub account_partition_id: String,
    pub account_partition_epoch: u64,
    pub carrier_generation: u64,
    pub retired: bool,
    pub budget: DecodeBudget,
    pub max_ordering_cursors: usize,
    streams: HashMap<u64, StreamState>,
    ordering_cursors: BTreeMap<String, u64>,
    open_handles: Vec<u64>,
}

impl ActorDoor {
    pub fn new(
        account_partition_id: impl Into<String>,
        account_partition_epoch: u64,
        carrier_generation: u64,
        budget: DecodeBudget,
    ) -> Self {
        Self {
            account_partition_id: account_partition_id.into(),
            account_partition_epoch,
            carrier_generation,
            retired: false,
            budget,
            max_ordering_cursors: DEFAULT_MAX_ORDERING_CURSORS,
            streams: HashMap::new(),
            ordering_cursors: BTreeMap::new(),
            open_handles: Vec::new(),
        }
    }

    pub fn register_stream(
        &mut self,
        grant: PassthroughGrant,
        initial_items: usize,
        initial_bytes: usize,
    ) -> Result<(), ActorError> {
        if self.retired {
            return Err(ActorError::RetiredCarrier {
                carrier_generation: self.carrier_generation,
            });
        }
        if grant.account_partition_id != self.account_partition_id {
            return Err(ActorError::WrongPartition {
                expected: self.account_partition_id.clone(),
                got: grant.account_partition_id,
            });
        }
        if grant.carrier_generation != self.carrier_generation {
            return Err(ActorError::StaleCarrierGeneration {
                expected: self.carrier_generation,
                got: grant.carrier_generation,
            });
        }
        if grant.account_partition_epoch != self.account_partition_epoch {
            return Err(ActorError::StaleAccountEpoch {
                expected: self.account_partition_epoch,
                got: grant.account_partition_epoch,
            });
        }
        if self.streams.contains_key(&grant.stream_id) {
            return Err(ActorError::DuplicateStream {
                stream_id: grant.stream_id,
            });
        }
        self.streams.insert(
            grant.stream_id,
            StreamState {
                grant,
                owner_life: OwnerLife::Active,
                grant_cancelled: false,
                cancelled_grants: Vec::new(),
                last_seq: 0,
                remaining_items: initial_items,
                remaining_bytes: initial_bytes,
                queued: VecDeque::new(),
                queued_bytes: 0,
                committed_deltas: 0,
            },
        );
        Ok(())
    }

    pub fn grant_credit(
        &mut self,
        stream_id: u64,
        add_items: usize,
        add_bytes: usize,
    ) -> Result<(), ActorError> {
        if self.retired {
            return Err(ActorError::RetiredCarrier {
                carrier_generation: self.carrier_generation,
            });
        }
        let s = self
            .streams
            .get_mut(&stream_id)
            .ok_or(ActorError::UnknownGrant {
                grant_id: stream_id,
            })?;
        if s.grant.account_partition_epoch != self.account_partition_epoch {
            return Err(ActorError::StaleAccountEpoch {
                expected: self.account_partition_epoch,
                got: s.grant.account_partition_epoch,
            });
        }
        s.remaining_items = s.remaining_items.saturating_add(add_items);
        s.remaining_bytes = s.remaining_bytes.saturating_add(add_bytes);
        Ok(())
    }

    /// Transitions stream owner lifetime without draining queued frames:
    /// - `Inactive` cancels and clears queued frames AND permanently fences the
    ///   pre-inactivation grant; the owner may reactivate to `Active` / `HiddenKept` /
    ///   `HiddenPaused`, after which fresh work requires `reissue_grant` (or a new
    ///   `register_stream`) while delayed/replayed pre-inactivation deltas remain dropped.
    /// - `Retired` clears queued frames, permanently fences the grant, and refuses revival.
    /// - Transitioning to a delivering lifetime (`Active` / `HiddenKept`) while
    ///   queued frames remain is refused (`use resume_stream`) so queued frames
    ///   are never dropped or overtaken by newer active frames.
    pub fn set_owner_life(&mut self, stream_id: u64, life: OwnerLife) -> Result<(), ActorError> {
        let s = self
            .streams
            .get_mut(&stream_id)
            .ok_or(ActorError::UnknownGrant {
                grant_id: stream_id,
            })?;
        if s.owner_life == OwnerLife::Retired && life != OwnerLife::Retired {
            return Err(ActorError::InvalidTransition("retired owner cannot revive"));
        }
        if matches!(life, OwnerLife::Inactive | OwnerLife::Retired) {
            s.owner_life = life;
            s.queued.clear();
            s.queued_bytes = 0;
            if !s.grant_cancelled {
                s.grant_cancelled = true;
                s.cancelled_grants
                    .push((s.grant.grant_id, s.grant.correlation));
            }
            return Ok(());
        }
        if matches!(life, OwnerLife::Active | OwnerLife::HiddenKept) {
            if self.retired {
                s.queued.clear();
                s.queued_bytes = 0;
                return Err(ActorError::RetiredCarrier {
                    carrier_generation: self.carrier_generation,
                });
            }
            if s.grant.account_partition_epoch != self.account_partition_epoch {
                s.queued.clear();
                s.queued_bytes = 0;
                return Err(ActorError::StaleAccountEpoch {
                    expected: self.account_partition_epoch,
                    got: s.grant.account_partition_epoch,
                });
            }
            if !s.queued.is_empty() {
                return Err(ActorError::InvalidTransition(
                    "use resume_stream to deliver queued frames in order",
                ));
            }
        }
        s.owner_life = life;
        Ok(())
    }

    /// Issues fresh authority for a non-retired stream (e.g. after reactivation from
    /// `OwnerLife::Inactive`), permanently refusing reuse of any prior `grant_id` or
    /// `correlation` so delayed pre-inactivation deltas can never deliver.
    pub fn reissue_grant(
        &mut self,
        stream_id: u64,
        new_grant: PassthroughGrant,
        initial_items: usize,
        initial_bytes: usize,
    ) -> Result<(), ActorError> {
        if self.retired {
            return Err(ActorError::RetiredCarrier {
                carrier_generation: self.carrier_generation,
            });
        }
        if new_grant.stream_id != stream_id {
            return Err(ActorError::InvalidTransition(
                "reissue_grant stream_id must match existing stream",
            ));
        }
        if new_grant.account_partition_id != self.account_partition_id {
            return Err(ActorError::WrongPartition {
                expected: self.account_partition_id.clone(),
                got: new_grant.account_partition_id,
            });
        }
        if new_grant.carrier_generation != self.carrier_generation {
            return Err(ActorError::StaleCarrierGeneration {
                expected: self.carrier_generation,
                got: new_grant.carrier_generation,
            });
        }
        if new_grant.account_partition_epoch != self.account_partition_epoch {
            return Err(ActorError::StaleAccountEpoch {
                expected: self.account_partition_epoch,
                got: new_grant.account_partition_epoch,
            });
        }
        let s = self
            .streams
            .get_mut(&stream_id)
            .ok_or(ActorError::UnknownGrant {
                grant_id: stream_id,
            })?;
        if s.owner_life == OwnerLife::Retired {
            return Err(ActorError::InvalidTransition("retired owner cannot revive"));
        }
        if !s.queued.is_empty() {
            return Err(ActorError::InvalidTransition(
                "cannot reissue grant while queued frames remain unresumed",
            ));
        }
        let reused = new_grant.grant_id == s.grant.grant_id
            || new_grant.correlation == s.grant.correlation
            || s.cancelled_grants
                .iter()
                .any(|&(gid, corr)| gid == new_grant.grant_id || corr == new_grant.correlation);
        if reused {
            return Err(ActorError::InvalidTransition(
                "reissued grant must carry fresh grant_id and correlation",
            ));
        }
        if !s.grant_cancelled {
            s.cancelled_grants
                .push((s.grant.grant_id, s.grant.correlation));
        }
        s.grant = new_grant;
        s.grant_cancelled = false;
        s.last_seq = 0;
        s.remaining_items = initial_items;
        s.remaining_bytes = initial_bytes;
        s.queued.clear();
        s.queued_bytes = 0;
        Ok(())
    }

    /// Resumes a paused stream to a delivering lifetime (`Active` or `HiddenKept`),
    /// delivering each held frame incrementally without draining upfront.
    /// Each frame is popped and counted as committed ONLY after `deliver` returns `Ok(())`.
    /// On delivery error, the failed frame and entire remaining suffix remain queued
    /// under `HiddenPaused` so no payload is ever lost or overtaken.
    pub fn resume_stream(
        &mut self,
        stream_id: u64,
        target_life: OwnerLife,
        mut deliver: impl FnMut(&StreamDelta) -> Result<(), ActorError>,
    ) -> Result<ResumeOutcome, ActorError> {
        if !matches!(target_life, OwnerLife::Active | OwnerLife::HiddenKept) {
            return Err(ActorError::InvalidTransition(
                "resume_stream target must be Active or HiddenKept",
            ));
        }
        let s = self
            .streams
            .get_mut(&stream_id)
            .ok_or(ActorError::UnknownGrant {
                grant_id: stream_id,
            })?;
        if s.owner_life == OwnerLife::Retired {
            return Err(ActorError::InvalidTransition("retired owner cannot revive"));
        }
        if self.retired {
            s.queued.clear();
            s.queued_bytes = 0;
            return Err(ActorError::RetiredCarrier {
                carrier_generation: self.carrier_generation,
            });
        }
        if s.grant.account_partition_epoch != self.account_partition_epoch {
            s.queued.clear();
            s.queued_bytes = 0;
            return Err(ActorError::StaleAccountEpoch {
                expected: self.account_partition_epoch,
                got: s.grant.account_partition_epoch,
            });
        }
        let mut delivered = Vec::new();
        while let Some(front) = s.queued.front() {
            if let Err(err) = deliver(front) {
                s.owner_life = OwnerLife::HiddenPaused;
                return Ok(ResumeOutcome {
                    delivered,
                    remaining: s.queued.len(),
                    error: Some(err),
                });
            }
            let delta = s.queued.pop_front().expect("front was Some");
            let frame_bytes = delta.payload.len().saturating_add(delta.ordering_key.len());
            s.queued_bytes = s.queued_bytes.saturating_sub(frame_bytes);
            s.committed_deltas += 1;
            delivered.push(delta);
        }
        s.owner_life = target_life;
        Ok(ResumeOutcome {
            delivered,
            remaining: 0,
            error: None,
        })
    }

    /// Sign-out bumps account epoch immediately, clears ordering cursors, and
    /// fences all queued deltas belonging to prior account epochs.
    pub fn sign_out(&mut self) -> u64 {
        self.ordering_cursors.clear();
        let next_epoch = self.account_partition_epoch.checked_add(1);
        match next_epoch {
            Some(next) => {
                self.account_partition_epoch = next;
                for s in self.streams.values_mut() {
                    if s.grant.account_partition_epoch != self.account_partition_epoch {
                        s.queued.clear();
                        s.queued_bytes = 0;
                    }
                }
            }
            None => {
                // Epoch reached u64::MAX: permanently fence all existing streams and drop queued frames.
                for s in self.streams.values_mut() {
                    s.grant_cancelled = true;
                    s.queued.clear();
                    s.queued_bytes = 0;
                }
            }
        }
        self.account_partition_epoch
    }

    /// Single carrier retirement transition: marks retired, drops all queued
    /// work across every stream, and returns every open handle that must close.
    pub fn retire_carrier(&mut self) -> Vec<u64> {
        self.retired = true;
        for s in self.streams.values_mut() {
            s.queued.clear();
            s.queued_bytes = 0;
        }
        std::mem::take(&mut self.open_handles)
    }

    /// Any OS/OPFS handle that finishes opening after carrier retirement is
    /// closed immediately (`false`) rather than retained (LLP 1192 D1.5 #11).
    pub fn finish_open_handle(&mut self, handle_id: u64) -> bool {
        if self.retired {
            return false;
        }
        self.open_handles.push(handle_id);
        true
    }

    pub fn open_handle_count(&self) -> usize {
        self.open_handles.len()
    }

    pub fn committed_count(&self, stream_id: u64) -> Option<usize> {
        self.streams.get(&stream_id).map(|s| s.committed_deltas)
    }

    pub fn queued_count(&self, stream_id: u64) -> Option<usize> {
        self.streams.get(&stream_id).map(|s| s.queued.len())
    }

    pub fn last_seq(&self, stream_id: u64) -> Option<u64> {
        self.streams.get(&stream_id).map(|s| s.last_seq)
    }

    pub fn remaining_credits(&self, stream_id: u64) -> Option<(usize, usize)> {
        self.streams
            .get(&stream_id)
            .map(|s| (s.remaining_items, s.remaining_bytes))
    }

    /// Admits one passthrough delta with O(1) stream lookup (W10: <= 2 lookups):
    /// - Runs side-effect-free `validate_payload` BEFORE advancing sequence or spending credits.
    /// - Under `HiddenPaused`, buffers the validated frame for incremental ordered resume.
    /// - Under `Active` / `HiddenKept`, invokes `deliver_active(&delta)` BEFORE advancing
    ///   `last_seq`, spending credits, or incrementing `committed_deltas` so a delivery
    ///   failure never drops the payload or marks it committed.
    pub fn admit_delta(
        &mut self,
        delta: StreamDelta,
        validate_payload: impl FnOnce(&[u8], &DecodeBudget) -> Result<(), ActorError>,
        deliver_active: impl FnOnce(&StreamDelta) -> Result<(), ActorError>,
    ) -> Result<DeliveryVerdict, ActorError> {
        if delta.version != WIRE_VERSION_V2 {
            // Never retire the carrier on an unauthenticated version byte.
            return Err(ActorError::VersionDisagreement {
                expected: WIRE_VERSION_V2,
                got: delta.version,
            });
        }
        if self.retired {
            return Err(ActorError::RetiredCarrier {
                carrier_generation: self.carrier_generation,
            });
        }
        self.budget.check_text(delta.ordering_key.len())?;
        self.budget.check_bytes(delta.payload.len())?;
        if delta.account_partition_epoch != self.account_partition_epoch {
            return Err(ActorError::StaleAccountEpoch {
                expected: self.account_partition_epoch,
                got: delta.account_partition_epoch,
            });
        }
        let lookups = 1usize;
        let stream = self
            .streams
            .get_mut(&delta.stream_id)
            .ok_or(ActorError::UnknownGrant {
                grant_id: delta.grant_id,
            })?;
        if stream.grant.grant_id != delta.grant_id
            || stream.grant.correlation != delta.correlation
            || stream.grant.account_partition_epoch != self.account_partition_epoch
        {
            return Err(ActorError::UnknownGrant {
                grant_id: delta.grant_id,
            });
        }
        if stream.grant.permitted_shape_id != delta.shape_id {
            return Err(ActorError::WrongShape {
                expected: stream.grant.permitted_shape_id,
                got: delta.shape_id,
            });
        }
        if stream.grant_cancelled
            || matches!(stream.owner_life, OwnerLife::Inactive | OwnerLife::Retired)
        {
            return Ok(DeliveryVerdict::DroppedOwnerEnded);
        }
        if delta.seq == 0 || delta.seq <= stream.last_seq {
            return Ok(DeliveryVerdict::DuplicateDropped);
        }
        if delta.seq != stream.last_seq + 1 {
            return Err(ActorError::SequenceGap {
                expected: stream.last_seq + 1,
                got: delta.seq,
            });
        }
        let frame_bytes = delta.payload.len().saturating_add(delta.ordering_key.len());
        if stream.remaining_items == 0 || frame_bytes > stream.remaining_bytes {
            return Err(ActorError::CreditExhausted {
                requested_bytes: frame_bytes,
                remaining_items: stream.remaining_items,
                remaining_bytes: stream.remaining_bytes,
            });
        }
        if !self.ordering_cursors.contains_key(&delta.ordering_key)
            && self.ordering_cursors.len() >= self.max_ordering_cursors
        {
            return Err(ActorError::BudgetExceeded {
                field: "max_ordering_cursors",
                value: self.ordering_cursors.len() + 1,
                limit: self.max_ordering_cursors,
            });
        }

        // Validate decoded payload conformance BEFORE advancing sequence or spending credits.
        validate_payload(&delta.payload, &self.budget)?;

        if stream.owner_life == OwnerLife::HiddenPaused {
            stream.remaining_items -= 1;
            stream.remaining_bytes -= frame_bytes;
            stream.last_seq = delta.seq;
            self.ordering_cursors
                .insert(delta.ordering_key.clone(), delta.seq);
            stream.queued_bytes = stream.queued_bytes.saturating_add(frame_bytes);
            stream.queued.push_back(delta);
            return Ok(DeliveryVerdict::HeldPaused);
        }

        if !stream.queued.is_empty() {
            return Err(ActorError::InvalidTransition(
                "queued frames must be resumed before active delivery",
            ));
        }

        // Deliver active frame BEFORE advancing sequence, spending credits, or committing.
        deliver_active(&delta)?;

        stream.remaining_items -= 1;
        stream.remaining_bytes -= frame_bytes;
        stream.last_seq = delta.seq;
        self.ordering_cursors
            .insert(delta.ordering_key.clone(), delta.seq);
        stream.committed_deltas += 1;
        Ok(DeliveryVerdict::Accepted { lookups })
    }

    /// Enforce optional `admission` relational `response_predicates` (e.g. `reply.id == request.id`)
    /// fail-closed at the actor `deliver` door (`LLP 1196` D4).
    pub fn check_reply_admission(
        &self,
        predicates: &[ActorResponsePredicate],
        request: &BTreeMap<String, String>,
        reply: &BTreeMap<String, String>,
    ) -> Result<(), ActorError> {
        for pred in predicates.iter().filter(|p| p.admission) {
            let lhs = request.get(&pred.request_field);
            let rhs = reply.get(&pred.reply_field);
            if lhs.is_none() || lhs != rhs {
                return Err(ActorError::ProtocolViolation {
                    code: "protocol.violation",
                    predicate: pred.name.clone(),
                    reason: format!(
                        "protocol.violation: `{}` expected request.{} ({lhs:?}) == reply.{} ({rhs:?})",
                        pred.name, pred.request_field, pred.reply_field
                    ),
                });
            }
        }
        Ok(())
    }
}
