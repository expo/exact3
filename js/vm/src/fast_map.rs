//! Deterministic non-cryptographic hash map and runtime property/atom caches.
//! All entries live outside the snapshot image and rebuild deterministically.
use crate::{shape::ShapeId, HandleKind as K, JsValue as V};
use std::{
    collections::HashMap,
    hash::{BuildHasher, Hasher},
    sync::Arc,
};

#[derive(Clone, Copy, Default)]
pub(crate) struct FxHasher(u64);

const FX_K: u64 = 0x517c_c1b7_2722_0a95;

impl FxHasher {
    #[inline(always)]
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(FX_K);
    }
}

impl Hasher for FxHasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let (head, tail) = bytes.split_at(8);
            self.mix(u64::from_le_bytes(head.try_into().unwrap()));
            bytes = tail;
        }
        if bytes.len() >= 4 {
            let (head, tail) = bytes.split_at(4);
            self.mix(u64::from(u32::from_le_bytes(head.try_into().unwrap())));
            bytes = tail;
        }
        for &b in bytes {
            self.mix(u64::from(b));
        }
    }
    #[inline(always)]
    fn write_u32(&mut self, i: u32) {
        self.mix(u64::from(i));
    }
    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        self.mix(i);
    }
    #[inline(always)]
    fn write_usize(&mut self, i: usize) {
        self.mix(i as u64);
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct FxBuildHasher;

impl BuildHasher for FxBuildHasher {
    type Hasher = FxHasher;
    #[inline(always)]
    fn build_hasher(&self) -> FxHasher {
        FxHasher(0)
    }
}

pub(crate) type FastMap<K, V> = HashMap<K, V, FxBuildHasher>;

/// Bit 31 set distinguishes a symbol handle id from an interned string atom.
pub(crate) const SYMBOL_ATOM_BIT: u32 = 1 << 31;
/// Sentinel slot offset for a cached absent lookup.
pub(crate) const CACHE_ABSENT: usize = usize::MAX;
/// Cap on derived cache entries to bound native memory.
const CACHE_LIMIT: usize = 65_536;

#[derive(Clone, Copy)]
pub(crate) struct DynGetSlot {
    /// `V::NULL` = own object, `V::UNDEFINED` = absent, else prototype owner `K::Object`.
    pub(crate) owner: V,
    pub(crate) offset: usize,
    pub(crate) fuel: u64,
    pub(crate) is_dict: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct AddPropSlot {
    pub(crate) next_shape: ShapeId,
    pub(crate) fuel: u64,
}

/// Runtime-only interned property key atoms and O(1) shape/dictionary caches.
#[derive(Default)]
pub(crate) struct PropertyCaches {
    by_bytes: FastMap<Arc<[u8]>, u32>,
    next_atom: u32,
    /// Constant pool index -> string atom id (u32::MAX if not a string constant).
    pub(crate) constant_atoms: Vec<u32>,
    /// String handle id -> atom id + 1 (0 if not yet cached).
    pub(crate) string_atoms: Vec<u32>,
    /// `(shape_id, key_atom) -> (slot_or_absent, cold_walk_fuel)`.
    pub(crate) shape_slots: FastMap<(u32, u32), (usize, u64)>,
    /// `(parent_shape_id, key_atom) -> next_shape_id`.
    pub(crate) shape_edges: FastMap<(u32, u32), ShapeId>,
    /// `(dict_obj_id, key_atom) -> (slot_or_absent, cold_scan_fuel)`.
    pub(crate) dict_slots: FastMap<(u32, u32), (usize, u64)>,
    /// Presence bitmap of dictionary handle ids currently cached in `dict_slots`.
    dict_present: Vec<u64>,
    /// `(own_shape_id, proto_bits, key_atom) -> resolved slot or absence`.
    pub(crate) dyn_get: FastMap<(u32, u64, u32), DynGetSlot>,
    /// `(own_shape_id, proto_bits, key_atom) -> transition target when adding property`.
    pub(crate) add_prop: FastMap<(u32, u64, u32), AddPropSlot>,
    /// `constructor_bits -> (prototype_obj, fuel)` for ordinary `instanceof`.
    pub(crate) instanceof_cache: FastMap<u64, (V, u64)>,
    /// Own object handle ids whose mutation invalidates `instanceof_cache`.
    instanceof_watched: Vec<u32>,
    /// Interned atom id of `"length"`, populated on program load.
    pub(crate) length_atom: u32,
}

impl PropertyCaches {
    #[inline]
    pub(crate) fn intern_bytes(&mut self, bytes: &[u8]) -> u32 {
        if let Some(&id) = self.by_bytes.get(bytes) {
            return id;
        }
        if self.next_atom >= SYMBOL_ATOM_BIT - 1 {
            self.by_bytes.clear();
            self.string_atoms.clear();
            self.shape_slots.clear();
            self.shape_edges.clear();
            self.dict_slots.clear();
            self.dict_present.clear();
            self.dyn_get.clear();
            self.add_prop.clear();
            self.next_atom = 0;
        }
        let id = self.next_atom;
        self.next_atom += 1;
        self.by_bytes.insert(Arc::from(bytes), id);
        id
    }

    pub(crate) fn populate_constants(&mut self, constants: &[crate::verify::Literal]) {
        self.length_atom = self.intern_bytes(b"length");
        self.constant_atoms.clear();
        self.constant_atoms.reserve(constants.len());
        for lit in constants {
            let atom = match lit {
                crate::verify::Literal::String(bytes) => self.intern_bytes(bytes),
                crate::verify::Literal::Word(_) => u32::MAX,
            };
            self.constant_atoms.push(atom);
        }
    }

    #[inline(always)]
    pub(crate) fn symbol_atom(v: V) -> Option<u32> {
        let id = v.handle_id(K::Symbol)?;
        (id < SYMBOL_ATOM_BIT).then_some(id | SYMBOL_ATOM_BIT)
    }

    #[inline(always)]
    pub(crate) fn cached_string_atom(&self, id: u32) -> Option<u32> {
        let slot = *self.string_atoms.get(id as usize)?;
        (slot != 0).then_some(slot - 1)
    }

    #[inline]
    pub(crate) fn cache_string_atom(&mut self, id: u32, atom: u32) {
        let idx = id as usize;
        if idx >= self.string_atoms.len() {
            self.string_atoms.resize(idx + 1, 0);
        }
        self.string_atoms[idx] = atom + 1;
    }

    #[inline]
    pub(crate) fn clear_string_atom(&mut self, id: u32) {
        if let Some(slot) = self.string_atoms.get_mut(id as usize) {
            *slot = 0;
        }
    }

    #[inline]
    pub(crate) fn record_shape_slot(&mut self, shape: u32, atom: u32, slot: usize, fuel: u64) {
        if self.shape_slots.len() >= CACHE_LIMIT {
            self.shape_slots.clear();
        }
        self.shape_slots.insert((shape, atom), (slot, fuel));
    }

    #[inline]
    pub(crate) fn record_shape_edge(&mut self, parent: u32, atom: u32, next: ShapeId) {
        if self.shape_edges.len() >= CACHE_LIMIT {
            self.shape_edges.clear();
        }
        self.shape_edges.insert((parent, atom), next);
    }

    #[inline]
    pub(crate) fn record_dict_slot(&mut self, obj_id: u32, atom: u32, slot: usize, fuel: u64) {
        if self.dict_slots.len() >= CACHE_LIMIT {
            self.dict_slots.clear();
            self.dict_present.clear();
        }
        let word = (obj_id as usize) >> 6;
        if word >= self.dict_present.len() {
            self.dict_present.resize(word + 1, 0);
        }
        self.dict_present[word] |= 1u64 << (obj_id & 63);
        self.dict_slots.insert((obj_id, atom), (slot, fuel));
    }

    #[inline(always)]
    pub(crate) fn invalidate_dict(&mut self, obj_id: u32) {
        let word = (obj_id as usize) >> 6;
        if self
            .dict_present
            .get(word)
            .is_some_and(|&bits| bits & (1u64 << (obj_id & 63)) != 0)
        {
            self.dict_slots.clear();
            self.dict_present.clear();
            self.dyn_get.clear();
        }
    }

    pub(crate) fn clear_dicts(&mut self) {
        if !self.dict_slots.is_empty() {
            self.dict_slots.clear();
            self.dict_present.clear();
        }
        self.dyn_get.clear();
        self.add_prop.clear();
        self.clear_instanceof();
    }

    pub(crate) fn forget_shapes(&mut self) {
        self.shape_slots.clear();
        self.shape_edges.clear();
        self.dyn_get.clear();
        self.add_prop.clear();
    }

    #[inline]
    pub(crate) fn clear_proto_caches(&mut self) {
        if !self.dyn_get.is_empty() {
            self.dyn_get.clear();
        }
        if !self.add_prop.is_empty() {
            self.add_prop.clear();
        }
        self.clear_instanceof();
    }

    #[inline]
    pub(crate) fn record_dyn_get(&mut self, key: (u32, u64, u32), slot: DynGetSlot) {
        if self.dyn_get.len() >= CACHE_LIMIT {
            self.dyn_get.clear();
        }
        self.dyn_get.insert(key, slot);
    }

    #[inline]
    pub(crate) fn record_add_prop(&mut self, key: (u32, u64, u32), slot: AddPropSlot) {
        if self.add_prop.len() >= CACHE_LIMIT {
            self.add_prop.clear();
        }
        self.add_prop.insert(key, slot);
    }

    #[inline]
    pub(crate) fn record_instanceof(
        &mut self,
        target_bits: u64,
        proto: V,
        fuel: u64,
        watched: &[u32],
    ) {
        if self.instanceof_cache.len() >= 256 {
            self.clear_instanceof();
        }
        self.instanceof_cache.insert(target_bits, (proto, fuel));
        for &id in watched {
            if !self.instanceof_watched.contains(&id) {
                self.instanceof_watched.push(id);
            }
        }
    }

    #[inline(always)]
    pub(crate) fn note_object_write(&mut self, obj_id: u32) {
        if !self.instanceof_watched.is_empty() && self.instanceof_watched.contains(&obj_id) {
            self.clear_instanceof();
        }
    }

    #[inline]
    pub(crate) fn clear_instanceof(&mut self) {
        if !self.instanceof_cache.is_empty() {
            self.instanceof_cache.clear();
            self.instanceof_watched.clear();
        }
    }
}
