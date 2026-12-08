//! Demand-graph-backed per-frame storage, reactive `ContextEnv` cells,
//! structural `CanonicalFramePath` interning, and deterministic `CanonicalState`
//! snapshots (`LLP 1227.003` D2.2–D2.3 / D3.5).

use super::FrameArena;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use exact_core_frames_api::{
    ArmOccurrence, CanonicalFramePath, DefId, FrameHostError, FrameId, FrameLifecycle,
    MountLifetimeId, ReadDomain, ScopeId,
};
use exact_plan::Value;

/// Demand-graph cell handle holding one reactive `with` context provider value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContextCellId(pub u32);

/// Reactive context provider cell graph (`LLP 1227.003` D3.5).
///
/// Descendant frames resolve each `contexts_read` ONCE at mount to a
/// [`ContextCellId`] and read it in `O(1)`. Updating the provider cell
/// immediately invalidates subscribed descendant readers through clean memoized
/// wrapper frames without walking `mount_parent` at read time.
#[derive(Debug, Default)]
pub(crate) struct ContextGraph {
    cells: Vec<ContextCell>,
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
        self.cells.push(ContextCell {
            value,
            version: 1,
            subscribers: Vec::new(),
        });
        id
    }

    pub(crate) fn subscribe(&mut self, id: ContextCellId, frame: FrameId) {
        if let Some(cell) = self.cells.get_mut(id.0 as usize) {
            if !cell.subscribers.contains(&frame) {
                cell.subscribers.push(frame);
            }
        }
    }

    pub(crate) fn read(&self, id: ContextCellId) -> Option<&Value> {
        self.cells.get(id.0 as usize).map(|c| &c.value)
    }

    pub(crate) fn write(&mut self, id: ContextCellId, value: Value) -> Vec<FrameId> {
        let Some(cell) = self.cells.get_mut(id.0 as usize) else {
            return Vec::new();
        };
        cell.value = value;
        cell.version += 1;
        cell.subscribers.clone()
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
    /// Lazy optimistic slot overlay: `None` unless this frame has an active optimistic layer (`0 B`).
    pub(crate) optimistic_slots: Option<BTreeMap<(ArmOccurrence, u32), Value>>,
    /// Reactive `with` contexts provided by this frame (`context_id -> ContextCellId`).
    pub(crate) provided_contexts: BTreeMap<u16, ContextCellId>,
    /// Reactive `with` contexts resolved ONCE at mount along `mount_parent` (`context_id -> ContextCellId`).
    pub(crate) resolved_contexts: BTreeMap<u16, ContextCellId>,
    /// Memoized context version marker incremented when any subscribed context cell mutates.
    pub(crate) context_dirty_version: u64,
    /// Projected slot parameter scopes created when entering a `SlotFill`.
    pub(crate) slot_param_scopes: BTreeMap<ScopeId, Vec<Value>>,
    /// Count of active in-flight sends owned by this frame (keeps virtualized frame alive on scroll).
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
            optimistic_slots: None,
            provided_contexts: BTreeMap::new(),
            resolved_contexts: BTreeMap::new(),
            context_dirty_version: 0,
            slot_param_scopes: BTreeMap::new(),
            active_sends: 0,
        }
    }

    /// Whether this frame holds clean default state and zero active sends (safe to retire off-screen).
    pub(crate) fn is_clean_for_virtual_retirement(&self) -> bool {
        self.active_sends == 0
            && self.optimistic_slots.is_none()
            && self.slots == self.initial_slots
    }
}

/// One frame's history-independent canonical state record (`LLP 1227.003` D2.2).
/// Never exposes allocation-order `FrameId`, `MountLifetimeId`, or throttled loads.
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
}

/// Whole-arena history-independent canonical state ordered strictly by
/// [`CanonicalFramePath`] (`LLP 1227.003` D2.2).
#[derive(Debug, Clone, PartialEq)]
pub struct CanonicalState {
    /// Sorted live frames (never including retired frames or off-screen throttled load phases).
    pub frames: Vec<CanonicalFrameSnapshot>,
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
            if let Some(opt) = f.optimistic_slots.as_ref().and_then(|m| m.get(&key)) {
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
        Ok(())
    }

    /// Attach an active optimistic slot overlay value on `frame` (lazy allocation; `0 B` when unused).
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
        f.optimistic_slots
            .get_or_insert_with(BTreeMap::new)
            .insert((arm, local_slot), value);
        Ok(())
    }

    /// Retire all optimistic overlays on `frame` (freeing the lazy map back to `None`).
    pub fn clear_optimistic_overlays(&mut self, frame: FrameId) {
        if let Some(Some(f)) = self.frames.get_mut(frame.0 as usize) {
            f.optimistic_slots = None;
            if let Some(c) = f.caller.as_mut() {
                c.optimistic_props = None;
            }
        }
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
        Ok(cell)
    }

    /// Update a provided `with` context cell and invalidate all subscribed descendant frames
    /// directly through the demand graph (even across clean memoized wrapper frames!).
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
        for &sub in &subscribers {
            if let Some(Some(sf)) = self.frames.get_mut(sub.0 as usize) {
                sf.context_dirty_version += 1;
            }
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

    /// Produce a history-independent [`CanonicalState`] sorted strictly by [`CanonicalFramePath`].
    pub fn canonical_state(&self) -> CanonicalState {
        let mut frames: Vec<CanonicalFrameSnapshot> = self
            .frames
            .iter()
            .filter_map(|opt| opt.as_ref())
            .filter(|f| f.lifecycle != FrameLifecycle::Retired)
            .map(|f| CanonicalFrameSnapshot {
                path: f.path.clone(),
                def: f.def,
                lifecycle: f.lifecycle,
                slots: f.slots.iter().map(|(&k, v)| (k, v.clone())).collect(),
            })
            .collect();
        frames.sort_by(|a, b| a.path.cmp(&b.path));
        CanonicalState { frames }
    }
}
