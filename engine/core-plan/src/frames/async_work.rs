//! Transport-faithful 5-step async settlement (`L0 -> L1 -> Step 3 Unmount -> L2 -> Projection`),
//! 6-way `load` status with `request_gen` `A -> B -> A` fencing, 2-axis `send` with keyed-queue
//! replacement, admission-time `sent` capture, optimistic-only entity fencing, and nested
//! `on mount:` journals (`LLP 1229.002` D1–D4).

use super::store::{FrameLoadPhase, FrameMutationOutcome, FrameResourceState};
use super::turn::{CommitOutcome, InFlightSend, L1Journal, StagedSend};
use super::FrameArena;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use exact_core_eval::{Fuel, Trap};
use exact_core_frames_api::{
    ArmOccurrence, FrameHostError, FrameId, FrameLifecycle, MountLifetimeId, ScopeId,
};
use exact_plan::pic::DefSlices;
use exact_plan::Value;

/// One queued waiting `send` entry carrying exact admission-time `sent` arguments and optional
/// keyed-replacement key + optimistic producer fence (`LLP 1229.002` D1.2, D2.2, D3.2).
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedSend {
    pub op_id: u64,
    pub key: Option<String>,
    pub send: StagedSend,
    /// Exact arguments captured at admission time (`sent` binding in `on s.ok` / `on s.err`).
    pub sent_args: Vec<Value>,
    /// Optional optimistic-only entity producer `OpId` this send is fenced behind.
    pub fenced_behind_op: Option<u64>,
}

/// Mode for frame-owned `send` admission (`LLP 1229.002` D1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendQueueMode {
    /// `cap = 0`: at most 1 in flight, 0 waiting.
    Exclusive,
    /// `queue(cap=N)` (`1 <= N <= 16` waiting slots plus 1 in flight), optional keyed replacement.
    Queue { cap: usize, keyed: bool },
    /// `latest`: 1 in flight + 1 coalescing waiting slot (never `.at_capacity`).
    Latest,
}

/// Disposition returned by [`FrameArena::admit_frame_send`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendAdmission {
    /// Dispatched immediately into transport with global `op_id`.
    Dispatched(u64),
    /// Queued in waiting slot (or replaced existing key/latest slot) with global `op_id`.
    Queued { op_id: u64, replaced: Option<u64> },
    /// Held fenced behind optimistic producer `producer_op` until producer's `L0 ok` commits.
    Fenced { op_id: u64, producer_op: u64 },
    /// Refused cleanly because `.at_capacity` (`AbortTurn` on interactive paths).
    AtCapacity,
}

/// Disposition of settling a frame-owned `load` reply (`LLP 1229.002` D1.1, D1.3, D2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadSettlementOutcome {
    /// Reply's `request_gen` was superseded (`A -> B -> A` race) and dropped as a no-op.
    StaleDropped,
    /// `L0` committed remote truth and `L1` handler succeeded (or was absent).
    CommittedL0AndL1,
    /// `L0` committed remote truth (`Fresh(v)` preserved!), `L1` handler trapped and rolled back, `.faulted = true`.
    CommittedL0FaultedL1,
    /// Owning frame is `HiddenPaused`: `L0` committed immediately; `L1` held in reserved slot.
    CommittedL0HeldL1,
    /// Owning frame is `Retired`: dropped cleanly.
    RetiredDropped,
}

/// Disposition of settling a queued/latest/fenced `send` reply with full 5-step pipeline.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailedSendSettlement {
    /// Exact admission-time `sent` arguments of the settled `OpId`.
    pub sent_args: Vec<Value>,
    /// Whether `L1` handler trapped (`.faulted = true`, while remote `L0 ok` is preserved!).
    pub l1_faulted: bool,
    /// Next promoted `OpId` dispatched in Step 4 (`L2`) if any (with its exact `sent_args`).
    pub promoted: Option<(u64, Vec<Value>)>,
    /// Dependent fenced `OpId`s cancelled cleanly because this producer did not succeed `L0 ok`.
    pub cancelled_dependents: Vec<u64>,
    /// Frame-local resources refreshed in Step 4 (`L2`).
    pub refreshed_resources: Vec<u32>,
}

impl FrameArena {
    /// Trigger or re-key a frame-owned `load` resource (`LLP 1229.002` D1.1, D1.3, D4.2):
    /// - Bumps `request_gen` (closing `A -> B -> A` races);
    /// - On re-key (args changed), clears `current = None` immediately;
    /// - While `HiddenPaused` with `held_l1_occupied == true`, defers dispatching and keeps only
    ///   the latest desired args (never overflowing the 1-slot per-load held buffer!).
    pub fn request_frame_load(
        &mut self,
        frame: FrameId,
        local_resource: u32,
        args: Vec<Value>,
        is_rekey: bool,
    ) -> Result<Option<u64>, FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        let r = f.resources.entry(local_resource).or_default();
        if f.lifecycle == FrameLifecycle::HiddenPaused && r.held_l1_occupied {
            // Occupancy invariant (`1229.002` D4.2): defer next dispatch while held L1 slot is occupied.
            r.deferred_args = Some(args);
            return Ok(None);
        }
        r.request_gen = r.request_gen.wrapping_add(1);
        if is_rekey {
            r.current = None;
        }
        r.phase = FrameLoadPhase::Pending;
        let gen = r.request_gen;
        self.invalidate_derive_cache();
        Ok(Some(gen))
    }

    /// Transition a gated `load` whose `when` predicate turned `false` to `(Idle, None)`
    /// (`LLP 1229.002` D1.1 / S0(b)), bumping `request_gen` so any in-flight reply drops.
    pub fn gate_frame_load_false(
        &mut self,
        frame: FrameId,
        local_resource: u32,
    ) -> Result<(), FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        let r = f.resources.entry(local_resource).or_default();
        r.reset_when_false();
        self.invalidate_derive_cache();
        Ok(())
    }

    /// Settle a frame-owned `load` reply through Step 1 (`L0`) and Step 2 (`L1`)
    /// (`LLP 1229.002` D1.1, D1.3, D2.1 / S0(b),(d)):
    /// - Drops any reply whose `request_gen != current request_gen` (`A -> B -> A` closure);
    /// - Preserves `load.current == Some(v)` and `load.fresh == true` while setting `load.faulted = true`
    ///   if `on load.ok(v)` traps!
    pub fn settle_frame_load(
        &mut self,
        frame: FrameId,
        local_resource: u32,
        request_gen: u64,
        outcome: Result<Value, Value>,
        on_handler_action: Option<u32>,
    ) -> Result<LoadSettlementOutcome, FrameHostError> {
        let (lifecycle, cur_gen) = {
            let Some(f) = self
                .frames
                .get(frame.0 as usize)
                .and_then(|o| o.as_ref())
                .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            else {
                return Ok(LoadSettlementOutcome::RetiredDropped);
            };
            let gen = f
                .resources
                .get(&local_resource)
                .map_or(0, |r| r.request_gen);
            (f.lifecycle, gen)
        };
        if request_gen != cur_gen {
            return Ok(LoadSettlementOutcome::StaleDropped);
        }

        // Step 1 — Phase L0: irrevocable transport truth, clearing `.faulted`.
        let handler_arg = match &outcome {
            Ok(v) => v.clone(),
            Err(e) => e.clone(),
        };
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            let r = f.resources.entry(local_resource).or_default();
            r.faulted = false;
            match outcome {
                Ok(v) => {
                    r.current = Some(v);
                    r.phase = FrameLoadPhase::Fresh;
                }
                Err(e) => {
                    // Preserve any existing `current` (`(Failed(e), Some(v))` => `.stale`, else `.failed`).
                    r.phase = FrameLoadPhase::Failed(e);
                }
            }
        }
        self.invalidate_derive_cache();

        match lifecycle {
            FrameLifecycle::Retired => Ok(LoadSettlementOutcome::RetiredDropped),
            FrameLifecycle::HiddenPaused => {
                if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
                    let r = f.resources.entry(local_resource).or_default();
                    r.held_l1_occupied = true;
                }
                Ok(LoadSettlementOutcome::CommittedL0HeldL1)
            }
            FrameLifecycle::Mounted => {
                if let Some(act) = on_handler_action {
                    if self
                        .run_action_turn(frame, act, &[handler_arg], None)
                        .is_err()
                    {
                        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
                            let r = f.resources.entry(local_resource).or_default();
                            r.faulted = true;
                        }
                        self.invalidate_derive_cache();
                        return Ok(LoadSettlementOutcome::CommittedL0FaultedL1);
                    }
                }
                Ok(LoadSettlementOutcome::CommittedL0AndL1)
            }
        }
    }

    /// Release a `HiddenPaused` load's held `L1` slot on resume and return any deferred re-key args
    /// that must now dispatch (`LLP 1229.002` D4.2 / S1(c)).
    pub fn drain_deferred_frame_load(
        &mut self,
        frame: FrameId,
        local_resource: u32,
    ) -> Result<Option<(u64, Vec<Value>)>, FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle == FrameLifecycle::Mounted)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        let r = f.resources.entry(local_resource).or_default();
        r.held_l1_occupied = false;
        let Some(args) = r.deferred_args.take() else {
            return Ok(None);
        };
        r.request_gen = r.request_gen.wrapping_add(1);
        r.current = None;
        r.phase = FrameLoadPhase::Pending;
        let gen = r.request_gen;
        self.invalidate_derive_cache();
        Ok(Some((gen, args)))
    }

    /// Query `.at_capacity` / `.at_capacity(key)` for a frame-owned `send` slot (`LLP 1229.002` D1.2, D4.2).
    pub fn frame_send_at_capacity(
        &self,
        frame: FrameId,
        local_mutation: u32,
        mode: SendQueueMode,
        key: Option<&str>,
    ) -> bool {
        let Some(f) = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
        else {
            return true;
        };
        let m = f.mutations.get(&local_mutation);
        let in_flight = m.is_some_and(|s| s.in_flight);
        let held = m.map_or(0, |s| s.held_occupied);
        let waiting = f.send_queues.get(&local_mutation);
        let wait_len = waiting.map_or(0, VecDeque::len);
        match mode {
            SendQueueMode::Exclusive => in_flight || held > 0,
            SendQueueMode::Latest => false,
            SendQueueMode::Queue { cap, keyed } => {
                if keyed {
                    if let Some(k) = key {
                        if waiting.is_some_and(|q| q.iter().any(|e| e.key.as_deref() == Some(k))) {
                            // Replacing an already-waiting key `k` in a full queue remains admitted!
                            return false;
                        }
                    }
                }
                wait_len + held >= cap + usize::from(!in_flight)
            }
        }
    }

    /// Admit a frame-owned `send` with exact admission-time `sent_args`, keyed-queue replacement,
    /// `latest` coalescing, and optional optimistic-only entity fencing (`LLP 1229.002` D1.2, D2.2, D3.2).
    #[allow(clippy::too_many_arguments)]
    pub fn admit_frame_send(
        &mut self,
        frame: FrameId,
        local_mutation: u32,
        source_name: String,
        args: Vec<Value>,
        refreshes: Vec<u32>,
        mode: SendQueueMode,
        key: Option<String>,
        fenced_behind_op: Option<u64>,
    ) -> Result<SendAdmission, FrameHostError> {
        if self.frame_send_at_capacity(frame, local_mutation, mode, key.as_deref()) {
            return Ok(SendAdmission::AtCapacity);
        }
        let (def, lifetime) = {
            let f = self
                .frames
                .get(frame.0 as usize)
                .and_then(|o| o.as_ref())
                .filter(|m| m.lifecycle != FrameLifecycle::Retired)
                .ok_or(FrameHostError::InvalidFrame(frame))?;
            (f.def, f.lifetime)
        };
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        let sent_args = args.clone();
        let staged = StagedSend {
            owner_frame: frame,
            owner_lifetime: lifetime,
            owner_def: def,
            local_mutation,
            source_name,
            args,
            refreshes: refreshes.clone(),
        };

        // Check optimistic-only entity fence: hold behind active producer until producer's `L0 ok`!
        if let Some(producer_op) = fenced_behind_op {
            let producer_active = self
                .in_flight_sends
                .iter()
                .any(|s| s.op_id == producer_op && !s.settled);
            if producer_active {
                if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
                    f.active_sends += 1;
                    f.fenced_sends.push(QueuedSend {
                        op_id,
                        key,
                        send: staged,
                        sent_args,
                        fenced_behind_op: Some(producer_op),
                    });
                    let m = f.mutations.entry(local_mutation).or_default();
                    m.waiting_len = f.send_queues.get(&local_mutation).map_or(0, VecDeque::len)
                        + f.fenced_sends
                            .iter()
                            .filter(|q| q.send.local_mutation == local_mutation)
                            .count();
                }
                self.invalidate_derive_cache();
                return Ok(SendAdmission::Fenced { op_id, producer_op });
            }
        }

        let in_flight = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .and_then(|f| f.mutations.get(&local_mutation))
            .is_some_and(|m| m.in_flight || m.held_occupied > 0);

        if in_flight {
            let mut replaced = None;
            let mut cancelled_dependents = Vec::new();
            if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
                let q = f.send_queues.entry(local_mutation).or_default();
                match mode {
                    SendQueueMode::Latest => {
                        if let Some(old) = q.pop_front() {
                            replaced = Some(old.op_id);
                            cancelled_dependents.push(old.op_id);
                        }
                        q.push_back(QueuedSend {
                            op_id,
                            key,
                            send: staged,
                            sent_args,
                            fenced_behind_op: None,
                        });
                    }
                    SendQueueMode::Queue { keyed: true, .. } if key.is_some() => {
                        let k = key.as_deref();
                        if let Some(pos) = q.iter().position(|e| e.key.as_deref() == k) {
                            let old_id = q[pos].op_id;
                            replaced = Some(old_id);
                            cancelled_dependents.push(old_id);
                            q[pos] = QueuedSend {
                                op_id,
                                key,
                                send: staged,
                                sent_args,
                                fenced_behind_op: None,
                            };
                        } else {
                            f.active_sends += 1;
                            q.push_back(QueuedSend {
                                op_id,
                                key,
                                send: staged,
                                sent_args,
                                fenced_behind_op: None,
                            });
                        }
                    }
                    _ => {
                        f.active_sends += 1;
                        q.push_back(QueuedSend {
                            op_id,
                            key,
                            send: staged,
                            sent_args,
                            fenced_behind_op: None,
                        });
                    }
                }
                let qlen = q.len();
                let fenced_len = f
                    .fenced_sends
                    .iter()
                    .filter(|e| e.send.local_mutation == local_mutation)
                    .count();
                let m = f.mutations.entry(local_mutation).or_default();
                m.waiting_len = qlen + fenced_len;
            }
            for old_op in cancelled_dependents {
                self.cancel_fenced_dependents(frame, old_op);
            }
            self.invalidate_derive_cache();
            return Ok(SendAdmission::Queued { op_id, replaced });
        }

        // Dispatch immediately!
        self.dispatch_inflight_send(frame, lifetime, local_mutation, op_id, staged, refreshes);
        Ok(SendAdmission::Dispatched(op_id))
    }

    fn dispatch_inflight_send(
        &mut self,
        frame: FrameId,
        lifetime: MountLifetimeId,
        local_mutation: u32,
        op_id: u64,
        staged: StagedSend,
        refreshes: Vec<u32>,
    ) {
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            f.active_sends += 1;
            let m = f.mutations.entry(local_mutation).or_default();
            m.in_flight = true;
        }
        let outer_refreshes = refreshes
            .into_iter()
            .map(|res_idx| (frame, lifetime, res_idx))
            .collect();
        self.in_flight_sends.push(InFlightSend {
            op_id,
            send: staged,
            outer_refreshes,
            settled: false,
        });
        self.invalidate_derive_cache();
    }

    fn cancel_fenced_dependents(&mut self, frame: FrameId, producer_op: u64) -> Vec<u64> {
        let mut cancelled = Vec::new();
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            let mut keep = Vec::new();
            for entry in core::mem::take(&mut f.fenced_sends) {
                if entry.fenced_behind_op == Some(producer_op) {
                    cancelled.push(entry.op_id);
                    f.active_sends = f.active_sends.saturating_sub(1);
                } else {
                    keep.push(entry);
                }
            }
            f.fenced_sends = keep;
            for (&mut_idx, m) in f.mutations.iter_mut() {
                let qlen = f.send_queues.get(&mut_idx).map_or(0, VecDeque::len);
                let flen = f
                    .fenced_sends
                    .iter()
                    .filter(|e| e.send.local_mutation == mut_idx)
                    .count();
                m.waiting_len = qlen + flen;
            }
        }
        cancelled
    }

    /// Execute the full 5-step transport-faithful settlement pipeline for `op_id`
    /// (`LLP 1229.002` D2.1 / S0(a),(c) / S1(b),(d)):
    /// 1. **L0:** Consume ticket once, record remote `Ok(reply)` or `Err(err)`, clear `.faulted`,
    ///    retire ONLY `op_id`'s optimistic layer, release/cancel fenced entity dependents.
    /// 2. **L1:** Execute `on_handler_action` with `[reply_or_err, sent_args...]`; on fault,
    ///    roll back ONLY `L1`, set `.faulted = true`, preserve `L0` outcome!
    /// 3. **Step 3 (Unmount):** Optionally unmount a frame (e.g., modal closed in `on s.ok:`),
    ///    cancelling unsent queued sends BEFORE Step 4 promotion!
    /// 4. **L2:** Fire declared frame-local `refreshes` on `L0 ok` (EVEN IF `L1` faulted!) for
    ///    surviving owning frame, and promote next waiting `OpId` in the SAME turn if `Mounted`!
    pub fn settle_frame_send_5step(
        &mut self,
        op_id: u64,
        outcome: Result<Value, Value>,
        on_handler_action: Option<u32>,
        unmount_in_step3: Option<FrameId>,
    ) -> Result<DetailedSendSettlement, Trap> {
        let Some(pos) = self
            .in_flight_sends
            .iter()
            .position(|s| s.op_id == op_id && !s.settled)
        else {
            return Err(Trap::Malformed { pc: 0 });
        };
        self.in_flight_sends[pos].settled = true;
        let inflight = self.in_flight_sends[pos].clone();
        let owner = inflight.send.owner_frame;
        let expected_lt = inflight.send.owner_lifetime;
        let local_mut = inflight.send.local_mutation;
        let sent_args = inflight.send.args.clone();
        let is_ok = outcome.is_ok();

        // Step 1 — Phase L0: irrevocable remote truth + per-OpId optimistic retirement!
        self.retire_optimistic_op(owner, op_id);
        let mut handler_payload = Vec::with_capacity(1 + sent_args.len());
        match &outcome {
            Ok(v) => handler_payload.push(v.clone()),
            Err(e) => handler_payload.push(e.clone()),
        }
        handler_payload.extend(sent_args.iter().cloned());

        let frame_lifecycle = self
            .frames
            .get(owner.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|f| f.lifetime == expected_lt)
            .map(|f| f.lifecycle)
            .unwrap_or(FrameLifecycle::Retired);

        if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
            if f.lifetime == expected_lt {
                if frame_lifecycle != FrameLifecycle::HiddenPaused {
                    f.active_sends = f.active_sends.saturating_sub(1);
                }
                let m = f.mutations.entry(local_mut).or_default();
                m.in_flight = false;
                m.faulted = false;
                if frame_lifecycle == FrameLifecycle::HiddenPaused {
                    m.held_occupied += 1;
                }
                m.last_outcome = match outcome {
                    Ok(v) => FrameMutationOutcome::Ok(v),
                    Err(e) => FrameMutationOutcome::Failed(e),
                };
            }
        }
        self.invalidate_derive_cache();

        // Optimistic-only entity fencing resolution (`LLP 1229.002` D3.2):
        let mut cancelled_dependents = Vec::new();
        let mut unfenced_to_promote = Vec::new();
        if is_ok {
            if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
                let mut keep = Vec::new();
                for entry in core::mem::take(&mut f.fenced_sends) {
                    if entry.fenced_behind_op == Some(op_id) {
                        unfenced_to_promote.push(entry);
                    } else {
                        keep.push(entry);
                    }
                }
                f.fenced_sends = keep;
                for entry in unfenced_to_promote.iter().cloned() {
                    let mut_idx = entry.send.local_mutation;
                    f.send_queues.entry(mut_idx).or_default().push_back(entry);
                }
            }
        } else {
            cancelled_dependents = self.cancel_fenced_dependents(owner, op_id);
        }

        // HiddenPaused: L0 committed immediately; hold L1 + paired L2 refreshes in reserved slot
        // and suspend L2 queue promotion until resume (`LLP 1229.002` D4.2 / S1(c)).
        if frame_lifecycle == FrameLifecycle::HiddenPaused {
            let l2_refreshes = if is_ok {
                inflight.outer_refreshes
            } else {
                Vec::new()
            };
            self.held_l1
                .entry(owner)
                .or_default()
                .push(super::turn::HeldL1 {
                    op_id,
                    local_mutation: local_mut,
                    owner_lifetime: expected_lt,
                    action_local: on_handler_action,
                    args: handler_payload,
                    l2_refreshes,
                });
            return Ok(DetailedSendSettlement {
                sent_args,
                l1_faulted: false,
                promoted: None,
                cancelled_dependents,
                refreshed_resources: Vec::new(),
            });
        }

        // Step 2 — Phase L1: atomic handler (fault rolls back L1 only, preserving L0!).
        let mut l1_faulted = false;
        if frame_lifecycle == FrameLifecycle::Mounted {
            if let Some(act) = on_handler_action {
                if self
                    .run_action_turn(owner, act, &handler_payload, None)
                    .is_err()
                {
                    l1_faulted = true;
                    if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
                        if f.lifetime == expected_lt {
                            f.mutations.entry(local_mut).or_default().faulted = true;
                        }
                    }
                }
            }
        }

        // Step 3 — Structural Reconcile & Unmount BEFORE Step 4 promotion (`LLP 1229.002` D2.1 / S1(d)):
        if let Some(fid) = unmount_in_step3 {
            self.retire_frame(fid);
        }

        // Step 4 — Phase L2: declared frame-local refreshes on L0 ok (even if L1 faulted!)
        // + waiting queue promotion ONLY for surviving Mounted frames!
        let mut refreshed_resources = Vec::new();
        let survived_mounted = self
            .frames
            .get(owner.0 as usize)
            .and_then(|o| o.as_ref())
            .is_some_and(|f| f.lifetime == expected_lt && f.lifecycle == FrameLifecycle::Mounted);
        if is_ok && survived_mounted {
            for &(target_frame, target_lt, res_idx) in &inflight.outer_refreshes {
                if target_frame == owner && target_lt == expected_lt {
                    self.refreshed_targets
                        .push((target_frame, target_lt, res_idx));
                    refreshed_resources.push(res_idx);
                }
            }
        }

        let mut promoted = None;
        if survived_mounted {
            promoted = self.promote_next_waiting_send(owner, expected_lt, local_mut);
        }
        self.invalidate_derive_cache();

        Ok(DetailedSendSettlement {
            sent_args,
            l1_faulted,
            promoted,
            cancelled_dependents,
            refreshed_resources,
        })
    }

    pub(super) fn promote_next_waiting_send(
        &mut self,
        owner: FrameId,
        expected_lt: MountLifetimeId,
        local_mut: u32,
    ) -> Option<(u64, Vec<Value>)> {
        let next_entry = self
            .frames
            .get_mut(owner.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|f| f.lifetime == expected_lt && f.lifecycle == FrameLifecycle::Mounted)
            .and_then(|f| {
                if f.mutations
                    .get(&local_mut)
                    .is_some_and(|m| m.in_flight || m.held_occupied > 0)
                {
                    return None;
                }
                let popped = f
                    .send_queues
                    .get_mut(&local_mut)
                    .and_then(VecDeque::pop_front)
                    .or_else(|| {
                        for (&midx, q) in f.send_queues.iter_mut() {
                            if !f
                                .mutations
                                .get(&midx)
                                .is_some_and(|m| m.in_flight || m.held_occupied > 0)
                            {
                                if let Some(e) = q.pop_front() {
                                    return Some(e);
                                }
                            }
                        }
                        None
                    });
                if popped.is_some() {
                    f.active_sends = f.active_sends.saturating_sub(1);
                    for (&midx, m) in f.mutations.iter_mut() {
                        let qlen = f.send_queues.get(&midx).map_or(0, VecDeque::len);
                        let flen = f
                            .fenced_sends
                            .iter()
                            .filter(|e| e.send.local_mutation == midx)
                            .count();
                        m.waiting_len = qlen + flen;
                    }
                }
                popped
            });
        let next = next_entry?;
        let p_id = next.op_id;
        let p_sent = next.sent_args.clone();
        let p_mut = next.send.local_mutation;
        let p_ref = next.send.refreshes.clone();
        self.dispatch_inflight_send(owner, expected_lt, p_mut, p_id, next.send, p_ref);
        Some((p_id, p_sent))
    }

    /// Execute an `on mount:` hook inside an isolated nested [`L1Journal`] (`LLP 1229.002` D4.3 / S1(e)):
    /// any synchronous `Opcode::Emit` inside `on mount:` shares this nested journal so a fault
    /// rolls back ONLY the mount hook and its emitted parent writes without aborting the parent
    /// turn that mounted `frame`!
    pub fn run_on_mount_hook(
        &mut self,
        frame: FrameId,
        local_action: u32,
        args: &[Value],
    ) -> Result<CommitOutcome, Trap> {
        let def = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|f| f.lifecycle == FrameLifecycle::Mounted)
            .map(|f| f.def)
            .ok_or(Trap::Malformed { pc: 0 })?;
        let s = *self
            .slices
            .get(def.0 as usize)
            .ok_or(Trap::Malformed { pc: 0 })?;
        if (local_action as usize) >= DefSlices::len(s.actions) {
            return Err(Trap::Malformed { pc: 0 });
        }
        let act = self
            .plan
            .actions
            .get(s.actions.0 + local_action as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc: 0 })?;

        // Nested mount journal: isolated from the parent turn's already-committed slot writes!
        self.next_collection_turn = self.next_collection_turn.wrapping_add(1);
        let turn_id = self.next_collection_turn;
        let mut nested_journal = L1Journal {
            collection_turn_id: turn_id,
            ..Default::default()
        };
        let mut fuel = Fuel::default();
        let env = exact_core_frames_api::Env::new(frame, ScopeId::ROOT, def);
        if let Err(err) = self.eval_turn_in_env(
            env,
            ArmOccurrence::NONE,
            act.body,
            args,
            Some(act.writes),
            &mut nested_journal,
            &mut fuel,
            0,
        ) {
            if let Some(port) = &self.collection_port {
                port.borrow_mut().rollback_draws(turn_id);
            }
            return Err(err);
        }
        self.seal_and_commit(nested_journal, None)
    }

    /// Inspect a frame's resource state directly (alias helper for tests).
    pub fn inspect_frame_resource(
        &self,
        frame: FrameId,
        local_resource: u32,
    ) -> Option<&FrameResourceState> {
        self.frame_resource_state(frame, local_resource)
    }
}
