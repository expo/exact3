use crate::prelude::*;
use crate::types::*;
use alloc::{collections::BTreeMap, rc::Rc};
use core::hash::{Hash, Hasher};
use exact_layout_unit::*;

#[derive(Clone)]
pub(crate) struct StableHasher(u64);
impl Default for StableHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}
impl Hasher for StableHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ConstraintSpace {
    pub available: [Available; 2],
    pub fixed: [Option<(LayoutUnit, Definite)>; 2],
    pub percent_basis: [Option<LayoutUnit>; 2],
    pub ignore_own_size: [bool; 2],
    pub ignore_own_bounds: [bool; 2],
    /// Assigned by the job before interning the root layout question.
    pub layout_root: bool,
    pub new_formatting_context: bool,
    pub margin_strut: MarginStrut,
    pub bfc_offset: Option<LayoutPoint>,
    /// The cleared block edge in the shared formatting context.
    pub clearance_floor: Option<LayoutUnit>,
    pub exclusions: Option<ExclusionSpaceId>,
    pub fragmentainer: Option<Fragmentainer>,
    pub incoming_break: Option<BreakTokenId>,
    pub writing: Writing,
    pub env: EnvRevision,
}
impl ConstraintSpace {
    pub fn normalize(&self, deps: &SubtreeDeps) -> Self {
        let mut key = self.clone();
        for axis in 0..2 {
            if deps.percentage[axis] == 0 && deps.calc[axis] == 0 {
                key.percent_basis[axis] = None
            }
        }
        if deps.available_block == 0 {
            key.available[1] = Available::MaxContent
        }
        if key.exclusions.is_none() && key.clearance_floor.is_none() && deps.clearance == 0 {
            key.bfc_offset = None
        }
        key
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExclusionRect {
    pub rect: LayoutRect,
    pub side: crate::style::FloatSide,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ExclusionSpace {
    pub rects: Box<[ExclusionRect]>,
}

/// Values by id and ids by value. A value is hashed once, when it is first
/// offered: its table key carries that hash, so the table rehashes no value
/// as it grows and a release finds its key without reading the value again.
pub(crate) struct Interner<T> {
    next: u32,
    by_hash: BTreeMap<u64, Vec<u32>>,
    values: BTreeMap<u32, (Keyed<T>, usize)>,
}
/// A shared value and the hash of its contents.
pub(crate) struct Keyed<T> {
    hash: u64,
    value: Rc<T>,
}
impl<T> Clone for Keyed<T> {
    fn clone(&self) -> Self {
        Self {
            hash: self.hash,
            value: self.value.clone(),
        }
    }
}
impl<T> Default for Interner<T> {
    fn default() -> Self {
        Self {
            next: 0,
            by_hash: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }
}
impl<T: Eq + Hash> Interner<T> {
    pub fn intern(&mut self, value: T) -> u32 {
        let mut hasher = StableHasher::default();
        value.hash(&mut hasher);
        self.intern_hashed(value, hasher.finish())
    }
    /// Interns `value` under `hash`, which every value equal to it is
    /// offered under.
    pub fn intern_hashed(&mut self, value: T, hash: u64) -> u32 {
        if let Some(bucket) = self.by_hash.get(&hash) {
            for &id in bucket {
                if self.values[&id].0.value.as_ref() == &value {
                    self.retain(id);
                    return id;
                }
            }
        }
        let key = Keyed {
            hash,
            value: Rc::new(value),
        };
        let id = self.next;
        self.next = id.checked_add(1).expect("interner exhausted");
        self.values.insert(id, (key, 1));
        self.by_hash.entry(hash).or_default().push(id);
        id
    }
    pub fn get(&self, id: u32) -> Option<&T> {
        self.values.get(&id).map(|(key, _)| key.value.as_ref())
    }
    pub fn retain(&mut self, id: u32) {
        self.values.get_mut(&id).expect("unknown interned value").1 += 1
    }
    pub fn release(&mut self, id: u32) -> bool {
        let (_, refs) = self.values.get_mut(&id).expect("unknown interned value");
        *refs -= 1;
        if *refs > 0 {
            return false;
        }
        let (key, _) = self.values.remove(&id).unwrap();
        if let Some(bucket) = self.by_hash.get_mut(&key.hash) {
            if let Some(pos) = bucket.iter().position(|&entry| entry == id) {
                bucket.swap_remove(pos);
            }
            if bucket.is_empty() {
                self.by_hash.remove(&key.hash);
            }
        }
        true
    }
}
#[derive(Default)]
pub struct SpaceInterner(Interner<ConstraintSpace>);
impl SpaceInterner {
    pub fn intern(&mut self, value: &ConstraintSpace, deps: &SubtreeDeps) -> SpaceId {
        SpaceId(self.0.intern(value.normalize(deps)))
    }
    pub fn get(&self, id: SpaceId) -> Option<&ConstraintSpace> {
        self.0.get(id.0)
    }
    pub fn retain(&mut self, id: SpaceId) {
        self.0.retain(id.0)
    }
    pub fn release(&mut self, id: SpaceId) -> bool {
        self.0.release(id.0)
    }
}
#[derive(Default)]
pub struct ExclusionSpaceInterner(Interner<ExclusionSpace>);
impl ExclusionSpaceInterner {
    pub fn intern(&mut self, value: ExclusionSpace) -> Option<ExclusionSpaceId> {
        (!value.rects.is_empty()).then(|| ExclusionSpaceId(self.0.intern(value)))
    }
    pub fn get(&self, id: ExclusionSpaceId) -> Option<&ExclusionSpace> {
        self.0.get(id.0)
    }
    pub fn retain(&mut self, id: ExclusionSpaceId) {
        self.0.retain(id.0)
    }
    pub fn release(&mut self, id: ExclusionSpaceId) -> bool {
        self.0.release(id.0)
    }
}
