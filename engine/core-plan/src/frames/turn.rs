//! Canonical 5-step turn commit, tagged `event_bindings` forwarding & currying,
//! cross-frame atomic `L1` rollback, `HiddenPaused` + Phase `L0`, detached
//! sends, and lazy virtualized list frames (`LLP 1227.003` D2.4 / D3.3).

use super::store::{CallerBinding, MountedFrame};
use super::FrameArena;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use exact_core_eval::Trap;
use exact_core_frames_api::{
    ArmOccurrence, CanonicalFramePath, ComponentHost, DefId, Env, FrameHostError, FrameId,
    FrameLifecycle, FrameSlotKey, MountLifetimeId, ReadDomain, ScopeId, MAX_EMIT_DEPTH,
    MAX_LIVE_FRAMES, MAX_MOUNT_DEPTH,
};
use exact_plan::{CollectionWriteVerb, EventBindingKind, Value};

/// Staged `Send` emitted during Phase 1 and flushed in Phase 3 (before Phase 4 unmount).
#[derive(Debug, Clone, PartialEq)]
pub struct StagedSend {
    pub owner_frame: FrameId,
    pub owner_lifetime: MountLifetimeId,
    pub owner_def: DefId,
    pub local_mutation: u32,
    pub source_name: String,
    pub args: Vec<Value>,
    pub refreshes: Vec<u32>,
}

/// An in-flight `Send` executing under independent transport authority (`LLP 1227.003` D2.4).
#[derive(Debug, Clone, PartialEq)]
pub struct InFlightSend {
    pub op_id: u64,
    pub send: StagedSend,
    /// Surviving outer `(FrameId, MountLifetimeId, local_resource)` targets refreshed on L0 settlement.
    pub outer_refreshes: Vec<(FrameId, MountLifetimeId, u32)>,
    pub settled: bool,
}

/// Staged origin collection write emitted inside a turn (`<= 8` across sync emits).
#[derive(Debug, Clone, PartialEq)]
pub struct StagedCollectionWrite {
    pub owner_frame: FrameId,
    pub collection: u32,
    pub site_group: u16,
    pub verb: CollectionWriteVerb,
    pub payload: Value,
}

/// Phase L1 callback held while its owning frame is `HiddenPaused`.
#[derive(Debug, Clone)]
pub(crate) struct HeldL1 {
    pub(crate) owner_lifetime: MountLifetimeId,
    pub(crate) action_local: u32,
    pub(crate) args: Vec<Value>,
}

/// Author-visible load status for throttled off-screen virtualized list frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadPhase {
    Pending,
    Ready,
}

/// Transactional cross-frame L1 journal rolled back atomically on any trap or abort.
#[derive(Default)]
pub(crate) struct L1Journal {
    pub(crate) staged_slots: BTreeMap<FrameSlotKey, Value>,
    pub(crate) staged_sends: Vec<StagedSend>,
    pub(crate) staged_refreshes: Vec<(FrameId, MountLifetimeId, u32)>,
    pub(crate) staged_collection_writes: Vec<StagedCollectionWrite>,
}

/// Declarative mount entry for reconciling active `CanonicalFramePath` sets.
#[derive(Debug, Clone)]
pub struct MountSpec {
    pub path: CanonicalFramePath,
    pub def: DefId,
    pub mount_parent: FrameId,
    pub caller_frame: FrameId,
    pub caller_def: DefId,
    pub use_local_idx: u32,
    pub captured_locals: Vec<Value>,
}

/// Summary of one committed turn (`LLP 1227.003` D2.4).
#[derive(Debug, Clone, Default)]
pub struct CommitOutcome {
    pub mounted: Vec<FrameId>,
    pub retired: Vec<FrameId>,
    pub dispatched_sends: Vec<u64>,
    pub collection_writes: usize,
}

/// Summary of settling one in-flight send reply (`Phase L0` + optional `Phase L1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendSettlementOutcome {
    /// Owning frame is `Mounted`: L0 committed and L1 callback executed immediately.
    CommittedL0AndL1,
    /// Owning frame is `HiddenPaused`: L0 committed immediately; L1 held until resume.
    CommittedL0HeldL1,
    /// Owning frame is `Retired` (detached send): L0 committed, surviving refreshes fired, L1 skipped.
    DetachedL0SkippedL1,
}

impl FrameArena {
    /// Mount (or preserve existing) component frame at `spec.path`, enforcing `MAX_MOUNT_DEPTH`
    /// and `MAX_LIVE_FRAMES` and resolving `contexts_read` ONCE along `mount_parent`.
    pub fn mount_frame(&mut self, spec: MountSpec) -> Result<FrameId, FrameHostError> {
        if let Some(&existing) = self.path_index.get(&spec.path) {
            if let Some(Some(f)) = self.frames.get_mut(existing.0 as usize) {
                if f.lifecycle != FrameLifecycle::Retired {
                    // Preserve `(FrameId, MountLifetimeId)` across keyed `for` reorders!
                    if let Some(c) = f.caller.as_mut() {
                        c.captured_locals = spec.captured_locals;
                    }
                    return Ok(existing);
                }
            }
        }

        if self.mounted_frame_count() >= MAX_LIVE_FRAMES {
            return Err(FrameHostError::LiveFrameLimitExceeded);
        }
        let parent_depth = self
            .frames
            .get(spec.mount_parent.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|p| p.lifecycle != FrameLifecycle::Retired)
            .map(|p| p.mount_depth)
            .ok_or(FrameHostError::InvalidFrame(spec.mount_parent))?;
        let depth = parent_depth + 1;
        if depth > MAX_MOUNT_DEPTH {
            return Err(FrameHostError::MountDepthExceeded { depth });
        }
        if (spec.def.0 as usize) >= self.slices.len() || spec.def.is_root() {
            return Err(FrameHostError::InvalidDef(spec.def));
        }

        // Resolve `contexts_read` ONCE at mount along `mount_parent` (O(1) reads thereafter!).
        let mut resolved_contexts = BTreeMap::new();
        if let Some(imp) = self.imports.get(spec.def.0 as usize) {
            for &ctx_id in &imp.contexts {
                if let Some(cell) =
                    self.resolve_context_cell_along_mount_parent(Some(spec.mount_parent), ctx_id)
                {
                    resolved_contexts.insert(ctx_id, cell);
                }
            }
        }

        let id = FrameId(self.frames.len() as u32);
        let lifetime = MountLifetimeId(self.next_lifetime);
        self.next_lifetime += 1;

        for &cell in resolved_contexts.values() {
            self.contexts.subscribe(cell, id);
        }

        let frame = MountedFrame {
            id,
            def: spec.def,
            lifetime,
            lifecycle: FrameLifecycle::Mounted,
            mount_depth: depth,
            path: spec.path.clone(),
            mount_parent: Some(spec.mount_parent),
            caller: Some(CallerBinding {
                caller_frame: spec.caller_frame,
                caller_def: spec.caller_def,
                use_local_idx: spec.use_local_idx,
                captured_locals: spec.captured_locals,
                confirmed_props: Vec::new(),
                optimistic_props: None,
            }),
            slots: BTreeMap::new(),
            initial_slots: BTreeMap::new(),
            optimistic_slots: None,
            provided_contexts: BTreeMap::new(),
            resolved_contexts,
            context_dirty_version: 0,
            slot_param_scopes: BTreeMap::new(),
            active_sends: 0,
        };
        self.frames.push(Some(frame));
        self.path_index.insert(spec.path, id);
        let _ = self.initialize_frame_slots(id);
        Ok(id)
    }

    /// Transition a live frame (and its visual `mount_parent` descendants) to `HiddenPaused`.
    pub fn pause_frame(&mut self, frame: FrameId) -> Result<(), FrameHostError> {
        let targets = self.collect_subtree_preorder(frame)?;
        for fid in targets {
            if let Some(Some(f)) = self.frames.get_mut(fid.0 as usize) {
                if f.lifecycle == FrameLifecycle::Mounted {
                    f.lifecycle = FrameLifecycle::HiddenPaused;
                }
            }
        }
        Ok(())
    }

    /// Resume a `HiddenPaused` frame and flush any held Phase `L1` callbacks in order.
    pub fn resume_frame(&mut self, frame: FrameId) -> Result<usize, Trap> {
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            if f.lifecycle == FrameLifecycle::HiddenPaused {
                f.lifecycle = FrameLifecycle::Mounted;
            }
        }
        let held = self.held_l1.remove(&frame).unwrap_or_default();
        let mut ran = 0usize;
        for cb in held {
            if self.frame_lifetime(frame) == Some(cb.owner_lifetime) {
                self.run_action_turn(frame, cb.action_local, &cb.args, None)?;
                ran += 1;
            }
        }
        Ok(ran)
    }

    /// Retire `frame` and all visual `mount_parent` descendants in reverse order:
    /// drops local cells/optimistic overlays/held L1 while keeping in-flight sends detached.
    pub fn retire_frame(&mut self, frame: FrameId) -> Vec<FrameId> {
        let Ok(mut order) = self.collect_subtree_preorder(frame) else {
            return Vec::new();
        };
        // Reverse-order unmount (`LLP 1227.003` D2.4).
        order.reverse();
        let mut retired = Vec::new();
        for fid in order {
            if fid.is_root() {
                continue;
            }
            if let Some(Some(f)) = self.frames.get_mut(fid.0 as usize) {
                if f.lifecycle != FrameLifecycle::Retired {
                    f.lifecycle = FrameLifecycle::Retired;
                    f.optimistic_slots = None;
                    f.slots.clear();
                    self.path_index.remove(&f.path);
                    // Drop any held HiddenPaused L1 callbacks cleanly!
                    self.held_l1.remove(&fid);
                    retired.push(fid);
                }
            }
        }
        retired
    }

    fn collect_subtree_preorder(&self, root: FrameId) -> Result<Vec<FrameId>, FrameHostError> {
        if self
            .frames
            .get(root.0 as usize)
            .and_then(|o| o.as_ref())
            .is_none()
        {
            return Err(FrameHostError::InvalidFrame(root));
        }
        let mut out = Vec::new();
        let mut stack = alloc::vec![root];
        while let Some(cur) = stack.pop() {
            out.push(cur);
            // Push children in reverse path order so stack pops in deterministic pre-order.
            let mut children: Vec<(CanonicalFramePath, FrameId)> = self
                .frames
                .iter()
                .filter_map(|o| o.as_ref())
                .filter(|f| f.lifecycle != FrameLifecycle::Retired && f.mount_parent == Some(cur))
                .map(|f| (f.path.clone(), f.id))
                .collect();
            children.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, cid) in children {
                stack.push(cid);
            }
        }
        Ok(out)
    }

    /// Execute a def-local action turn (and optionally reconcile a new mounted set in Step 4,
    /// supporting "save & close modal" where Step 3 flushes staged sends BEFORE Step 4 unmounts!).
    pub fn run_action_turn(
        &mut self,
        frame: FrameId,
        local_action: u32,
        args: &[Value],
        unmount_after_flush: Option<FrameId>,
    ) -> Result<CommitOutcome, Trap> {
        let def = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|f| f.lifecycle == FrameLifecycle::Mounted)
            .map(|f| f.def)
            .ok_or(Trap::Malformed { pc: 0 })?;
        let s = self.slices[def.0 as usize];
        let act = self
            .plan
            .actions
            .get(s.actions.0 + local_action as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc: 0 })?;

        let mut journal = L1Journal::default();
        let env = Env::new(frame, ScopeId::ROOT, def);
        // Step 1: execute action body against transactional L1Journal.
        self.eval_turn_in_env(env, ArmOccurrence::NONE, act.body, args, &mut journal)?;
        // Steps 2–5: seal L1, flush sends (before unmount!), retire unmounted frames.
        Ok(self.seal_and_commit(journal, unmount_after_flush))
    }

    /// Execute a child action that writes local state and then synchronously emits
    /// `child_event_idx` through `event_bindings` (`Action | ForwardEvent | None`),
    /// rolling back BOTH child and parent L1 writes atomically if any guard or parent
    /// action fails (`LLP 1227.003` D2.4 / D3.3).
    pub fn run_child_action_then_emit(
        &mut self,
        child_frame: FrameId,
        child_action: Option<(u32, &[Value])>,
        child_event_idx: u32,
        emitted_payload: &[Value],
        unmount_after_flush: Option<FrameId>,
    ) -> Result<CommitOutcome, Trap> {
        let mut journal = L1Journal::default();

        // Step 1a: optional child local action writes into shared cross-frame L1Journal.
        if let Some((act_idx, act_args)) = child_action {
            let def = self
                .frames
                .get(child_frame.0 as usize)
                .and_then(|o| o.as_ref())
                .filter(|f| f.lifecycle == FrameLifecycle::Mounted)
                .map(|f| f.def)
                .ok_or(Trap::Malformed { pc: 0 })?;
            let s = self.slices[def.0 as usize];
            let act = self
                .plan
                .actions
                .get(s.actions.0 + act_idx as usize)
                .cloned()
                .ok_or(Trap::Malformed { pc: 0 })?;
            let env = Env::new(child_frame, ScopeId::ROOT, def);
            self.eval_turn_in_env(env, ArmOccurrence::NONE, act.body, act_args, &mut journal)?;
        }

        // Step 1b: iteratively resolve `ForwardEvent` -> `Action | None` up to `MAX_EMIT_DEPTH`,
        // accumulating curried `bound_args` outermost-first and checking guards.
        let mut cur_frame = child_frame;
        let mut cur_event = child_event_idx;
        let mut cur_payload: Vec<Value> = emitted_payload.to_vec();

        for depth in 0..=MAX_EMIT_DEPTH {
            if depth == MAX_EMIT_DEPTH {
                return Err(Trap::CallDepth { pc: 0 });
            }
            let caller = self
                .frames
                .get(cur_frame.0 as usize)
                .and_then(|o| o.as_ref())
                .and_then(|f| f.caller.clone())
                .ok_or(Trap::Malformed { pc: 0 })?;
            let cs = self.slices[caller.caller_def.0 as usize];
            let use_row =
                &self.plan.component_uses[cs.component_uses.0 + caller.use_local_idx as usize];
            let eb_idx = use_row.event_bindings.start + cur_event;
            if cur_event >= use_row.event_bindings.len {
                return Err(Trap::Malformed { pc: 0 });
            }
            let eb = self.plan.component_event_bindings
                [cs.component_event_bindings.0 + eb_idx as usize]
                .clone();
            let caller_env = Env::new(caller.caller_frame, ScopeId::ROOT, caller.caller_def);

            // Check optional event guard in Caller's confirmed environment.
            if eb.has_guard {
                let g = self.eval_code_in_env(
                    caller_env,
                    ArmOccurrence::NONE,
                    eb.guard_expr,
                    ReadDomain::Confirmed,
                    &[],
                )?;
                if g != Value::Bool(true) {
                    // False runtime guard rolls back BOTH child and parent L1 writes atomically!
                    return Err(Trap::TurnAborted { pc: 0 });
                }
            }

            // Evaluate curried `bound_args` in Caller's confirmed environment.
            let mut bound_vals = Vec::with_capacity(eb.bound_args.len as usize);
            for arg_id in eb.bound_args.iter() {
                let code = self.plan.args[cs.args.0 + arg_id.0 as usize].expr;
                bound_vals.push(self.eval_code_in_env(
                    caller_env,
                    ArmOccurrence::NONE,
                    code,
                    ReadDomain::Confirmed,
                    &[],
                )?);
            }

            // Merge `[bound_args..., cur_payload...]` outermost-first per `event_param_maps`.
            let merged = if eb.param_map.is_empty() {
                let mut m = bound_vals;
                m.extend(cur_payload.iter().cloned());
                m
            } else {
                let mut m = Vec::with_capacity(eb.param_map.len as usize);
                for pid in eb.param_map.iter() {
                    let src = self.plan.event_param_maps[cs.event_param_maps.0 + pid.0 as usize]
                        .source_idx;
                    if (src & 0x8000) == 0 {
                        m.push(
                            bound_vals
                                .get(src as usize)
                                .cloned()
                                .ok_or(Trap::BadParam { pc: 0, index: src })?,
                        );
                    } else {
                        let ei = (src & 0x7fff) as usize;
                        m.push(cur_payload.get(ei).cloned().ok_or(Trap::BadParam {
                            pc: 0,
                            index: ei as u16,
                        })?);
                    }
                }
                m
            };

            match eb.kind {
                EventBindingKind::None => break,
                EventBindingKind::Action => {
                    let act = self
                        .plan
                        .actions
                        .get(cs.actions.0 + eb.target_id as usize)
                        .cloned()
                        .ok_or(Trap::Malformed { pc: 0 })?;
                    self.eval_turn_in_env(
                        caller_env,
                        ArmOccurrence::NONE,
                        act.body,
                        &merged,
                        &mut journal,
                    )?;
                    break;
                }
                EventBindingKind::ForwardEvent => {
                    cur_frame = caller.caller_frame;
                    cur_event = eb.target_id;
                    cur_payload = merged;
                }
            }
        }

        // Steps 2–5: seal L1 atomically, flush sends before unmount, retire unmounted frames.
        Ok(self.seal_and_commit(journal, unmount_after_flush))
    }

    fn seal_and_commit(
        &mut self,
        journal: L1Journal,
        unmount_after_flush: Option<FrameId>,
    ) -> CommitOutcome {
        let mut outcome = CommitOutcome::default();

        // Step 2: Seal L1 slot writes into confirmed base cells.
        for (key, val) in journal.staged_slots {
            let _ = self.write_frame_slot_confirmed(key.frame, key.arm_occurrence, key.slot, val);
        }
        outcome.collection_writes = journal.staged_collection_writes.len();
        self.committed_collection_writes
            .extend(journal.staged_collection_writes);
        self.refreshed_targets.extend(journal.staged_refreshes);

        // Step 3: Flush staged sends BEFORE Step 4 unmount (solving "save & close modal"!).
        for staged in journal.staged_sends {
            let op_id = self.next_op_id;
            self.next_op_id += 1;
            if let Some(Some(f)) = self.frames.get_mut(staged.owner_frame.0 as usize) {
                f.active_sends += 1;
            }
            // Attach surviving outer refresh targets from mount_parent chain / root.
            let mut outer_refreshes = Vec::new();
            for &res_idx in &staged.refreshes {
                outer_refreshes.push((FrameId::ROOT, MountLifetimeId(0), res_idx));
            }
            self.in_flight_sends.push(InFlightSend {
                op_id,
                send: staged,
                outer_refreshes,
                settled: false,
            });
            outcome.dispatched_sends.push(op_id);
        }

        // Step 4: Retire unmounted frames (in-flight sends stay alive & detached!).
        if let Some(fid) = unmount_after_flush {
            outcome.retired = self.retire_frame(fid);
        }
        outcome
    }

    /// Settle one in-flight `Send` reply (`LLP 1227.003` D2.4):
    /// - **Phase L0** runs immediately on arrival regardless of `Mounted` / `HiddenPaused` / `Retired`,
    ///   retiring optimistic overlays, decrementing `active_sends`, and firing surviving `refreshes`.
    /// - **Phase L1** executes immediately when `Mounted`, is held when `HiddenPaused`,
    ///   and is skipped completely when `Retired` (detached send).
    pub fn settle_send_reply(
        &mut self,
        op_id: u64,
        on_ok_action: Option<u32>,
        reply_args: &[Value],
    ) -> Result<SendSettlementOutcome, Trap> {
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

        // Phase L0 (ALWAYS runs on arrival!):
        // 1. Retire optimistic overlays on owner & decrement active send counter.
        self.clear_optimistic_overlays(owner);
        if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
            if f.lifetime == expected_lt {
                f.active_sends = f.active_sends.saturating_sub(1);
            }
        }
        // 2. Fire `refreshes` targeting surviving live frames (tagged by `(FrameId, MountLifetimeId)`).
        for &(target_frame, target_lt, res_idx) in &inflight.outer_refreshes {
            let alive = self
                .frames
                .get(target_frame.0 as usize)
                .and_then(|o| o.as_ref())
                .is_some_and(|f| f.lifecycle != FrameLifecycle::Retired && f.lifetime == target_lt);
            if alive {
                self.refreshed_targets
                    .push((target_frame, target_lt, res_idx));
            }
        }

        // Phase L1 disposition based on owning frame lifecycle:
        let state = self
            .frames
            .get(owner.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|f| f.lifetime == expected_lt)
            .map(|f| f.lifecycle)
            .unwrap_or(FrameLifecycle::Retired);

        match state {
            FrameLifecycle::Mounted => {
                if let Some(act) = on_ok_action {
                    self.run_action_turn(owner, act, reply_args, None)?;
                }
                Ok(SendSettlementOutcome::CommittedL0AndL1)
            }
            FrameLifecycle::HiddenPaused => {
                if let Some(act) = on_ok_action {
                    self.held_l1.entry(owner).or_default().push(HeldL1 {
                        owner_lifetime: expected_lt,
                        action_local: act,
                        args: reply_args.to_vec(),
                    });
                }
                Ok(SendSettlementOutcome::CommittedL0HeldL1)
            }
            FrameLifecycle::Retired => {
                // Detached send: skip `on ok` / `on err` L1 completely!
                Ok(SendSettlementOutcome::DetachedL0SkippedL1)
            }
        }
    }

    /// Reconcile a virtualized `for` window (`LLP 1227.003` D2.4):
    /// - Mounts visible rows lazily in pre-order (preserving `(FrameId, MountLifetimeId)` on reorders);
    /// - Retires untouched clean default-state off-screen frames;
    /// - Retains off-screen frames carrying dirty local state or active in-flight sends;
    /// - Records off-screen throttled loads as `LoadPhase::Pending` outside `CanonicalState`.
    pub fn reconcile_virtual_window(
        &mut self,
        parent_frame: FrameId,
        visible_specs: &[MountSpec],
        all_known_offscreen_paths: &[CanonicalFramePath],
    ) -> Result<CommitOutcome, FrameHostError> {
        let mut outcome = CommitOutcome::default();
        let mut visible_paths = BTreeSet::new();

        // Pre-order mount of visible window frames.
        for spec in visible_specs {
            visible_paths.insert(spec.path.clone());
            self.throttled_loads.remove(&spec.path);
            let existed = self.frame_at_path(&spec.path).is_some();
            let fid = self.mount_frame(spec.clone())?;
            if !existed {
                outcome.mounted.push(fid);
            }
        }

        // Throttle off-screen loads as `Pending` outside `CanonicalState`.
        for p in all_known_offscreen_paths {
            if !visible_paths.contains(p) {
                self.throttled_loads.insert(p.clone(), LoadPhase::Pending);
            }
        }

        // Reverse-order retirement of clean untouched off-screen children of `parent_frame`.
        let mut candidates: Vec<(CanonicalFramePath, FrameId)> = self
            .frames
            .iter()
            .filter_map(|o| o.as_ref())
            .filter(|f| {
                f.lifecycle != FrameLifecycle::Retired
                    && f.mount_parent == Some(parent_frame)
                    && !visible_paths.contains(&f.path)
                    && f.is_clean_for_virtual_retirement()
            })
            .map(|f| (f.path.clone(), f.id))
            .collect();
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, fid) in candidates {
            outcome.retired.extend(self.retire_frame(fid));
        }

        Ok(outcome)
    }
}
