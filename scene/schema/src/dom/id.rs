//! Identity, flags, and geometry primitives extracted from `kernel/src/id.rs` (LLP 1210.000 D1).

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// Hash table for internal integer identities (slots, NodeKey and layout IDs).
/// Iteration order is unspecified. Keep ordered receipts and user strings out.
pub type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;
/// Membership set for internal integer identities; not an ordered work queue.
pub type IdSet<K> = HashSet<K, BuildHasherDefault<IdHasher>>;

/// Small integer-key hasher. These keys are allocated by the kernel/runner;
/// this is not a hash for arbitrary text or a persisted identity.
#[derive(Debug, Default)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }
    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }
    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// The producer's wire-local node id. Unique among live nodes in one tree.
pub type ViewId = u32;

/// Generation-checked handle to one node allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey {
    /// Slot index in the arena columns.
    pub index: u32,
    /// Allocation generation of that slot. Bumped every time the slot is reused.
    pub generation: u32,
}

/// Per-node dirty flags, cleared by the pass that consumes them.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NodeFlags(pub u32);

impl NodeFlags {
    pub const STYLE_DIRTY: NodeFlags = NodeFlags(1 << 0);
    pub const TEXT_DIRTY: NodeFlags = NodeFlags(1 << 1);
    pub const CHILDREN_DIRTY: NodeFlags = NodeFlags(1 << 2);
    pub const PROPS_DIRTY: NodeFlags = NodeFlags(1 << 3);
    pub const PAINT_DIRTY: NodeFlags = NodeFlags(1 << 4);
    pub const GEOMETRY_CHANGED: NodeFlags = NodeFlags(1 << 5);
    pub const CREATED: NodeFlags = NodeFlags(1 << 6);
    pub const HIDDEN: NodeFlags = NodeFlags(1 << 7);
    pub const ATTACHED: NodeFlags = NodeFlags(1 << 8);
    pub const TEXT_PENDING: NodeFlags = NodeFlags(1 << 9);

    pub const fn has(self, flag: NodeFlags) -> bool {
        self.0 & flag.0 == flag.0
    }

    pub fn insert(&mut self, flag: NodeFlags) {
        self.0 |= flag.0;
    }

    pub fn remove(&mut self, flag: NodeFlags) {
        self.0 &= !flag.0;
    }

    pub const fn layout_dirty(self) -> bool {
        self.0 & (Self::STYLE_DIRTY.0 | Self::TEXT_DIRTY.0 | Self::CHILDREN_DIRTY.0) != 0
    }
}

/// Absolute layout frame, in layout points, relative to the root's origin.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Frame {
    pub fn bits_eq(self, other: Frame) -> bool {
        self.x.to_bits() == other.x.to_bits()
            && self.y.to_bits() == other.y.to_bits()
            && self.width.to_bits() == other.width.to_bits()
            && self.height.to_bits() == other.height.to_bits()
    }
}

/// Typed available-space offer for one layout axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AxisOffer {
    Definite(f32),
    MaxContent,
    MinContent,
}

/// The available space offered to a root.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Offer {
    pub width: AxisOffer,
    pub height: AxisOffer,
}

impl Offer {
    pub const fn definite(width: f32, height: f32) -> Offer {
        Offer { width: AxisOffer::Definite(width), height: AxisOffer::Definite(height) }
    }

    pub const MAX_CONTENT: Offer =
        Offer { width: AxisOffer::MaxContent, height: AxisOffer::MaxContent };

    pub fn is_finite(self) -> bool {
        let finite = |axis| match axis {
            AxisOffer::Definite(value) => value.is_finite(),
            AxisOffer::MaxContent | AxisOffer::MinContent => true,
        };
        finite(self.width) && finite(self.height)
    }
}
