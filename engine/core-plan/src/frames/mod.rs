//! PIC-native `FrameArena` executing compiled-once Format-7 `ComponentDef`s
//! through the single unified `exact_core_eval` kernel with zero `RowOwner`
//! indirection and zero bytecode relocation (`LLP 1228.002` D1–D2,
//! `LLP 1227.003` D2–D3, `LLP 1229.003` D3–D4).
//!
//! Never referenced by `RootOnlyHost` or `apps/hello_core` (`0` symbols linked
//! on root-only products, verified in P9 release symbol audit).

mod async_work;
mod eval;
mod store;
mod turn;

pub use async_work::{
    DetailedSendSettlement, LoadSettlementOutcome, QueuedSend, SendAdmission, SendQueueMode,
};

pub use exact_core_frames_api::{
    ArmOccurrence, CanonicalFramePath, ComponentHost, DefId, EmitOutcome, Env, FrameHostError,
    FrameId, FrameLifecycle, FrameSlotKey, FrameStep, MountLifetimeId, ReadDomain, RootOnlyHost,
    ScopeId, MAX_DEF_DEPTH, MAX_EMIT_DEPTH, MAX_LIVE_FRAMES, MAX_MOUNT_DEPTH,
};
pub use store::{
    CanonicalFrameSnapshot, CanonicalState, ContextCellId, FrameLoadPhase, FrameMutationOutcome,
    FrameMutationState, FrameResourceState, OptimisticOp,
};
pub use turn::{
    CommitOutcome, InFlightSend, LoadPhase, MountSpec, SendSettlementOutcome, StagedSend,
};

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use exact_core_eval::{Step, Trap};
use exact_plan::pic::{build_imports_index, DefSlices};
use exact_plan::{Code, EnvKey, ImportKind, Plan, PlanError, StrId, TypesId, Value};

/// Load-time O(1) resolved import arrays for one PIC definition (`LLP 1228.002` D1.2).
/// Replaces global `RowOwner` indirection completely.
#[derive(Debug, Clone, Default)]
pub struct ResolvedDefImports {
    pub strs: Vec<StrId>,
    pub data: Vec<u32>,
    pub types: Vec<TypesId>,
    pub defs: Vec<DefId>,
    pub collections: Vec<u32>,
    pub sources: Vec<u32>,
    pub fetches: Vec<u32>,
    pub routes: Vec<u32>,
    pub contexts: Vec<u16>,
    pub stacks: Vec<u32>,
    pub theme_tokens: Vec<u32>,
    pub icons: Vec<u32>,
    pub keyframes: Vec<u32>,
    pub session_slots: Vec<u32>,
}

impl ResolvedDefImports {
    fn from_plan(plan: &Plan) -> Result<Vec<Self>, PlanError> {
        if plan.pic_defs.is_empty() {
            return Ok(vec![Self::default()]);
        }
        let index = build_imports_index(plan)?;
        let mut out = Vec::with_capacity(plan.pic_defs.len());
        for (di, tbl) in index.iter().enumerate() {
            let mut r = Self::default();
            if di > 0 {
                for row in tbl.slice(plan, ImportKind::Str) {
                    r.strs.push(StrId(row.target));
                }
                for row in tbl.slice(plan, ImportKind::Data) {
                    r.data.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::Type) {
                    r.types.push(TypesId(row.target));
                }
                for row in tbl.slice(plan, ImportKind::Def) {
                    r.defs.push(DefId(row.target));
                }
                for row in tbl.slice(plan, ImportKind::Collection) {
                    r.collections.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::Source) {
                    r.sources.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::Fetch) {
                    r.fetches.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::Route) {
                    r.routes.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::Context) {
                    r.contexts.push(row.target as u16);
                }
                for row in tbl.slice(plan, ImportKind::Stack) {
                    r.stacks.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::ThemeToken) {
                    r.theme_tokens.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::Icon) {
                    r.icons.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::Keyframes) {
                    r.keyframes.push(row.target);
                }
                for row in tbl.slice(plan, ImportKind::SessionSlot) {
                    r.session_slots.push(row.target);
                }
            }
            out.push(r);
        }
        Ok(out)
    }
}

/// PIC-native component frame arena implementing [`ComponentHost`] (`LLP 1228.002` D1–D2,
/// `LLP 1229.003` D4.1–D4.2).
pub struct FrameArena {
    pub(crate) plan: crate::PlanRef,
    pub(crate) slices: Vec<DefSlices>,
    pub(crate) imports: Vec<ResolvedDefImports>,
    pub(crate) frames: Vec<Option<store::MountedFrame>>,
    pub(crate) free_frame_ids: Vec<u32>,
    pub(crate) path_index: BTreeMap<CanonicalFramePath, FrameId>,
    pub(crate) contexts: store::ContextGraph,
    pub(crate) next_lifetime: u64,
    pub(crate) next_scope: u32,
    pub(crate) next_op_id: u64,
    pub(crate) next_collection_turn: u64,
    pub(crate) now_ms: f64,
    pub(crate) host_env: [Value; 4],
    pub(crate) session_slots: BTreeMap<u32, Value>,
    pub(crate) in_flight_sends: Vec<turn::InFlightSend>,
    pub(crate) held_l1: BTreeMap<FrameId, Vec<turn::HeldL1>>,
    pub(crate) refreshed_targets: Vec<(FrameId, MountLifetimeId, u32)>,
    pub(crate) throttled_loads: BTreeMap<CanonicalFramePath, turn::LoadPhase>,
    pub(crate) recorded_commands: Vec<(FrameId, String, Vec<Value>)>,
    pub(crate) collection_port: Option<Rc<RefCell<dyn crate::CollectionPort>>>,
    pub(crate) lowered_bodies: BTreeMap<(DefId, u32, u32), Rc<[Step]>>,
    pub(crate) derive_cache: BTreeMap<(FrameId, ArmOccurrence, u32, bool), Value>,
    pub(crate) optimistic_refinement_diagnostics: Vec<String>,
    /// Optional structural retirement targets triggered in `L1Journal` when `(frame, action)` runs
    /// (models route/branch unmount during synchronous `Opcode::Emit`, `LLP 1229.003` D3.2).
    pub(crate) action_retires_frames: BTreeMap<(FrameId, u32), Vec<FrameId>>,
}

impl FrameArena {
    /// Construct a new PIC `FrameArena` resolving all `def_imports` once at load time (`O(1)` lookup).
    pub fn new(plan: impl crate::IntoPlan) -> Result<Self, PlanError> {
        let plan = plan.into_plan();
        plan.validate()?;
        let def_count = plan.def_count() as usize;
        let mut slices = Vec::with_capacity(def_count);
        for d in 0..def_count {
            slices.push(DefSlices::of(&plan, d as u32).expect("validated def_id"));
        }
        let imports = ResolvedDefImports::from_plan(&plan)?;
        let root_frame = store::MountedFrame::new_root();
        let mut path_index = BTreeMap::new();
        path_index.insert(CanonicalFramePath::root(), FrameId::ROOT);
        let mut arena = Self {
            plan,
            slices,
            imports,
            frames: vec![Some(root_frame)],
            free_frame_ids: Vec::new(),
            path_index,
            contexts: store::ContextGraph::default(),
            next_lifetime: 1,
            next_scope: 1,
            next_op_id: 1,
            next_collection_turn: 0,
            now_ms: 0.0,
            host_env: [
                Value::str("desktop"),
                Value::str("1280x800"),
                Value::str("en-US"),
                Value::str("light"),
            ],
            session_slots: BTreeMap::new(),
            in_flight_sends: Vec::new(),
            held_l1: BTreeMap::new(),
            refreshed_targets: Vec::new(),
            throttled_loads: BTreeMap::new(),
            recorded_commands: Vec::new(),
            collection_port: None,
            lowered_bodies: BTreeMap::new(),
            derive_cache: BTreeMap::new(),
            optimistic_refinement_diagnostics: Vec::new(),
            action_retires_frames: BTreeMap::new(),
        };
        arena
            .initialize_frame_slots(FrameId::ROOT)
            .map_err(|_| PlanError::BadReference {
                table: "slots",
                row: 0,
                field: "init",
            })?;
        Ok(arena)
    }

    /// Borrow the underlying validated plan.
    #[inline]
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Borrow load-time resolved imports for `def`.
    #[inline]
    pub fn def_imports(&self, def: DefId) -> Option<&ResolvedDefImports> {
        self.imports.get(def.0 as usize)
    }

    /// Borrow slice bounds for `def`.
    #[inline]
    pub fn def_slices(&self, def: DefId) -> Option<&DefSlices> {
        self.slices.get(def.0 as usize)
    }

    /// Set a read-only host environment value exposed through `Opcode::LoadEnv`.
    pub fn set_env(&mut self, key: EnvKey, value: Value) {
        self.host_env[key as usize] = value;
        self.derive_cache.clear();
    }

    /// Set the monotonic host clock exposed through `Scope::clock`.
    pub fn set_now_ms(&mut self, now_ms: f64) {
        self.now_ms = now_ms;
    }

    /// Attach or clear the shared `alloc`-only [`crate::CollectionPort`] (`LLP 1229.002` D5.1).
    pub fn set_collection_port(&mut self, port: Option<Rc<RefCell<dyn crate::CollectionPort>>>) {
        self.collection_port = port;
    }

    /// Read a shared `session` slot value (`LLP 1229.003` D3.3).
    pub fn read_session_slot(&self, slot: u32) -> Option<&Value> {
        self.session_slots.get(&slot)
    }

    /// Initialize or update a shared `session` slot value (`LLP 1229.003` D3.3).
    pub fn set_session_slot(&mut self, slot: u32, value: Value) {
        self.session_slots.insert(slot, value);
        self.derive_cache.clear();
    }

    /// Register child frames marked `pending_retired` in the active `L1Journal` when
    /// `(frame, local_action)` runs (models route/branch unmount during synchronous `Opcode::Emit`).
    pub fn set_action_retires_frames(
        &mut self,
        frame: FrameId,
        local_action: u32,
        targets: Vec<FrameId>,
    ) {
        if targets.is_empty() {
            self.action_retires_frames.remove(&(frame, local_action));
        } else {
            self.action_retires_frames
                .insert((frame, local_action), targets);
        }
    }

    /// Attach captured `for` row indices and `if let` bound values on `frame` for `LoadIndex` / `LoadBound`.
    pub fn set_frame_row_captures(
        &mut self,
        frame: FrameId,
        indices: Vec<i64>,
        bounds: Vec<Value>,
    ) -> Result<(), FrameHostError> {
        let f = self
            .frames
            .get_mut(frame.0 as usize)
            .and_then(|o| o.as_mut())
            .filter(|m| m.lifecycle != FrameLifecycle::Retired)
            .ok_or(FrameHostError::InvalidFrame(frame))?;
        f.captured_indices = indices;
        f.captured_bounds = bounds;
        self.derive_cache.clear();
        Ok(())
    }

    /// Look up the [`FrameId`] currently mounted at `path`.
    #[inline]
    pub fn frame_at_path(&self, path: &CanonicalFramePath) -> Option<FrameId> {
        self.path_index.get(path).copied()
    }

    /// Return the current lifecycle state of `frame`.
    pub fn frame_lifecycle(&self, frame: FrameId) -> Option<FrameLifecycle> {
        self.frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|f| f.lifecycle)
    }

    /// Return the [`MountLifetimeId`] of a live `frame`.
    pub fn frame_lifetime(&self, frame: FrameId) -> Option<MountLifetimeId> {
        self.frames
            .get(frame.0 as usize)
            .and_then(|o| o.as_ref())
            .map(|f| f.lifetime)
    }

    /// Return all surviving `(FrameId, MountLifetimeId, resource_idx)` refresh triggers recorded so far.
    #[inline]
    pub fn refreshed_targets(&self) -> &[(FrameId, MountLifetimeId, u32)] {
        &self.refreshed_targets
    }

    /// Return all host commands committed by turns so far.
    #[inline]
    pub fn recorded_commands(&self) -> &[(FrameId, String, Vec<Value>)] {
        &self.recorded_commands
    }

    /// Return diagnostics recorded when an `Unproved` optimistic patch failed its fold-time guard.
    #[inline]
    pub fn optimistic_refinement_diagnostics(&self) -> &[String] {
        &self.optimistic_refinement_diagnostics
    }

    /// Return the throttled load phase for a virtualized off-screen path.
    pub fn throttled_load_phase(&self, path: &CanonicalFramePath) -> Option<turn::LoadPhase> {
        self.throttled_loads.get(path).copied()
    }

    /// Resolve a def-local `ImportKind::SessionSlot` index to its global session slot ordinal.
    pub(crate) fn resolve_session_slot(&self, def: DefId, import_idx: u32) -> Option<u32> {
        if def.is_root() {
            Some(import_idx)
        } else {
            self.imports
                .get(def.0 as usize)?
                .session_slots
                .get(import_idx as usize)
                .copied()
        }
    }

    /// Resolve a def-local `ImportKind::Collection` index to its global collection ordinal.
    pub(crate) fn resolve_collection(&self, def: DefId, import_idx: u32) -> Option<u32> {
        if def.is_root() {
            ((import_idx as usize) < self.plan.collections.len()).then_some(import_idx)
        } else {
            self.imports
                .get(def.0 as usize)?
                .collections
                .get(import_idx as usize)
                .copied()
        }
    }

    /// Predecode and cache a bytecode body once per `(def, offset, len)` (`LLP 1229.003` D4.2).
    pub(crate) fn lower_body(&mut self, def: DefId, code: Code) -> Result<Rc<[Step]>, Trap> {
        let key = (def, code.offset, code.len);
        if let Some(steps) = self.lowered_bodies.get(&key) {
            return Ok(steps.clone());
        }
        let bytes = self.plan.code_in_def(def.0, code);
        let lowered: Rc<[Step]> = exact_core_eval::lower(bytes)
            .map_err(|_| Trap::Malformed { pc: 0 })?
            .into();
        self.lowered_bodies.insert(key, lowered.clone());
        Ok(lowered)
    }

    /// Clear memoized derive results after any state, context, or optimistic mutation.
    pub(crate) fn invalidate_derive_cache(&mut self) {
        self.derive_cache.clear();
    }
}

impl ComponentHost for FrameArena {
    const HAS_FRAMES: bool = true;

    fn mounted_frame_count(&self) -> usize {
        self.frames
            .iter()
            .skip(1)
            .filter(|f| {
                f.as_ref()
                    .is_some_and(|m| m.lifecycle != FrameLifecycle::Retired)
            })
            .count()
    }

    fn resolve_str(&self, def: DefId, import_idx: u32) -> Option<StrId> {
        if def.is_root() {
            ((import_idx as usize) < self.plan.strings.len()).then_some(StrId(import_idx))
        } else {
            self.imports
                .get(def.0 as usize)?
                .strs
                .get(import_idx as usize)
                .copied()
        }
    }

    fn resolve_type(&self, def: DefId, import_idx: u32) -> Option<TypesId> {
        if def.is_root() {
            ((import_idx as usize) < self.plan.types.len()).then_some(TypesId(import_idx))
        } else {
            self.imports
                .get(def.0 as usize)?
                .types
                .get(import_idx as usize)
                .copied()
        }
    }

    fn resolve_def(&self, def: DefId, import_idx: u32) -> Option<DefId> {
        if def.is_root() {
            let d = import_idx as usize;
            (d >= 1 && d < self.slices.len()).then_some(DefId(import_idx))
        } else {
            self.imports
                .get(def.0 as usize)?
                .defs
                .get(import_idx as usize)
                .copied()
        }
    }

    fn read_slot(
        &self,
        env: Env,
        arm: ArmOccurrence,
        local_slot: u32,
        domain: ReadDomain,
    ) -> Result<Value, FrameHostError> {
        self.read_frame_slot(env.frame, arm, local_slot, domain)
    }

    fn write_slot(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        local_slot: u32,
        value: Value,
    ) -> Result<(), FrameHostError> {
        self.write_frame_slot_confirmed(env.frame, arm, local_slot, value)
    }

    fn read_derive(
        &self,
        _env: Env,
        _local_derive: u32,
        _domain: ReadDomain,
    ) -> Result<Value, FrameHostError> {
        Err(FrameHostError::DeriveOutOfRange {
            def: _env.code_owner_def,
            derive: _local_derive,
        })
    }

    fn read_env(&self, key: EnvKey) -> Result<Value, FrameHostError> {
        Ok(self.host_env[key as usize].clone())
    }
}

/// Why a candidate OTA plan failed Mode-1 exact-body PIC admission (`LLP 1228.002` D2.3).
#[cfg(not(exact_core_no_std))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mode1AdmissionError {
    /// Definition whose Mode-1 admission digest diverged.
    pub def_id: u32,
    /// Expected baked `mode1_sha256`.
    pub expected: [u8; 32],
    /// Candidate OTA `mode1_sha256`.
    pub actual: [u8; 32],
}

/// Verify Mode-1 PIC OTA admission over full SHA-256 of
/// `(code_bytes, code_owner_abi, resolved_region_wiring, baked_authority_bindings)`
/// (`LLP 1228.002` D2.3, `LLP 1229.003` D2.4).
#[cfg(not(exact_core_no_std))]
pub fn admit_mode1_pic(
    baked: &Plan,
    candidate: &Plan,
    def_id: u32,
) -> Result<(), Mode1AdmissionError> {
    let expected =
        exact_plan::digests::mode1_sha256(baked, def_id).map_err(|_| Mode1AdmissionError {
            def_id,
            expected: [0u8; 32],
            actual: [0xffu8; 32],
        })?;
    let actual =
        exact_plan::digests::mode1_sha256(candidate, def_id).map_err(|_| Mode1AdmissionError {
            def_id,
            expected,
            actual: [0xffu8; 32],
        })?;
    if expected != actual {
        return Err(Mode1AdmissionError {
            def_id,
            expected,
            actual,
        });
    }
    Ok(())
}
