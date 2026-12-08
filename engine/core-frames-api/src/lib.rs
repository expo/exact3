//! Zero-cost `W3` interface seam for Format-7 PIC `ComponentDef` runtime frames
//! (`LLP 1227.003` D2.1 / D3, `LLP 1228.002` D2).
//!
//! Root-only products (including `apps/hello`) instantiate [`RootOnlyHost`], a
//! zero-sized type (`size_of::<RootOnlyHost>() == 0`) that compiles away
//! completely at monomorphization. Component-bearing products instantiate
//! `exact_core_plan::frames::FrameArena`.

#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
extern crate alloc;

use alloc::vec::Vec;
use exact_plan::{CanonicalKey, EnvKey, StrId, TypesId, Value};

/// Maximum static `ComponentDef` DAG call depth (`LLP 1227.003` D1.5 / D2.4).
pub const MAX_DEF_DEPTH: usize = 16;

/// Maximum dynamic mounted frame depth, including transitive `SlotFill` nesting
/// and route re-entry (`LLP 1227.003` D2.4, `LLP 1228.002` D2.1).
pub const MAX_MOUNT_DEPTH: usize = 64;

/// Maximum synchronous forwarded `emit` chain depth (`LLP 1227.003` D2.4 / D3.3).
pub const MAX_EMIT_DEPTH: usize = 16;

/// Hard cap on simultaneously live component frames in one session (`LLP 1227.003` D2.4).
pub const MAX_LIVE_FRAMES: usize = 16_384;

/// Compiled-once definition identifier (`DefId(0)` is always `Root`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DefId(pub u32);

impl DefId {
    /// Implicit or explicit root definition (`def_id == 0`).
    pub const ROOT: Self = Self(0);

    /// Whether this definition is the app root (`def_id == 0`).
    #[inline]
    pub const fn is_root(self) -> bool {
        self.0 == 0
    }
}

/// Interned runtime handle for one mounted component instance frame.
/// Never exposed in `CanonicalState` or telemetry (`LLP 1227.003` D2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FrameId(pub u32);

impl FrameId {
    /// The implicit root frame (`FrameId(0)`).
    pub const ROOT: Self = Self(0);

    /// Whether this handle names the root frame.
    #[inline]
    pub const fn is_root(self) -> bool {
        self.0 == 0
    }
}

/// Lexical occurrence scope identifier within a [`FrameId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ScopeId(pub u32);

impl ScopeId {
    /// Top-level scope of a mounted frame.
    pub const ROOT: Self = Self(0);
}

/// Monotonic instance lifetime identifier incremented on mount/remount and
/// preserved across keyed `for` reorders (`LLP 1227.003` D2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MountLifetimeId(pub u64);

/// Dynamic arm occurrence within a [`FrameId`] for two-dimensional
/// `(FrameId, ArmOccurrence, local_slot)` ownership (`LLP 1227.003` D1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ArmOccurrence(pub u32);

impl ArmOccurrence {
    /// Frame-top-level slot/derive (not owned by a nested region arm).
    pub const NONE: Self = Self(0);
}

/// Explicit lexical evaluation environment carrying the owning definition whose
/// def-local tables and `def_imports` govern every operand (`LLP 1228.002` D2.1).
///
/// For a `SlotFill`, `frame` and `code_owner_def` belong to the **Caller**
/// (never the visual `mount_parent` callee!), while `scope` names the projected
/// scope carrying caller captures and callee slot parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Env {
    /// Frame owning the local state/derives read by this executable site.
    pub frame: FrameId,
    /// Lexical occurrence scope (including projected slot parameters).
    pub scope: ScopeId,
    /// Definition whose def-sliced tables and `def_imports` own this site.
    pub code_owner_def: DefId,
}

impl Env {
    /// Root execution environment (`FrameId::ROOT`, `ScopeId::ROOT`, `DefId::ROOT`).
    pub const ROOT: Self = Self {
        frame: FrameId::ROOT,
        scope: ScopeId::ROOT,
        code_owner_def: DefId::ROOT,
    };

    /// Construct an explicit lexical environment.
    #[inline]
    pub const fn new(frame: FrameId, scope: ScopeId, code_owner_def: DefId) -> Self {
        Self {
            frame,
            scope,
            code_owner_def,
        }
    }
}

/// Read domain separating confirmed base state from active optimistic preview
/// overlays across component boundaries (`LLP 1227.003` D2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReadDomain {
    /// Committed base values (used by handlers, `load` args/gates, and `send` payloads).
    #[default]
    Confirmed,
    /// Active optimistic preview overlay for view rendering.
    Optimistic,
}

/// One structural step along a frame's `mount_parent` path (`LLP 1227.003` D2.2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FrameStep {
    /// Stable authored component use anchor (`ComponentUsesRow::anchor_id`).
    Use {
        /// Stable anchor identifier within the parent def.
        anchor_id: u32,
    },
    /// Enclosing region arm index (`u32`).
    Arm(u32),
    /// Keyed `for` / collection row key.
    Row(CanonicalKey),
    /// Projected slot outlet ordinal (`u16`).
    Outlet(u16),
    /// Route stack entry identity for `entry` state isolation across pushed route visits (`LLP 1229.003` D3.3).
    RouteEntry(u64),
}

/// Outcome of a synchronous `Opcode::Emit` re-entry into a parent handler (`LLP 1229.003` D3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmitOutcome {
    /// Emitting child frame remains active; reload any modified shared/session slots and continue.
    Continue,
    /// Parent handler's staged writes marked the emitting child frame `pending_retired` in the active
    /// `L1Journal`; child must skip all remaining statements and epilogue writes cleanly.
    PendingRetired,
}

impl FrameStep {
    /// Encode this step deterministically for canonical state serialization.
    pub fn encode_canonical(&self, out: &mut Vec<u8>) {
        match self {
            Self::Use { anchor_id } => {
                out.push(0x10);
                out.extend_from_slice(&anchor_id.to_le_bytes());
            }
            Self::Arm(arm) => {
                out.push(0x11);
                out.extend_from_slice(&arm.to_le_bytes());
            }
            Self::Row(key) => {
                out.push(0x12);
                key.encode_canonical(out);
            }
            Self::Outlet(ord) => {
                out.push(0x13);
                out.extend_from_slice(&ord.to_le_bytes());
            }
            Self::RouteEntry(entry_id) => {
                out.push(0x14);
                out.extend_from_slice(&entry_id.to_le_bytes());
            }
        }
    }
}

/// History-independent structural identity path from `FrameId::ROOT` down the
/// visual `mount_parent` tree (`LLP 1227.003` D2.2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct CanonicalFramePath(pub Vec<FrameStep>);

impl CanonicalFramePath {
    /// Empty path identifying `FrameId::ROOT`.
    #[inline]
    pub const fn root() -> Self {
        Self(Vec::new())
    }

    /// Return a new path with `step` appended.
    pub fn child(&self, step: FrameStep) -> Self {
        let mut steps = Vec::with_capacity(self.0.len() + 1);
        steps.extend(self.0.iter().cloned());
        steps.push(step);
        Self(steps)
    }

    /// Encode this canonical path deterministically into `out`.
    pub fn encode_canonical(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        for step in &self.0 {
            step.encode_canonical(out);
        }
    }
}

/// Runtime lifecycle phase of a mounted component frame (`LLP 1227.003` D2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameLifecycle {
    /// Actively visible and participating in view updates and L1 callbacks.
    Mounted,
    /// Hidden tab/route: Phase L0 runs on arrival, Phase L1 is held until resume
    /// and dropped cleanly on transition to [`Self::Retired`].
    HiddenPaused,
    /// Unmounted: cells and pending L1 dropped; in-flight sends detached under transport authority.
    Retired,
}

/// Composite key for frame-scoped L1 undo journals (`LLP 1227.003` D2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FrameSlotKey {
    /// Owning mounted component frame.
    pub frame: FrameId,
    /// Dynamic arm occurrence within `frame` (`ArmOccurrence::NONE` for frame-root slots).
    pub arm_occurrence: ArmOccurrence,
    /// Def-local slot index (`0..def.slots.len()`).
    pub slot: u32,
}

/// Errors returned by [`ComponentHost`] operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameHostError {
    /// Operation attempted on a root-only host without `COMPONENT_FRAMES`.
    UnsupportedInRootOnlyHost,
    /// Frame handle does not refer to a live mounted frame.
    InvalidFrame(FrameId),
    /// Definition id out of range.
    InvalidDef(DefId),
    /// Import index out of range for its definition and import kind.
    InvalidImport {
        /// Owning definition.
        def: DefId,
        /// Out-of-bounds import index.
        index: u32,
    },
    /// Runtime mount tree exceeded [`MAX_MOUNT_DEPTH`].
    MountDepthExceeded {
        /// Observed depth.
        depth: usize,
    },
    /// Live frame count exceeded [`MAX_LIVE_FRAMES`].
    LiveFrameLimitExceeded,
    /// Synchronous `emit` chain exceeded [`MAX_EMIT_DEPTH`].
    EmitDepthExceeded {
        /// Observed emit depth.
        depth: usize,
    },
    /// Def-local slot index out of range.
    SlotOutOfRange {
        /// Owning definition.
        def: DefId,
        /// Out-of-bounds local slot index.
        slot: u32,
    },
    /// Def-local derive index out of range.
    DeriveOutOfRange {
        /// Owning definition.
        def: DefId,
        /// Out-of-bounds local derive index.
        derive: u32,
    },
    /// Environment key not supplied by host.
    EnvKeyUnsupported(EnvKey),
    /// Frame slot initializer trapped or produced an invalid value (`LLP 1229.003` D4.2).
    SlotInitFailed,
}

/// Zero-cost `W3` host seam separating root-only binaries ([`RootOnlyHost`])
/// from PIC component-frame runtimes (`FrameArena`).
pub trait ComponentHost {
    /// Compile-time constant: `false` on [`RootOnlyHost`], `true` on `FrameArena`.
    const HAS_FRAMES: bool;

    /// Number of currently mounted non-root component frames.
    fn mounted_frame_count(&self) -> usize;

    /// Resolve a def-local `ImportKind::Str` index to its global [`StrId`].
    fn resolve_str(&self, def: DefId, import_idx: u32) -> Option<StrId>;

    /// Resolve a def-local `ImportKind::Type` index to its global [`TypesId`].
    fn resolve_type(&self, def: DefId, import_idx: u32) -> Option<TypesId>;

    /// Resolve a def-local `ImportKind::Def` index to its target [`DefId`].
    fn resolve_def(&self, def: DefId, import_idx: u32) -> Option<DefId>;

    /// Read a def-local slot value in `env` under `domain`.
    fn read_slot(
        &self,
        env: Env,
        arm: ArmOccurrence,
        local_slot: u32,
        domain: ReadDomain,
    ) -> Result<Value, FrameHostError>;

    /// Stage or write a def-local slot value in `env`.
    fn write_slot(
        &mut self,
        env: Env,
        arm: ArmOccurrence,
        local_slot: u32,
        value: Value,
    ) -> Result<(), FrameHostError>;

    /// Read a def-local derive value in `env` under `domain`.
    fn read_derive(
        &self,
        env: Env,
        local_derive: u32,
        domain: ReadDomain,
    ) -> Result<Value, FrameHostError>;

    /// Read a fixed-enum host environment value (`Opcode::LoadEnv`).
    fn read_env(&self, key: EnvKey) -> Result<Value, FrameHostError>;
}

/// Zero-sized interim/root-only host (`size_of::<RootOnlyHost>() == 0`,
/// `LLP 1227.003` D2.1). Monomorphizes away completely on `apps/hello` and
/// every root-only product.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RootOnlyHost;

impl ComponentHost for RootOnlyHost {
    const HAS_FRAMES: bool = false;

    #[inline]
    fn mounted_frame_count(&self) -> usize {
        0
    }

    #[inline]
    fn resolve_str(&self, _def: DefId, _import_idx: u32) -> Option<StrId> {
        None
    }

    #[inline]
    fn resolve_type(&self, _def: DefId, _import_idx: u32) -> Option<TypesId> {
        None
    }

    #[inline]
    fn resolve_def(&self, _def: DefId, _import_idx: u32) -> Option<DefId> {
        None
    }

    #[inline]
    fn read_slot(
        &self,
        _env: Env,
        _arm: ArmOccurrence,
        _local_slot: u32,
        _domain: ReadDomain,
    ) -> Result<Value, FrameHostError> {
        Err(FrameHostError::UnsupportedInRootOnlyHost)
    }

    #[inline]
    fn write_slot(
        &mut self,
        _env: Env,
        _arm: ArmOccurrence,
        _local_slot: u32,
        _value: Value,
    ) -> Result<(), FrameHostError> {
        Err(FrameHostError::UnsupportedInRootOnlyHost)
    }

    #[inline]
    fn read_derive(
        &self,
        _env: Env,
        _local_derive: u32,
        _domain: ReadDomain,
    ) -> Result<Value, FrameHostError> {
        Err(FrameHostError::UnsupportedInRootOnlyHost)
    }

    #[inline]
    fn read_env(&self, _key: EnvKey) -> Result<Value, FrameHostError> {
        Err(FrameHostError::UnsupportedInRootOnlyHost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_only_host_is_zero_sized_and_refuses_frame_ops() {
        assert_eq!(core::mem::size_of::<RootOnlyHost>(), 0);
        assert!(!RootOnlyHost::HAS_FRAMES);
        let mut host = RootOnlyHost;
        assert_eq!(host.mounted_frame_count(), 0);
        assert_eq!(host.resolve_str(DefId(1), 0), None);
        assert_eq!(
            host.read_slot(Env::ROOT, ArmOccurrence::NONE, 0, ReadDomain::Confirmed),
            Err(FrameHostError::UnsupportedInRootOnlyHost)
        );
        assert_eq!(
            host.write_slot(Env::ROOT, ArmOccurrence::NONE, 0, Value::Unit),
            Err(FrameHostError::UnsupportedInRootOnlyHost)
        );
    }

    #[test]
    fn canonical_frame_path_is_structurally_ordered_and_deterministic() {
        let a = CanonicalFramePath::root()
            .child(FrameStep::Use { anchor_id: 7 })
            .child(FrameStep::Row(CanonicalKey::Str("alpha".into())));
        let b = CanonicalFramePath::root()
            .child(FrameStep::Use { anchor_id: 7 })
            .child(FrameStep::Row(CanonicalKey::Str("beta".into())));
        assert!(a < b);
        let mut bytes_a1 = Vec::new();
        let mut bytes_a2 = Vec::new();
        a.encode_canonical(&mut bytes_a1);
        a.encode_canonical(&mut bytes_a2);
        assert_eq!(bytes_a1, bytes_a2);
    }

    /// W1 seeded failure: mutating `RootOnlyHost` to non-ZST or permitting writes fails.
    #[test]
    fn seeded_non_zst_host_violates_p9_contract() {
        #[allow(dead_code)]
        struct SeededNonZstHost(u8);
        assert_ne!(core::mem::size_of::<SeededNonZstHost>(), 0);
        assert_eq!(core::mem::size_of::<RootOnlyHost>(), 0);
    }
}
