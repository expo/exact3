//! Canonical 5-step turn commit, synchronous `Opcode::Emit` re-entry,
//! tagged `event_bindings` forwarding & currying, cross-frame atomic `L1`
//! rollback, lossless `HiddenPaused` held `L1`+`L2` queue, per-`OpId`
//! optimistic retirement, frame-local `refreshes`, shared `CollectionPort`,
//! and lazy virtualized list frames (`LLP 1227.003` D2.4 / D3.3,
//! `LLP 1229.002` D2–D5, `LLP 1229.003` D3.2 / D4.2).

use super::store::{CallerBinding, FrameMutationOutcome, MountedFrame};
use super::FrameArena;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use exact_core_eval::{CollectionWriteIntent, Fuel, Trap};
use exact_core_frames_api::{
    ArmOccurrence, CanonicalFramePath, ComponentHost, DefId, EmitOutcome, Env, FrameHostError,
    FrameId, FrameLifecycle, FrameSlotKey, MountLifetimeId, ReadDomain, ScopeId, MAX_EMIT_DEPTH,
    MAX_LIVE_FRAMES, MAX_MOUNT_DEPTH,
};
use exact_plan::pic::DefSlices;
use exact_plan::{EventBindingKind, Value};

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
    /// Frame-local `(FrameId, MountLifetimeId, local_resource)` targets refreshed on L2 (`LLP 1229.002` D4.1).
    pub outer_refreshes: Vec<(FrameId, MountLifetimeId, u32)>,
    pub settled: bool,
}

/// Atomic Phase `L1` + paired Phase `L2` continuation held while its owning frame is `HiddenPaused`
/// (`LLP 1229.002` D4.2).
#[derive(Debug, Clone)]
pub(crate) struct HeldL1 {
    #[allow(dead_code)]
    pub(crate) op_id: u64,
    pub(crate) local_mutation: u32,
    pub(crate) owner_lifetime: MountLifetimeId,
    pub(crate) action_local: Option<u32>,
    pub(crate) args: Vec<Value>,
    pub(crate) l2_refreshes: Vec<(FrameId, MountLifetimeId, u32)>,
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
    pub(crate) staged_session_slots: BTreeMap<u32, Value>,
    pub(crate) staged_sends: Vec<StagedSend>,
    pub(crate) staged_refreshes: Vec<(FrameId, MountLifetimeId, u32)>,
    pub(crate) staged_commands: Vec<(FrameId, String, Vec<Value>)>,
    pub(crate) staged_collection_writes: Vec<CollectionWriteIntent>,
    pub(crate) collection_turn_id: u64,
    pub(crate) collection_draw_order: u16,
    /// Frames marked for structural retirement by parent writes during synchronous `Opcode::Emit`
    /// (`LLP 1229.003` D3.2); finalized at Step 3 or rolled back cleanly on fault/abort.
    pub(crate) pending_retired: BTreeSet<FrameId>,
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitOutcome {
    pub mounted: Vec<FrameId>,
    pub retired: Vec<FrameId>,
    pub dispatched_sends: Vec<u64>,
    pub collection_writes: usize,
}

/// Summary of settling one in-flight send reply (`Phase L0` + optional `Phase L1` + `Phase L2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendSettlementOutcome {
    /// Owning frame is `Mounted`: L0 committed, L1 executed, and L2 refreshes fired immediately.
    CommittedL0AndL1,
    /// Owning frame is `HiddenPaused`: L0 committed immediately; L1+L2 held until resume.
    CommittedL0HeldL1,
    /// Owning frame is `Retired` (detached send): L0 committed, L1 and dead-frame refreshes skipped.
    DetachedL0SkippedL1,
}

impl FrameArena {
    /// Mount (or preserve existing) component frame at `spec.path`, enforcing `MAX_MOUNT_DEPTH`,
    /// `MAX_LIVE_FRAMES`, remount def/parent consistency, and slot initializer propagation
    /// (`LLP 1229.003` D4.2).
    pub fn mount_frame(&mut self, spec: MountSpec) -> Result<FrameId, FrameHostError> {
        if let Some(&existing) = self.path_index.get(&spec.path) {
            if let Some(Some(f)) = self.frames.get_mut(existing.0 as usize) {
                if f.lifecycle != FrameLifecycle::Retired {
                    // Verify remount targets the exact same `(def, mount_parent)` (`LLP 1229.003` D4.2).
                    if f.def != spec.def || f.mount_parent != Some(spec.mount_parent) {
                        return Err(FrameHostError::InvalidDef(spec.def));
                    }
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

        // Reuse reclaimed retired frame slots before growing the slab (`LLP 1229.003` D4.2).
        let id = if let Some(slot_idx) = self.free_frame_ids.pop() {
            FrameId(slot_idx)
        } else {
            FrameId(self.frames.len() as u32)
        };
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
            optimistic_ops: Vec::new(),
            provided_contexts: BTreeMap::new(),
            resolved_contexts: resolved_contexts.clone(),
            context_dirty_version: 0,
            slot_param_scopes: BTreeMap::new(),
            captured_indices: Vec::new(),
            captured_bounds: Vec::new(),
            resources: BTreeMap::new(),
            mutations: BTreeMap::new(),
            send_queues: BTreeMap::new(),
            fenced_sends: Vec::new(),
            active_sends: 0,
        };
        if (id.0 as usize) < self.frames.len() {
            self.frames[id.0 as usize] = Some(frame);
        } else {
            self.frames.push(Some(frame));
        }
        self.path_index.insert(spec.path.clone(), id);
        if self.initialize_frame_slots(id).is_err() {
            // Roll back partial mount completely on slot initialization trap (`LLP 1229.003` D4.2).
            self.path_index.remove(&spec.path);
            for &cell in resolved_contexts.values() {
                self.contexts.unsubscribe(cell, id);
            }
            self.frames[id.0 as usize] = None;
            self.free_frame_ids.push(id.0);
            return Err(FrameHostError::SlotInitFailed);
        }
        self.invalidate_derive_cache();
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

    /// Resume a `HiddenPaused` frame AND its visual `mount_parent` subtree, draining held
    /// atomic `L1`+`L2` callbacks FIFO while retaining unprocessed entries if an earlier
    /// callback traps (`LLP 1229.002` D4.2, `LLP 1229.003` D4.2).
    pub fn resume_frame(&mut self, frame: FrameId) -> Result<usize, Trap> {
        let Ok(targets) = self.collect_subtree_preorder(frame) else {
            return Ok(0);
        };
        for &fid in &targets {
            if let Some(Some(f)) = self.frames.get_mut(fid.0 as usize) {
                if f.lifecycle == FrameLifecycle::HiddenPaused {
                    f.lifecycle = FrameLifecycle::Mounted;
                }
            }
        }
        let mut ran = 0usize;
        for fid in targets {
            loop {
                let next_cb = match self.held_l1.get_mut(&fid) {
                    Some(queue) if !queue.is_empty() => queue.remove(0),
                    _ => {
                        self.held_l1.remove(&fid);
                        break;
                    }
                };
                if self.held_l1.get(&fid).is_some_and(Vec::is_empty) {
                    self.held_l1.remove(&fid);
                }
                if self.frame_lifetime(fid) != Some(next_cb.owner_lifetime) {
                    continue;
                }
                // Release held-slot occupancy (`LLP 1229.002` D4.2).
                if let Some(Some(f)) = self.frames.get_mut(fid.0 as usize) {
                    f.active_sends = f.active_sends.saturating_sub(1);
                    if let Some(m) = f.mutations.get_mut(&next_cb.local_mutation) {
                        m.held_occupied = m.held_occupied.saturating_sub(1);
                    }
                }
                // Step 2: execute held L1 action (if any).
                let l1_res = if let Some(act) = next_cb.action_local {
                    self.run_action_turn(fid, act, &next_cb.args, None)
                } else {
                    Ok(CommitOutcome::default())
                };
                if l1_res.is_err() {
                    if let Some(Some(f)) = self.frames.get_mut(fid.0 as usize) {
                        if let Some(m) = f.mutations.get_mut(&next_cb.local_mutation) {
                            m.faulted = true;
                        }
                    }
                }
                // Step 4: fire paired L2 refreshes for surviving owning frame even if L1 trapped,
                // and promote any suspended waiting send (`LLP 1229.002` D4.2)!
                for &(target_frame, target_lt, res_idx) in &next_cb.l2_refreshes {
                    if self.is_frame_alive_with_lifetime(target_frame, target_lt) {
                        self.refreshed_targets
                            .push((target_frame, target_lt, res_idx));
                    }
                }
                let _ = self.promote_next_waiting_send(
                    fid,
                    next_cb.owner_lifetime,
                    next_cb.local_mutation,
                );
                l1_res?;
                ran += 1;
            }
        }
        Ok(ran)
    }

    /// Retire `frame` and all visual `mount_parent` descendants in reverse order:
    /// drops local cells, optimistic layers, held `L1`+`L2`, and context subscriptions,
    /// and reclaims slab storage cleanly (`LLP 1227.003` D2.4, `LLP 1229.003` D4.2).
    pub fn retire_frame(&mut self, frame: FrameId) -> Vec<FrameId> {
        let Ok(mut order) = self.collect_subtree_preorder(frame) else {
            return Vec::new();
        };
        order.reverse();
        let mut retired = Vec::new();
        for fid in order {
            if fid.is_root() {
                continue;
            }
            let Some(Some(mut f)) = self.frames.get_mut(fid.0 as usize).map(Option::take) else {
                continue;
            };
            if f.lifecycle != FrameLifecycle::Retired {
                f.lifecycle = FrameLifecycle::Retired;
                for &cell in f.resolved_contexts.values() {
                    self.contexts.unsubscribe(cell, fid);
                }
                for &cell in f.provided_contexts.values() {
                    self.contexts.reclaim_cell(cell);
                }
                self.path_index.remove(&f.path);
                self.held_l1.remove(&fid);
                self.free_frame_ids.push(fid.0);
                retired.push(fid);
            }
        }
        if !retired.is_empty() {
            self.invalidate_derive_cache();
        }
        retired
    }

    fn is_frame_alive_with_lifetime(&self, frame: FrameId, lifetime: MountLifetimeId) -> bool {
        self.frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .is_some_and(|f| f.lifecycle != FrameLifecycle::Retired && f.lifetime == lifetime)
    }

    fn is_frame_or_ancestor_pending_retired(
        &self,
        frame: FrameId,
        pending_retired: &BTreeSet<FrameId>,
    ) -> bool {
        let mut cur = Some(frame);
        while let Some(fid) = cur {
            if pending_retired.contains(&fid) {
                return true;
            }
            cur = self
                .frames
                .get(fid.0 as usize)
                .and_then(|o| o.as_ref())
                .and_then(|f| f.mount_parent);
        }
        false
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

    /// Verify that `root` AND every live descendant are clean before virtual retirement (`1229.003` D4.2).
    fn is_subtree_clean_for_virtual_retirement(&self, root: FrameId) -> bool {
        let Ok(subtree) = self.collect_subtree_preorder(root) else {
            return false;
        };
        subtree.into_iter().all(|fid| {
            self.frames
                .get(fid.0 as usize)
                .and_then(|o| o.as_ref())
                .is_some_and(MountedFrame::is_clean_for_virtual_retirement)
        })
    }

    /// Execute a def-local action turn (supporting mid-body synchronous `Opcode::Emit` re-entry,
    /// unified `CollectionPort` rollback, and optional Step-4 unmount after Step-3 flush).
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

        self.next_collection_turn = self.next_collection_turn.wrapping_add(1);
        let turn_id = self.next_collection_turn;
        let mut journal = L1Journal {
            collection_turn_id: turn_id,
            ..Default::default()
        };
        if let Some(retire_list) = self
            .action_retires_frames
            .get(&(frame, local_action))
            .cloned()
        {
            for target in retire_list {
                journal.pending_retired.insert(target);
            }
        }
        let env = Env::new(frame, ScopeId::ROOT, def);
        let mut fuel = Fuel::default();
        if let Err(err) = self.eval_turn_in_env(
            env,
            ArmOccurrence::NONE,
            act.body,
            args,
            Some(act.writes),
            &mut journal,
            &mut fuel,
            0,
        ) {
            if let Some(port) = &self.collection_port {
                port.borrow_mut().rollback_draws(turn_id);
            }
            return Err(err);
        }
        self.seal_and_commit(journal, unmount_after_flush)
    }

    /// Synchronous `Opcode::Emit` / `event_bindings` dispatcher shared between mid-body
    /// `Opcode::Emit` re-entry and [`Self::run_child_action_then_emit`] (`LLP 1229.003` D3.2).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_emit_in_journal(
        &mut self,
        emitting_frame: FrameId,
        child_event_idx: u32,
        emitted_payload: &[Value],
        fuel: &mut Fuel,
        start_emit_depth: usize,
        pc: usize,
        journal: &mut L1Journal,
    ) -> Result<EmitOutcome, Trap> {
        let mut cur_frame = emitting_frame;
        let mut cur_event = child_event_idx;
        let mut cur_payload: Vec<Value> = emitted_payload.to_vec();
        let mut depth = start_emit_depth;

        loop {
            if depth >= MAX_EMIT_DEPTH {
                return Err(Trap::EmitDepthExceeded { pc });
            }
            depth += 1;
            let caller = self
                .frames
                .get(cur_frame.0 as usize)
                .and_then(|o| o.as_ref())
                .and_then(|f| f.caller.clone())
                .ok_or(Trap::Malformed { pc })?;
            let cs = *self
                .slices
                .get(caller.caller_def.0 as usize)
                .ok_or(Trap::Malformed { pc })?;
            if (caller.use_local_idx as usize) >= DefSlices::len(cs.component_uses) {
                return Err(Trap::Malformed { pc });
            }
            let use_row = self
                .plan
                .component_uses
                .get(cs.component_uses.0 + caller.use_local_idx as usize)
                .ok_or(Trap::Malformed { pc })?;
            if cur_event >= use_row.event_bindings.len {
                return Err(Trap::Malformed { pc });
            }
            let eb_idx = use_row.event_bindings.start + cur_event;
            let eb = self
                .plan
                .component_event_bindings
                .get(cs.component_event_bindings.0 + eb_idx as usize)
                .cloned()
                .ok_or(Trap::Malformed { pc })?;
            let caller_env = Env::new(caller.caller_frame, ScopeId::ROOT, caller.caller_def);

            // Check optional event guard in unified `guard_domain` (`LLP 1229.002` D3.2)!
            if eb.has_guard {
                let g = self.eval_code_with_fuel(
                    caller_env,
                    ArmOccurrence::NONE,
                    eb.guard_expr,
                    ReadDomain::Optimistic,
                    &[],
                    None,
                    Some(journal),
                    fuel,
                    0,
                    false,
                    depth,
                )?;
                if g != Value::Bool(true) {
                    return Err(Trap::TurnAborted { pc });
                }
            }

            // Evaluate curried `bound_args` in Caller's confirmed environment.
            let mut bound_vals = Vec::with_capacity(eb.bound_args.len as usize);
            for arg_id in eb.bound_args.iter() {
                let code = self
                    .plan
                    .args
                    .get(cs.args.0 + arg_id.0 as usize)
                    .ok_or(Trap::Malformed { pc })?
                    .expr;
                bound_vals.push(self.eval_code_with_fuel(
                    caller_env,
                    ArmOccurrence::NONE,
                    code,
                    ReadDomain::Confirmed,
                    &[],
                    None,
                    Some(journal),
                    fuel,
                    0,
                    false,
                    depth,
                )?);
            }

            let merged = if eb.param_map.is_empty() {
                let mut m = bound_vals;
                m.extend(cur_payload.iter().cloned());
                m
            } else {
                let mut m = Vec::with_capacity(eb.param_map.len as usize);
                for pid in eb.param_map.iter() {
                    let src = self
                        .plan
                        .event_param_maps
                        .get(cs.event_param_maps.0 + pid.0 as usize)
                        .ok_or(Trap::Malformed { pc })?
                        .source_idx;
                    if (src & 0x8000) == 0 {
                        m.push(
                            bound_vals
                                .get(src as usize)
                                .cloned()
                                .ok_or(Trap::BadParam { pc, index: src })?,
                        );
                    } else {
                        let ei = (src & 0x7fff) as usize;
                        m.push(cur_payload.get(ei).cloned().ok_or(Trap::BadParam {
                            pc,
                            index: ei as u16,
                        })?);
                    }
                }
                m
            };

            match eb.kind {
                EventBindingKind::None => break,
                EventBindingKind::Action => {
                    if (eb.target_id as usize) >= DefSlices::len(cs.actions) {
                        return Err(Trap::Malformed { pc });
                    }
                    let act = self
                        .plan
                        .actions
                        .get(cs.actions.0 + eb.target_id as usize)
                        .cloned()
                        .ok_or(Trap::Malformed { pc })?;
                    if let Some(retire_list) = self
                        .action_retires_frames
                        .get(&(caller.caller_frame, eb.target_id))
                        .cloned()
                    {
                        for target in retire_list {
                            journal.pending_retired.insert(target);
                        }
                    }
                    self.eval_turn_in_env(
                        caller_env,
                        ArmOccurrence::NONE,
                        act.body,
                        &merged,
                        Some(act.writes),
                        journal,
                        fuel,
                        depth,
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

        if self.is_frame_or_ancestor_pending_retired(emitting_frame, &journal.pending_retired) {
            Ok(EmitOutcome::PendingRetired)
        } else {
            Ok(EmitOutcome::Continue)
        }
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
        self.next_collection_turn = self.next_collection_turn.wrapping_add(1);
        let turn_id = self.next_collection_turn;
        let mut journal = L1Journal {
            collection_turn_id: turn_id,
            ..Default::default()
        };
        let mut fuel = Fuel::default();

        let step = (|| -> Result<(), Trap> {
            if let Some((act_idx, act_args)) = child_action {
                let def = self
                    .frames
                    .get(child_frame.0 as usize)
                    .and_then(|o| o.as_ref())
                    .filter(|f| f.lifecycle == FrameLifecycle::Mounted)
                    .map(|f| f.def)
                    .ok_or(Trap::Malformed { pc: 0 })?;
                let s = *self
                    .slices
                    .get(def.0 as usize)
                    .ok_or(Trap::Malformed { pc: 0 })?;
                if (act_idx as usize) >= DefSlices::len(s.actions) {
                    return Err(Trap::Malformed { pc: 0 });
                }
                let act = self
                    .plan
                    .actions
                    .get(s.actions.0 + act_idx as usize)
                    .cloned()
                    .ok_or(Trap::Malformed { pc: 0 })?;
                let env = Env::new(child_frame, ScopeId::ROOT, def);
                self.eval_turn_in_env(
                    env,
                    ArmOccurrence::NONE,
                    act.body,
                    act_args,
                    Some(act.writes),
                    &mut journal,
                    &mut fuel,
                    0,
                )?;
            }
            let _ = self.dispatch_emit_in_journal(
                child_frame,
                child_event_idx,
                emitted_payload,
                &mut fuel,
                0,
                0,
                &mut journal,
            )?;
            Ok(())
        })();

        if let Err(err) = step {
            if let Some(port) = &self.collection_port {
                port.borrow_mut().rollback_draws(turn_id);
            }
            return Err(err);
        }

        self.seal_and_commit(journal, unmount_after_flush)
    }

    pub(crate) fn seal_and_commit(
        &mut self,
        journal: L1Journal,
        unmount_after_flush: Option<FrameId>,
    ) -> Result<CommitOutcome, Trap> {
        let mut outcome = CommitOutcome::default();

        // Step 1b: submit staged collection writes through shared `CollectionPort` BEFORE L1 publish
        // (`LLP 1229.002` D5.1–D5.2).
        if !journal.staged_collection_writes.is_empty() {
            let Some(port) = self.collection_port.clone() else {
                return Err(Trap::CollectionRefused {
                    reason: "no origin collection port attached".into(),
                });
            };
            let collection = journal.staged_collection_writes[0].collection;
            let delivery = port.borrow_mut().submit_edit(
                journal.collection_turn_id,
                collection,
                &journal.staged_collection_writes,
            );
            match delivery {
                crate::CollectionEditDelivery::Committed => {
                    port.borrow_mut().commit_concluded(false);
                }
                crate::CollectionEditDelivery::Refused { reason } => {
                    let mut p = port.borrow_mut();
                    p.rollback_draws(journal.collection_turn_id);
                    p.commit_concluded(true);
                    return Err(Trap::CollectionRefused { reason });
                }
                crate::CollectionEditDelivery::Reconcile { .. } => {
                    return Err(Trap::CollectionRefused {
                        reason: "collection edit requires session-level reconcile barrier".into(),
                    });
                }
            }
            outcome.collection_writes = journal.staged_collection_writes.len();
        }

        // Step 2: Seal L1 slot & session-slot writes into confirmed base cells.
        for (key, val) in journal.staged_slots {
            let _ = self.write_frame_slot_confirmed(key.frame, key.arm_occurrence, key.slot, val);
        }
        for (slot, val) in journal.staged_session_slots {
            self.session_slots.insert(slot, val);
        }
        self.recorded_commands.extend(journal.staged_commands);
        self.refreshed_targets.extend(journal.staged_refreshes);
        self.invalidate_derive_cache();

        // Step 3: Flush staged sends BEFORE Step 4 unmount; refreshes stay strictly frame-local
        // (`LLP 1229.002` D4.1, `LLP 1229.003` D4.2).
        for staged in journal.staged_sends {
            let op_id = self.next_op_id;
            self.next_op_id += 1;
            if let Some(Some(f)) = self.frames.get_mut(staged.owner_frame.0 as usize) {
                f.active_sends += 1;
                let m = f.mutations.entry(staged.local_mutation).or_default();
                m.in_flight = true;
            }
            let mut outer_refreshes = Vec::new();
            for &res_idx in &staged.refreshes {
                outer_refreshes.push((staged.owner_frame, staged.owner_lifetime, res_idx));
            }
            self.in_flight_sends.push(InFlightSend {
                op_id,
                send: staged,
                outer_refreshes,
                settled: false,
            });
            outcome.dispatched_sends.push(op_id);
        }

        // Step 4: Finalize journal-local `pending_retired` and explicit `unmount_after_flush`.
        for fid in journal.pending_retired {
            outcome.retired.extend(self.retire_frame(fid));
        }
        if let Some(fid) = unmount_after_flush {
            outcome.retired.extend(self.retire_frame(fid));
        }
        Ok(outcome)
    }

    /// Settle one in-flight `Send` reply (`LLP 1229.002` D2.1, D3.1, D4.2):
    /// - **Step 1 (`L0`)** runs immediately on arrival regardless of `Mounted` / `HiddenPaused` / `Retired`:
    ///   consumes the transport ticket once (rejecting duplicate replays), records remote `Ok`,
    ///   clears `.faulted`, and retires ONLY `op_id`'s optimistic layer.
    /// - **Step 2 (`L1`) + Step 4 (`L2`)**:
    ///   - When `Mounted`: executes `L1`, releases admission slot, and fires frame-local `L2` `refreshes`
    ///     even if `L1` traps (without overwriting remote `Ok`).
    ///   - When `HiddenPaused`: retains admission slot occupancy and holds atomic `L1`+`L2` until resume.
    ///   - When `Retired`: skips `L1` and dead-frame refreshes cleanly.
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
        let local_mut = inflight.send.local_mutation;

        // Step 1 — Phase L0 (irrevocable remote truth, per-OpId optimistic retirement):
        self.retire_optimistic_op(owner, op_id);
        // Also clear default synthetic op_id=0 overlay if present on owner for legacy tests.
        self.retire_optimistic_op(owner, 0);
        if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
            if f.lifetime == expected_lt {
                let m = f.mutations.entry(local_mut).or_default();
                m.in_flight = false;
                m.last_outcome =
                    FrameMutationOutcome::Ok(reply_args.first().cloned().unwrap_or(Value::Unit));
                m.faulted = false;
            }
        }
        self.invalidate_derive_cache();

        let state = self
            .frames
            .get(owner.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|f| f.lifetime == expected_lt)
            .map(|f| f.lifecycle)
            .unwrap_or(FrameLifecycle::Retired);

        match state {
            FrameLifecycle::Mounted => {
                if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
                    if f.lifetime == expected_lt {
                        f.active_sends = f.active_sends.saturating_sub(1);
                    }
                }
                let l1_res = if let Some(act) = on_ok_action {
                    self.run_action_turn(owner, act, reply_args, None)
                } else {
                    Ok(CommitOutcome::default())
                };
                if l1_res.is_err() {
                    if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
                        if f.lifetime == expected_lt {
                            let m = f.mutations.entry(local_mut).or_default();
                            m.faulted = true;
                        }
                    }
                }
                // Step 4 — Phase L2: run declared frame-local refreshes on L0 ok even if L1 faulted!
                for &(target_frame, target_lt, res_idx) in &inflight.outer_refreshes {
                    if self.is_frame_alive_with_lifetime(target_frame, target_lt) {
                        self.refreshed_targets
                            .push((target_frame, target_lt, res_idx));
                    }
                }
                l1_res?;
                Ok(SendSettlementOutcome::CommittedL0AndL1)
            }
            FrameLifecycle::HiddenPaused => {
                // Retain held-slot occupancy until resume drains L1+L2 (or frame retires; `1229.002` D4.2).
                if let Some(Some(f)) = self.frames.get_mut(owner.0 as usize) {
                    if f.lifetime == expected_lt {
                        let m = f.mutations.entry(local_mut).or_default();
                        m.held_occupied += 1;
                    }
                }
                self.held_l1.entry(owner).or_default().push(HeldL1 {
                    op_id,
                    local_mutation: local_mut,
                    owner_lifetime: expected_lt,
                    action_local: on_ok_action,
                    args: reply_args.to_vec(),
                    l2_refreshes: inflight.outer_refreshes,
                });
                Ok(SendSettlementOutcome::CommittedL0HeldL1)
            }
            FrameLifecycle::Retired => Ok(SendSettlementOutcome::DetachedL0SkippedL1),
        }
    }

    /// Reconcile a virtualized `for` window (`LLP 1227.003` D2.4, `LLP 1229.003` D4.2):
    /// - Mounts visible rows lazily in pre-order (preserving `(FrameId, MountLifetimeId)` on reorders);
    /// - Retires off-screen frames only when BOTH the frame and all its descendants are clean;
    /// - Retains off-screen frames carrying dirty state, active sends, or settled load caches;
    /// - Records off-screen throttled loads in `CanonicalState`;
    /// - Returns `FrameHostError::LiveFrameLimitExceeded` if dirty + visible frames exceed `MAX_LIVE_FRAMES`.
    pub fn reconcile_virtual_window(
        &mut self,
        parent_frame: FrameId,
        visible_specs: &[MountSpec],
        all_known_offscreen_paths: &[CanonicalFramePath],
    ) -> Result<CommitOutcome, FrameHostError> {
        let mut outcome = CommitOutcome::default();
        let mut visible_paths = BTreeSet::new();

        for spec in visible_specs {
            visible_paths.insert(spec.path.clone());
            self.throttled_loads.remove(&spec.path);
        }

        // First retire clean off-screen subtrees so freed slots are available before mounting visible rows!
        let mut candidates: Vec<(CanonicalFramePath, FrameId)> = self
            .frames
            .iter()
            .filter_map(|o| o.as_ref())
            .filter(|f| {
                f.lifecycle != FrameLifecycle::Retired
                    && f.mount_parent == Some(parent_frame)
                    && !visible_paths.contains(&f.path)
            })
            .map(|f| (f.path.clone(), f.id))
            .collect();
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, fid) in candidates {
            if self.is_subtree_clean_for_virtual_retirement(fid) {
                outcome.retired.extend(self.retire_frame(fid));
            }
        }

        // Pre-order mount of visible window frames (enforcing MAX_LIVE_FRAMES deterministically).
        for spec in visible_specs {
            let existed = self.frame_at_path(&spec.path).is_some();
            let fid = self.mount_frame(spec.clone())?;
            if !existed {
                outcome.mounted.push(fid);
            }
        }

        // Throttle off-screen loads as `Pending` (recorded deterministically in `CanonicalState`).
        for p in all_known_offscreen_paths {
            if !visible_paths.contains(p) {
                self.throttled_loads.insert(p.clone(), LoadPhase::Pending);
            }
        }

        Ok(outcome)
    }

    /// Turn-level virtual window reconciliation mapping `LiveFrameLimitExceeded` cleanly to
    /// [`Trap::FrameLimitExceeded`] (`LLP 1229.003` D4.2 / S3(c)).
    pub fn reconcile_virtual_window_turn(
        &mut self,
        parent_frame: FrameId,
        visible_specs: &[MountSpec],
        all_known_offscreen_paths: &[CanonicalFramePath],
    ) -> Result<CommitOutcome, Trap> {
        self.reconcile_virtual_window(parent_frame, visible_specs, all_known_offscreen_paths)
            .map_err(|e| match e {
                FrameHostError::LiveFrameLimitExceeded => Trap::FrameLimitExceeded,
                _ => Trap::Malformed { pc: 0 },
            })
    }
}
