//! PIC-native `FrameArena` executing compiled-once Format-7 `ComponentDef`s
//! with zero `RowOwner` indirection and zero bytecode relocation
//! (`LLP 1228.002` D1–D2, `LLP 1227.003` D2–D3).
//!
//! Never referenced by `RootOnlyHost` or `apps/hello_core` (`0` symbols linked
//! on root-only products, verified in P9 release symbol audit).

mod eval;
mod store;
mod turn;

pub use exact_core_frames_api::{
    ArmOccurrence, CanonicalFramePath, ComponentHost, DefId, Env, FrameHostError, FrameId,
    FrameLifecycle, FrameSlotKey, FrameStep, MountLifetimeId, ReadDomain, RootOnlyHost, ScopeId,
    MAX_DEF_DEPTH, MAX_EMIT_DEPTH, MAX_LIVE_FRAMES, MAX_MOUNT_DEPTH,
};
pub use store::{CanonicalFrameSnapshot, CanonicalState, ContextCellId};
pub use turn::{
    CommitOutcome, InFlightSend, LoadPhase, MountSpec, SendSettlementOutcome,
    StagedCollectionWrite, StagedSend,
};

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use exact_plan::pic::{build_imports_index, DefSlices};
use exact_plan::{EnvKey, ImportKind, Plan, PlanError, StrId, TypesId, Value};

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

/// PIC-native component frame arena implementing [`ComponentHost`] (`LLP 1228.002` D1–D2).
pub struct FrameArena {
    pub(crate) plan: crate::PlanRef,
    pub(crate) slices: Vec<DefSlices>,
    pub(crate) imports: Vec<ResolvedDefImports>,
    pub(crate) frames: Vec<Option<store::MountedFrame>>,
    pub(crate) path_index: BTreeMap<CanonicalFramePath, FrameId>,
    pub(crate) contexts: store::ContextGraph,
    pub(crate) next_lifetime: u64,
    pub(crate) next_scope: u32,
    pub(crate) next_op_id: u64,
    pub(crate) host_env: [Value; 4],
    pub(crate) in_flight_sends: Vec<turn::InFlightSend>,
    pub(crate) held_l1: BTreeMap<FrameId, Vec<turn::HeldL1>>,
    pub(crate) refreshed_targets: Vec<(FrameId, MountLifetimeId, u32)>,
    pub(crate) throttled_loads: BTreeMap<CanonicalFramePath, turn::LoadPhase>,
    pub(crate) committed_collection_writes: Vec<turn::StagedCollectionWrite>,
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
            path_index,
            contexts: store::ContextGraph::default(),
            next_lifetime: 1,
            next_scope: 1,
            next_op_id: 1,
            host_env: [
                Value::str("desktop"),
                Value::str("1280x800"),
                Value::str("en-US"),
                Value::str("light"),
            ],
            in_flight_sends: Vec::new(),
            held_l1: BTreeMap::new(),
            refreshed_targets: Vec::new(),
            throttled_loads: BTreeMap::new(),
            committed_collection_writes: Vec::new(),
        };
        arena.initialize_frame_slots(FrameId::ROOT)?;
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

    /// Return all surviving outer `(FrameId, MountLifetimeId, resource_idx)` refresh triggers recorded so far.
    #[inline]
    pub fn refreshed_targets(&self) -> &[(FrameId, MountLifetimeId, u32)] {
        &self.refreshed_targets
    }

    /// Return all committed collection writes across turns.
    #[inline]
    pub fn committed_collection_writes(&self) -> &[turn::StagedCollectionWrite] {
        &self.committed_collection_writes
    }

    /// Return the throttled load phase for a virtualized off-screen path (outside `CanonicalState`).
    pub fn throttled_load_phase(&self, path: &CanonicalFramePath) -> Option<turn::LoadPhase> {
        self.throttled_loads.get(path).copied()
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
/// (`LLP 1228.002` D2.3).
///
/// Changing a baked region or `Send` source fails admission; updating a
/// dynamically read display-text `Str` import passes admission cleanly.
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
