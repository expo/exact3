//! Demand-graph-backed per-frame storage, per-`OpId` ordered optimistic layers,
//! reactive `ContextEnv` cells, frame-owned async slots, structural
//! `CanonicalFramePath` interning, and deterministic `CanonicalState` snapshots
//! (`LLP 1227.003` D2.2–D2.3 / D3.5, `LLP 1229.002` D1/D3, `LLP 1229.003` D4.2).

use super::turn::LoadPhase;
use super::FrameArena;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use exact_core_frames_api::{
    ArmOccurrence, CanonicalFramePath, DefId, FrameHostError, FrameId, FrameLifecycle,
    MountLifetimeId, ReadDomain, ScopeId,
};
use exact_plan::Value;

/// Demand-graph cell handle holding one reactive `with` context provider value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContextCellId(pub u32);

/// Reactive context provider cell graph (`LLP 1227.003` D3.5, `LLP 1229.003` D4.2).
///
/// Descendant frames resolve each `contexts_read` ONCE at mount to a
/// [`ContextCellId`] and read it in `O(1)`. Updating the provider cell skips
/// no-op writes (`P1`), invalidates subscribed descendants directly, and
/// reclaims subscriptions/cells on frame retirement.
#[derive(Debug, Default)]
pub(crate) struct ContextGraph {
    cells: Vec<Option<ContextCell>>,
}

#[derive(Debug, Clone)]
struct ContextCell {
    value: Value,
    version: u64,
    subscribers: Vec<FrameId>,
}

impl ContextGraph {
    pub(crate) fn allocate(&mut self, value: Value) -> ContextCellId {
        let id = ContextCellId(self.cells.len() as u32);
        self.cells.push(Some(ContextCell {
            value,
            version: 1,
            subscribers: Vec::new(),
        }));
        id
    }

    pub(crate) fn subscribe(&mut self, id: ContextCellId, frame: FrameId) {
        if let Some(Some(cell)) = self.cells.get_mut(id.0 as usize) {
            if !cell.subscribers.contains(&frame) {
                cell.subscribers.push(frame);
            }
        }
    }

    pub(crate) fn unsubscribe(&mut self, id: ContextCellId, frame: FrameId) {
        if let Some(Some(cell)) = self.cells.get_mut(id.0 as usize) {
            cell.subscribers.retain(|&f| f != frame);
        }
    }

    pub(crate) fn reclaim_cell(&mut self, id: ContextCellId) {
        if let Some(slot) = self.cells.get_mut(id.0 as usize) {
            *slot = None;
        }
    }

    pub(crate) fn read(&self, id: ContextCellId) -> Option<&Value> {
        self.cells
            .get(id.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|c| &c.value)
    }

    /// Update `id` to `value`, returning invalidated subscribers.
    /// No-op writes (`cell.value == value`) return empty without bumping version (`P1`).
    pub(crate) fn write(&mut self, id: ContextCellId, value: Value) -> Vec<FrameId> {
        let Some(Some(cell)) = self.cells.get_mut(id.0 as usize) else {
            return Vec::new();
        };
        if cell.value == value {
            return Vec::new();
        }
        cell.value = value;
        cell.version += 1;
        cell.subscribers.clone()
    }
}

/// One active `optimistic:` layer entry keyed by global `OpId` (`LLP 1229.002` D3.1).
#[derive(Debug, Clone, PartialEq)]
pub struct OptimisticOp {
    /// Global monotonically increasing send/operation identifier.
    pub op_id: u64,
    /// Owning frame-local mutation index.
    pub send_id: u32,
    /// Slot patches applied by this optimistic layer in ascending `op_id` order.
    pub patches: BTreeMap<(ArmOccurrence, u32), Value>,
}

/// 6-way mutually exclusive `load` transport phase (`LLP 1229.002` D1.1).
#[derive(Debug, Clone, PartialEq)]
pub enum FrameLoadPhase {
    Idle,
    Pending,
    Fresh,
    Failed(Value),
}

/// Frame-owned `load` resource state (`LLP 1229.002` D1.1, D4.2).
#[derive(Debug, Clone, PartialEq)]
pub struct FrameResourceState {
    pub phase: FrameLoadPhase,
    pub current: Option<Value>,
    pub faulted: bool,
    pub request_gen: u64,
    /// Deferred re-keyed args retained while a `HiddenPaused` held `L1` slot is occupied.
    pub deferred_args: Option<Vec<Value>>,
    /// Whether this load's reserved `HiddenPaused` held `L1` slot is currently occupied.
    pub held_l1_occupied: bool,
}

impl Default for FrameResourceState {
    fn default() -> Self {
        Self {
            phase: FrameLoadPhase::Pending,
            current: None,
            faulted: false,
            request_gen: 0,
            deferred_args: None,
            held_l1_occupied: false,
        }
    }
}

impl FrameResourceState {
    /// Whether `current` holds data (`load.current` is `Some`).
    pub fn has_current(&self) -> bool {
        self.current.is_some()
    }
    /// `.loading` (`phase == Pending`).
    pub fn is_loading(&self) -> bool {
        matches!(self.phase, FrameLoadPhase::Pending)
    }
    /// `.idle` (`(Idle, None)`).
    pub fn is_idle(&self) -> bool {
        matches!(self.phase, FrameLoadPhase::Idle) && self.current.is_none()
    }
    /// `.pending` (`(Pending, None)`).
    pub fn is_pending(&self) -> bool {
        matches!(self.phase, FrameLoadPhase::Pending) && self.current.is_none()
    }
    /// `.refreshing` (`(Pending, Some(_))`).
    pub fn is_refreshing(&self) -> bool {
        matches!(self.phase, FrameLoadPhase::Pending) && self.current.is_some()
    }
    /// `.fresh` (`(Fresh, Some(_))`).
    pub fn is_fresh(&self) -> bool {
        matches!(self.phase, FrameLoadPhase::Fresh) && self.current.is_some()
    }
    /// `.failed` (`(Failed(_), None)`).
    pub fn is_failed(&self) -> bool {
        matches!(self.phase, FrameLoadPhase::Failed(_)) && self.current.is_none()
    }
    /// `.stale` (`(Failed(_), Some(_))`).
    pub fn is_stale(&self) -> bool {
        matches!(self.phase, FrameLoadPhase::Failed(_)) && self.current.is_some()
    }
    /// `.err` (`Option<E>`).
    pub fn err(&self) -> Option<&Value> {
        match &self.phase {
            FrameLoadPhase::Failed(e) => Some(e),
            _ => None,
        }
    }
    /// Transition a gated `load` whose `when` turned `false` to `(Idle, None)` (`1229.002` D1.1).
    pub fn reset_when_false(&mut self) {
        self.request_gen = self.request_gen.wrapping_add(1);
        self.current = None;
        self.deferred_args = None;
        self.phase = FrameLoadPhase::Idle;
    }
}

/// Last completed transport outcome on a frame-owned `send` slot (`LLP 1229.002` D1.2).
#[derive(Debug, Clone, PartialEq)]
pub enum FrameMutationOutcome {
    None,
    Ok(Value),
    Failed(Value),
}

/// Two-axis frame-owned `send` mutation state (`LLP 1229.002` D1.2, D4.2).
#[derive(Debug, Clone, PartialEq)]
pub struct FrameMutationState {
    pub in_flight: bool,
    pub held_occupied: usize,
    pub waiting_len: usize,
    pub cap: usize,
    pub last_outcome: FrameMutationOutcome,
    pub faulted: bool,
}

impl Default for FrameMutationState {
    fn default() -> Self {
        Self {
            in_flight: false,
            held_occupied: 0,
            waiting_len: 0,
            cap: 0,
            last_outcome: FrameMutationOutcome::None,
            faulted: false,
        }
    }
}

impl FrameMutationState {
    /// Active transport axis: in flight, waiting, or occupying a `HiddenPaused` held slot.
    pub fn is_pending(&self) -> bool {
        self.in_flight || self.waiting_len > 0 || self.held_occupied > 0
    }
    /// Capacity check including held-slot occupancy (`LLP 1229.002` D1.2, D4.2).
    pub fn is_at_capacity(&self) -> bool {
        if self.cap == 0 {
            self.in_flight || self.held_occupied > 0
        } else {
            self.waiting_len + self.held_occupied >= self.cap + usize::from(!self.in_flight)
        }
    }
    /// Last completed outcome was remote `Ok` (independent of `.pending`).
    pub fn is_ok(&self) -> bool {
        matches!(self.last_outcome, FrameMutationOutcome::Ok(_))
    }
    /// Last completed outcome was remote `Failed` (mutually exclusive with `.ok`).
    pub fn is_failed(&self) -> bool {
        matches!(self.last_outcome, FrameMutationOutcome::Failed(_))
    }
    /// Last failure payload if `Failed(e)`.
    pub fn failure(&self) -> Option<&Value> {
        match &self.last_outcome {
            FrameMutationOutcome::Failed(e) => Some(e),
            _ => None,
        }
    }
}

/// Caller lexical binding attached to a mounted child frame (`LLP 1227.003` D3.1–D3.2).
/// Strictly separated from visual `mount_parent`.
#[derive(Debug, Clone)]
pub(crate) struct CallerBinding {
    pub(crate) caller_frame: FrameId,
    pub(crate) caller_def: DefId,
    pub(crate) use_local_idx: u32,
    pub(crate) captured_locals: Vec<Value>,
    pub(crate) confirmed_props: Vec<Value>,
    /// Lazy optimistic prop overlay: `None` unless an ancestor holds an active optimistic layer (`0 B`).
    pub(crate) optimistic_props: Option<BTreeMap<u32, Value>>,
}

/// Runtime state of one mounted component frame inside [`FrameArena`].
#[derive(Debug, Clone)]
pub(crate) struct MountedFrame {
    pub(crate) id: FrameId,
    pub(crate) def: DefId,
    pub(crate) lifetime: MountLifetimeId,
    pub(crate) lifecycle: FrameLifecycle,
    pub(crate) mount_depth: usize,
    pub(crate) path: CanonicalFramePath,
    /// Visual hierarchy parent (governs unmount cascade, `HiddenPaused`, and `ContextEnv`).
    pub(crate) mount_parent: Option<FrameId>,
    /// Lexical caller binding (governs props, `captured_locals`, and event forwarding).
    pub(crate) caller: Option<CallerBinding>,
    /// Confirmed base state cells keyed by `(ArmOccurrence, local_slot)`.
    pub(crate) slots: BTreeMap<(ArmOccurrence, u32), Value>,
    /// Initial default snapshot used to detect whether a virtualized frame is still clean.
    pub(crate) initial_slots: BTreeMap<(ArmOccurrence, u32), Value>,
    /// Ordered per-`OpId` optimistic patch stack sorted ascending by `op_id` (`0 B` when empty; `LLP 1229.002` D3.1).
    pub(crate) optimistic_ops: Vec<OptimisticOp>,
    /// Reactive `with` contexts provided by this frame (`context_id -> ContextCellId`).
    pub(crate) provided_contexts: BTreeMap<u16, ContextCellId>,
    /// Reactive `with` contexts resolved ONCE at mount along `mount_parent` (`context_id -> ContextCellId`).
    pub(crate) resolved_contexts: BTreeMap<u16, ContextCellId>,
    /// Memoized context version marker incremented when any subscribed context cell mutates.
    pub(crate) context_dirty_version: u64,
    /// Projected slot parameter scopes created when entering a `SlotFill`.
    pub(crate) slot_param_scopes: BTreeMap<ScopeId, Vec<Value>>,
    /// Captured `for` row indices for `Opcode::LoadIndex`.
    pub(crate) captured_indices: Vec<i64>,
    /// Captured `if let` bound values for `Opcode::LoadBound`.
    pub(crate) captured_bounds: Vec<Value>,
    /// Frame-owned `load` resource states keyed by def-local resource index.
    pub(crate) resources: BTreeMap<u32, FrameResourceState>,
    /// Frame-owned `send` mutation states keyed by def-local mutation index.
    pub(crate) mutations: BTreeMap<u32, FrameMutationState>,
    /// Per-mutation waiting send queues (`latest` / `queue(cap=N[, key=k])`, `LLP 1229.002` D1.2).
    pub(crate) send_queues:
        BTreeMap<u32, alloc::collections::VecDeque<super::async_work::QueuedSend>>,
    /// Dependent sends fenced behind an unconfirmed optimistic-only producer `OpId` (`LLP 1229.002` D3.2).
    pub(crate) fenced_sends: Vec<super::async_work::QueuedSend>,
    /// Count of active in-flight or held sends owned by this frame (keeps virtualized frame alive on scroll).
    pub(crate) active_sends: u32,
}

impl MountedFrame {
    pub(crate) fn new_root() -> Self {
        Self {
            id: FrameId::ROOT,
            def: DefId::ROOT,
            lifetime: MountLifetimeId(0),
            lifecycle: FrameLifecycle::Mounted,
            mount_depth: 0,
            path: CanonicalFramePath::root(),
            mount_parent: None,
            caller: None,
            slots: BTreeMap::new(),
            initial_slots: BTreeMap::new(),
            optimistic_ops: Vec::new(),
            provided_contexts: BTreeMap::new(),
            resolved_contexts: BTreeMap::new(),
            context_dirty_version: 0,
            slot_param_scopes: BTreeMap::new(),
            captured_indices: Vec::new(),
            captured_bounds: Vec::new(),
            resources: BTreeMap::new(),
            mutations: BTreeMap::new(),
            send_queues: BTreeMap::new(),
            fenced_sends: Vec::new(),
            active_sends: 0,
        }
    }

    /// Fold all active `optimistic_ops` in ascending global `OpId` order for `key`.
    pub(crate) fn folded_optimistic_slot(&self, key: &(ArmOccurrence, u32)) -> Option<&Value> {
        self.optimistic_ops
            .iter()
            .rev()
            .find_map(|op| op.patches.get(key))
    }

    /// Whether this frame holds clean default state and zero active sends/settled load caches (safe to retire off-screen).
    pub(crate) fn is_clean_for_virtual_retirement(&self) -> bool {
        self.active_sends == 0
            && self.optimistic_ops.is_empty()
            && self.slots == self.initial_slots
            && !self.resources.values().any(|r| r.current.is_some())
    }
}

/// One frame's history-independent canonical state record (`LLP 1227.003` D2.2, `LLP 1229.003` D4.2).
/// Never exposes allocation-order `FrameId`, `MountLifetimeId`, or raw `OpId`.
#[derive(Debug, Clone, PartialEq)]
pub struct CanonicalFrameSnapshot {
    /// Structural identity path from root.
    pub path: CanonicalFramePath,
    /// Owning definition id.
    pub def: DefId,
    /// Lifecycle phase (`Mounted` or `HiddenPaused`).
    pub lifecycle: FrameLifecycle,
    /// Confirmed base slots in deterministic `(arm_occurrence, local_slot)` order.
    pub slots: Vec<((ArmOccurrence, u32), Value)>,
    /// Provided reactive context values keyed by context ordinal.
    pub provided_contexts: Vec<(u16, Value)>,
    /// Normalized in-flight pending sends owned by this frame (`(local_mutation, source_name, args)`).
    pub pending_sends: Vec<(u32, String, Vec<Value>)>,
    /// Number of held `HiddenPaused` L1+L2 continuations awaiting resume.
    pub held_l1_count: usize,
}

/// Whole-arena history-independent canonical state ordered strictly by
/// [`CanonicalFramePath`] (`LLP 1227.003` D2.2, `LLP 1229.003` D4.2).
#[derive(Debug, Clone, PartialEq)]
pub struct CanonicalState {
    /// Sorted live frames (never including retired frames).
    pub frames: Vec<CanonicalFrameSnapshot>,
    /// Shared session slots sorted by ordinal.
    pub session_slots: Vec<(u32, Value)>,
    /// Throttled off-screen load phases sorted by canonical path (`P16`).
    pub throttled_loads: Vec<(CanonicalFramePath, LoadPhase)>,
}

impl FrameArena {
    pub(crate) fn read_frame_slot(
        &self,
        frame: FrameId,
        arm: ArmOccurrence,
        local_slot: u32,
        domain: ReadDomain,
    ) -> Result<Value, FrameHostError> {
        let f = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        let key = (arm, local_slot);
        if domain == ReadDomain::Optimistic {
            if let Some(opt) = f.folded_optimistic_slot(&key) {
                return Ok(opt.clone());
            }
        }
        f.slots
            .get(&key)
            .cloned()
            .ok_or(FrameHostError::SlotOutOfRange {
                def: f.def,
                slot: local_slot,
            })
    }

    pub(crate) fn write_frame_slot_confirmed(
        &mut self,
        frame: FrameId,
        arm: ArmOccurrence,
        local_slot: u32,
        value: Value,
    ) -> Result<(), FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        let s = self
            .slices
            .get(f.def.0 as usize)
            .ok_or(FrameHostError::InvalidDef(f.def))?;
        if (local_slot as usize) >= exact_plan::pic::DefSlices::len(s.slots) {
            return Err(FrameHostError::SlotOutOfRange {
                def: f.def,
                slot: local_slot,
            });
        }
        f.slots.insert((arm, local_slot), value);
        self.derive_cache.clear();
        Ok(())
    }

    /// Push or replace an active per-`OpId` optimistic patch layer on `frame`, maintaining
    /// ascending global `OpId` fold order (`LLP 1229.002` D3.1).
    pub fn push_optimistic_op(
        &mut self,
        frame: FrameId,
        op_id: u64,
        send_id: u32,
        patches: BTreeMap<(ArmOccurrence, u32), Value>,
    ) -> Result<(), FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        f.optimistic_ops.retain(|op| op.op_id != op_id);
        let pos = f
            .optimistic_ops
            .partition_point(|existing| existing.op_id < op_id);
        f.optimistic_ops.insert(
            pos,
            OptimisticOp {
                op_id,
                send_id,
                patches,
            },
        );
        self.derive_cache.clear();
        Ok(())
    }

    /// Push an `Unproved` optimistic patch layer guarded by a fold-time refinement check
    /// (`LLP 1229.002` D3.2). If `check` returns `false`, drops ONLY this offending layer
    /// without crashing or aborting confirmed state and records a development diagnostic.
    pub fn push_optimistic_op_checked(
        &mut self,
        frame: FrameId,
        op_id: u64,
        send_id: u32,
        patches: BTreeMap<(ArmOccurrence, u32), Value>,
        check: impl FnOnce(&BTreeMap<(ArmOccurrence, u32), Value>) -> bool,
    ) -> Result<bool, FrameHostError> {
        let valid = check(&patches);
        if !valid {
            self.optimistic_refinement_diagnostics.push(format!(
                "dropped unproved optimistic layer op_id={op_id} send_id={send_id} on frame={} after fold-time refinement violation",
                frame.0
            ));
            return Ok(false);
        }
        self.push_optimistic_op(frame, op_id, send_id, patches)?;
        Ok(true)
    }

    /// Retire ONLY `op_id`'s optimistic patch layer on `frame`, preserving all surviving
    /// active optimistic layers (`LLP 1229.002` D3.1).
    pub fn retire_optimistic_op(&mut self, frame: FrameId, op_id: u64) {
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            let before = f.optimistic_ops.len();
            f.optimistic_ops.retain(|op| op.op_id != op_id);
            if f.optimistic_ops.len() != before {
                self.derive_cache.clear();
            }
        }
    }

    /// Attach an active optimistic slot overlay value on `frame` under default `op_id = 0`
    /// (lazy allocation; `0 B` when unused).
    pub fn set_optimistic_slot(
        &mut self,
        frame: FrameId,
        arm: ArmOccurrence,
        local_slot: u32,
        value: Value,
    ) -> Result<(), FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        if let Some(entry) = f.optimistic_ops.iter_mut().find(|op| op.op_id == 0) {
            entry.patches.insert((arm, local_slot), value);
        } else {
            let mut patches = BTreeMap::new();
            patches.insert((arm, local_slot), value);
            f.optimistic_ops.insert(
                0,
                OptimisticOp {
                    op_id: 0,
                    send_id: 0,
                    patches,
                },
            );
        }
        self.derive_cache.clear();
        Ok(())
    }

    /// Retire all optimistic overlays on `frame` (freeing active layers back to `0 B`).
    pub fn clear_optimistic_overlays(&mut self, frame: FrameId) {
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            f.optimistic_ops.clear();
            if let Some(c) = f.caller.as_mut() {
                c.optimistic_props = None;
            }
            self.derive_cache.clear();
        }
    }

    /// Read or update a frame-owned `load` resource state.
    pub fn set_frame_resource_state(
        &mut self,
        frame: FrameId,
        local_resource: u32,
        state: FrameResourceState,
    ) -> Result<(), FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        f.resources.insert(local_resource, state);
        self.derive_cache.clear();
        Ok(())
    }

    /// Inspect a frame-owned `load` resource state.
    pub fn frame_resource_state(
        &self,
        frame: FrameId,
        local_resource: u32,
    ) -> Option<&FrameResourceState> {
        self.frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .and_then(|f| f.resources.get(&local_resource))
    }

    /// Update a frame-owned `send` mutation state.
    pub fn set_frame_mutation_state(
        &mut self,
        frame: FrameId,
        local_mutation: u32,
        state: FrameMutationState,
    ) -> Result<(), FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        f.mutations.insert(local_mutation, state);
        self.derive_cache.clear();
        Ok(())
    }

    /// Inspect a frame-owned `send` mutation state.
    pub fn frame_mutation_state(
        &self,
        frame: FrameId,
        local_mutation: u32,
    ) -> Option<&FrameMutationState> {
        self.frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .and_then(|f| f.mutations.get(&local_mutation))
    }

    /// Provide a reactive `with` context cell on `frame` for `context_id`.
    pub fn provide_context(
        &mut self,
        frame: FrameId,
        context_id: u16,
        value: Value,
    ) -> Result<ContextCellId, FrameHostError> {
        let cell = self.contexts.allocate(value);
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        f.provided_contexts.insert(context_id, cell);
        self.derive_cache.clear();
        Ok(cell)
    }

    /// Update a provided `with` context cell and invalidate all subscribed descendant frames
    /// directly through the demand graph (skipping no-op writes under `P1`).
    pub fn update_context(
        &mut self,
        frame: FrameId,
        context_id: u16,
        value: Value,
    ) -> Result<Vec<FrameId>, FrameHostError> {
        let cell = self
            .frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .and_then(|f| f.provided_contexts.get(&context_id).copied())
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        let subscribers = self.contexts.write(cell, value);
        if !subscribers.is_empty() {
            for &sub in &subscribers {
                if let Some(Some(sf)) = self.frames.get_mut(sub.0 as usize) {
                    sf.context_dirty_version += 1;
                }
            }
            self.derive_cache.clear();
        }
        Ok(subscribers)
    }

    /// Return the reactive invalidation counter of `frame`'s subscribed `ContextEnv` cells.
    pub fn frame_context_version(&self, frame: FrameId) -> u64 {
        self.frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map_or(0, |f| f.context_dirty_version)
    }

    /// Resolve a `context_id` ONCE at mount by walking `mount_parent` to the nearest
    /// matching provider cell (respecting inner shadowing).
    pub(crate) fn resolve_context_cell_along_mount_parent(
        &self,
        start_parent: Option<FrameId>,
        context_id: u16,
    ) -> Option<ContextCellId> {
        let mut cursor = start_parent;
        while let Some(fid) = cursor {
            let f = self.frames.get(fid.0 as usize)?.as_ref()?;
            if let Some(&cell) = f.provided_contexts.get(&context_id) {
                return Some(cell);
            }
            cursor = f.mount_parent;
        }
        None
    }

    /// Produce a history-independent [`CanonicalState`] sorted strictly by [`CanonicalFramePath`]
    /// including normalized pending/held work, contexts, session slots, and throttled loads (`P16`).
    pub fn canonical_state(&self) -> CanonicalState {
        let mut frames: Vec<CanonicalFrameSnapshot> = self
            .frames
            .iter()
            .filter_map(|opt| opt.as_ref())
            .filter(|f| f.lifecycle != FrameLifecycle::Retired)
            .map(|f| {
                let provided_contexts = f
                    .provided_contexts
                    .iter()
                    .filter_map(|(&cid, &cell)| self.contexts.read(cell).map(|v| (cid, v.clone())))
                    .collect();
                let mut pending_sends: Vec<(u32, String, Vec<Value>)> = self
                    .in_flight_sends
                    .iter()
                    .filter(|s| {
                        !s.settled
                            && s.send.owner_frame == f.id
                            && s.send.owner_lifetime == f.lifetime
                    })
                    .map(|s| {
                        (
                            s.send.local_mutation,
                            s.send.source_name.clone(),
                            s.send.args.clone(),
                        )
                    })
                    .collect();
                pending_sends.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                let held_l1_count = self.held_l1.get(&f.id).map_or(0, Vec::len);
                CanonicalFrameSnapshot {
                    path: f.path.clone(),
                    def: f.def,
                    lifecycle: f.lifecycle,
                    slots: f.slots.iter().map(|(&k, v)| (k, v.clone())).collect(),
                    provided_contexts,
                    pending_sends,
                    held_l1_count,
                }
            })
            .collect();
        frames.sort_by(|a, b| a.path.cmp(&b.path));
        let session_slots = self
            .session_slots
            .iter()
            .map(|(&k, v)| (k, v.clone()))
            .collect();
        let throttled_loads = self
            .throttled_loads
            .iter()
            .map(|(p, &phase)| (p.clone(), phase))
            .collect();
        CanonicalState {
            frames,
            session_slots,
            throttled_loads,
        }
    }
}
