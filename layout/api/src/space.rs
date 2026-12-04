use crate::no_std_collections::HashMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::types::*;
use alloc::rc::Rc;
use core::{
    borrow::Borrow,
    hash::{BuildHasherDefault, Hash, Hasher},
};
use exact_layout_unit::*;

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<crate::FastHasher>>;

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
    #[inline]
    pub fn normalize_in_place(&mut self, deps: &SubtreeDeps) {
        for axis in 0..2 {
            if deps.percentage[axis] == 0 && deps.calc[axis] == 0 {
                self.percent_basis[axis] = None
            }
        }
        if deps.available_block == 0 {
            self.available[1] = Available::MaxContent
        }
        if self.exclusions.is_none() && self.clearance_floor.is_none() && deps.clearance == 0 {
            self.bfc_offset = None
        }
    }
    pub fn normalize(&self, deps: &SubtreeDeps) -> Self {
        let mut key = self.clone();
        key.normalize_in_place(deps);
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
    by_value: FastMap<Keyed<T>, u32>,
    values: Vec<Option<(Keyed<T>, usize)>>,
    free: Vec<u32>,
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
impl<T> Hash for Keyed<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash)
    }
}
impl<T: Eq> PartialEq for Keyed<T> {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
            && (Rc::ptr_eq(&self.value, &other.value) || self.value == other.value)
    }
}
impl<T: Eq> Eq for Keyed<T> {}
/// What the table is searched by: a hash and the value it was taken of. A
/// stored key and an offered value answer alike, so a value already
/// interned is found without being shared first.
trait Probe<T> {
    fn hashed(&self) -> u64;
    fn value(&self) -> &T;
}
impl<T> Probe<T> for Keyed<T> {
    fn hashed(&self) -> u64 {
        self.hash
    }
    fn value(&self) -> &T {
        &self.value
    }
}
impl<T> Probe<T> for (u64, &T) {
    fn hashed(&self) -> u64 {
        self.0
    }
    fn value(&self) -> &T {
        self.1
    }
}
impl<'a, T: 'a> Borrow<dyn Probe<T> + 'a> for Keyed<T> {
    fn borrow(&self) -> &(dyn Probe<T> + 'a) {
        self
    }
}
impl<T> Hash for dyn Probe<T> + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hashed())
    }
}
impl<T: Eq> PartialEq for dyn Probe<T> + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.hashed() == other.hashed()
            && (core::ptr::eq(self.value(), other.value()) || self.value() == other.value())
    }
}
impl<T: Eq> Eq for dyn Probe<T> + '_ {}
impl<T> Default for Interner<T> {
    fn default() -> Self {
        Self {
            by_value: FastMap::default(),
            values: Vec::new(),
            free: Vec::new(),
        }
    }
}
impl<T: Eq + Hash> Interner<T> {
    /// Interns `value` by reference, cloning only on a miss.
    pub fn intern_ref(&mut self, value: &T) -> u32
    where
        T: Clone,
    {
        let mut hasher = crate::FastHasher::default();
        value.hash(&mut hasher);
        let hash = hasher.finish();
        let probe: &dyn Probe<T> = &(hash, value);
        if let Some(&id) = self.by_value.get(probe) {
            self.retain(id);
            return id;
        }
        self.intern_hashed(value.clone(), hash)
    }
    pub fn intern(&mut self, value: T) -> u32 {
        let mut hasher = crate::FastHasher::default();
        value.hash(&mut hasher);
        self.intern_hashed(value, hasher.finish())
    }
    /// Interns `value` under `hash`, which every value equal to it is
    /// offered under.
    pub fn intern_hashed(&mut self, value: T, hash: u64) -> u32 {
        let probe: &dyn Probe<T> = &(hash, &value);
        if let Some(&id) = self.by_value.get(probe) {
            self.retain(id);
            return id;
        }
        let key = Keyed {
            hash,
            value: Rc::new(value),
        };
        let id = if let Some(id) = self.free.pop() {
            self.values[id as usize] = Some((key.clone(), 1));
            id
        } else {
            let id = u32::try_from(self.values.len()).expect("interner exhausted");
            self.values.push(Some((key.clone(), 1)));
            id
        };
        self.by_value.insert(key, id);
        id
    }
    #[inline]
    pub fn get(&self, id: u32) -> Option<&T> {
        self.values
            .get(id as usize)
            .and_then(|slot| slot.as_ref().map(|(key, _)| key.value.as_ref()))
    }
    #[inline]
    pub fn retain(&mut self, id: u32) {
        self.values
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .expect("unknown interned value")
            .1 += 1;
    }
    #[inline]
    pub fn release(&mut self, id: u32) -> bool {
        let slot = self
            .values
            .get_mut(id as usize)
            .expect("unknown interned value");
        let (_, refs) = slot.as_mut().expect("unknown interned value");
        *refs -= 1;
        if *refs > 0 {
            return false;
        }
        let (key, _) = slot.take().unwrap();
        self.by_value.remove(&key);
        self.free.push(id);
        true
    }
}
#[derive(Default)]
pub struct SpaceInterner(Interner<ConstraintSpace>);
impl SpaceInterner {
    pub fn intern(&mut self, value: &ConstraintSpace, deps: &SubtreeDeps) -> SpaceId {
        SpaceId(self.0.intern(value.normalize(deps)))
    }
    pub fn intern_normalized(&mut self, value: &ConstraintSpace) -> SpaceId {
        SpaceId(self.0.intern_ref(value))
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
