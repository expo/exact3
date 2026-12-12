//! Paged resources and deterministic keyed access (LLP 1183 D4).
use crate::data::{Data, DecodeError, Field, Hasher, Reader, Record, SavedField, Shape, Writer};
use crate::paged_index::Index;
use crate::{Registration, Resource};
pub use exact_game_store::{PagedDifference, PagedMut, PagedPage, PagedVec};

/// Supplies a content hash and retained difference covering every saved field.
pub trait PagedResource: Resource {
    fn paged_hash(&self, cached: bool) -> u64;
    /// The first differing saved field, with its index or key, from retained roots.
    fn paged_difference(&self, other: &Self) -> Option<PagedDifference>;
}
pub(crate) type PagedDiff =
    fn(&dyn crate::AnyResource, &dyn crate::AnyResource) -> Option<PagedDifference>;
pub(crate) type PagedOps = (u64, PagedHash, PagedDiff, PagedCheck);
type PagedCheck = fn(&Registration) -> Result<(), crate::SimError>;
pub(crate) type PagedHash = fn(&dyn crate::AnyResource, bool) -> u64;
impl Registration {
    /// Registers paged operations; refuses unlisted, duplicate, or content declarations.
    pub fn paged<R: PagedResource>(mut self) -> Self {
        let hash: PagedHash =
            |v, cached| v.as_any().downcast_ref::<R>().unwrap().paged_hash(cached);
        let diff: PagedDiff = |a, b| {
            a.as_any()
                .downcast_ref::<R>()
                .unwrap()
                .paged_difference(b.as_any().downcast_ref::<R>().unwrap())
        };
        self.paged.push((R::ID, hash, diff, check));
        self
    }
}

fn check(registration: &Registration) -> Result<(), crate::SimError> {
    for (i, (id, ..)) in registration.paged.iter().enumerate() {
        if !registration
            .lists
            .iter()
            .flat_map(|list| list.resources)
            .any(|r| r.id == *id)
            || registration.content.contains(id)
            || registration.paged[..i]
                .iter()
                .any(|(other, ..)| other == id)
        {
            return Err(crate::SimError::Shape { what: "paged resource declaration invalid; register its list and declare it paged once, without content" });
        }
    }
    Ok(())
}

/// A canonical map with logarithmic lookup; structural writes poison on unwind.
///
/// Its entries are rows in pages, found by a directory of their keys. Where
/// the value is nothing (a zero-sized type: the map is a set), the directory
/// is the whole map, its nodes the pages, and no rows are kept or linked.
pub struct PagedMap<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> {
    poisoned: bool,
    #[cfg(debug_assertions)]
    fault: Option<MapFault>,
    index: Index<K>,
    rows: Option<PagedVec<Entry<K, V>>>,
    /// A set's one value, once one is inserted.
    unit: Option<V>,
}
/// Structural faults retained by the paged map checks.
#[cfg(debug_assertions)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MapFault {
    ForgetPoison,
    KeepVacancies,
    Allocation,
    ShareRows,
    TouchedSlots,
    IdentityEq,
    MarkChanges,
    WalkAll,
    RangeFromFirst,
    RangeSeeksEachLeaf,
    ChangesUnaligned,
}
impl<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> Clone for PagedMap<K, V> {
    fn clone(&self) -> Self {
        self.check();
        Self {
            poisoned: false,
            #[cfg(debug_assertions)]
            fault: None,
            index: self.index.clone(),
            rows: self.rows.clone(),
            unit: self.unit,
        }
    }
}
impl<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> PartialEq for PagedMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.check();
        other.check();
        if self.fault_is(5) {
            return self.rows == other.rows;
        }
        if self.len() != other.len() {
            return false;
        }
        let mut equal = true;
        self.changes(other, |_| equal = false);
        equal
    }
}
impl<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> Default for PagedMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}
impl<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> PagedMap<K, V> {
    pub fn new() -> Self {
        Self {
            poisoned: false,
            #[cfg(debug_assertions)]
            fault: None,
            index: Index::new(),
            rows: (!Self::SET).then(PagedVec::keyed),
            unit: None,
        }
    }
    /// Whether the value is nothing, so the directory is the whole map.
    const SET: bool = std::mem::size_of::<V>() == 0;
    /// The rows, where the value is something.
    fn rows(&self) -> &PagedVec<Entry<K, V>> {
        self.rows.as_ref().expect("a map with values keeps rows")
    }
    fn rows_mut(&mut self) -> &mut PagedVec<Entry<K, V>> {
        self.rows.as_mut().expect("a map with values keeps rows")
    }
    /// The entry of a key the directory holds at `slot`.
    fn at<'a>(&'a self, key: &'a K, slot: u32) -> (&'a K, &'a V) {
        match Self::SET {
            true => (key, self.unit.as_ref().expect("a set's value")),
            false => {
                let entry = self.rows().get(slot).unwrap();
                (&entry.key, &entry.value)
            }
        }
    }
    fn check(&self) {
        assert!(
            !self.poisoned || self.fault_is(0),
            "the paged map is poisoned by an unwound mutation; open a checkpoint"
        );
    }
    fn fault_is(&self, _n: u8) -> bool {
        #[cfg(debug_assertions)]
        {
            self.fault.map(|f| f as u8) == Some(_n)
        }
        #[cfg(not(debug_assertions))]
        false
    }
    #[cfg(debug_assertions)]
    pub fn inject(&mut self, fault: MapFault) {
        self.fault = Some(fault);
        let Some(rows) = &mut self.rows else {
            return;
        };
        match fault {
            MapFault::IdentityEq => rows.inject(exact_game_store::PagedFault::IdentityEq),
            MapFault::MarkChanges => rows.inject(exact_game_store::PagedFault::MarkChanges),
            MapFault::WalkAll => rows.inject(exact_game_store::PagedFault::WalkAll),
            _ => {}
        }
    }
    #[cfg(debug_assertions)]
    pub fn storage_rows(&self) -> u32 {
        self.rows
            .as_ref()
            .map_or(self.len() as u32, |rows| rows.len())
    }
    pub fn len(&self) -> usize {
        self.check();
        self.index.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Whether `key` is present in the map; refuses access if the map is poisoned (LLP 1183.020 P3).
    pub fn contains_key(&self, key: &K) -> bool {
        self.check();
        self.index.get(key).is_some()
    }
    pub fn get(&self, key: &K) -> Option<&V> {
        self.check();
        let (key, slot) = self.index.get(key)?;
        Some(self.at(key, *slot).1)
    }
    /// Mutates the value for `key` in place without a second directory lookup (LLP 1183.020 P3).
    /// Returns `false` if `key` is absent. Preserves zero-sized set semantics, CoW page
    /// isolation, cached-hash invalidation, and unwind poisoning across both key comparisons
    /// and the mutation closure.
    pub fn update(&mut self, key: &K, f: impl FnOnce(&mut V)) -> bool {
        self.check();
        self.poisoned = true;
        let found = self.index.get(key).map(|(_, slot)| *slot);
        let Some(at) = found else {
            self.poisoned = false;
            return false;
        };
        if Self::SET {
            f(self.unit.as_mut().expect("a set's value"));
        } else {
            let mut guard = self.rows_mut().get_mut(at).unwrap();
            f(&mut guard.value);
        }
        self.poisoned = false;
        true
    }
    /// Updates an existing entry in place (returning `true`), or evaluates `initial`
    /// outside the poison window and inserts it (returning `false`) (LLP 1183.020 P3).
    pub fn upsert(
        &mut self,
        key: K,
        initial: impl FnOnce() -> V,
        update: impl FnOnce(&mut V),
    ) -> bool {
        self.check();
        if self.update(&key, update) {
            return true;
        }
        let value = initial();
        self.insert(key, value);
        false
    }
    /// Retains only entries for which `pred` returns `true` (LLP 1183.020 P3).
    /// Evaluates `pred` across all entries before mutating so a panicking predicate
    /// leaves the map intact and unpoisoned.
    pub fn retain(&mut self, mut pred: impl FnMut(&K, &V) -> bool) {
        self.check();
        let to_remove: Vec<K> = self
            .iter()
            .filter_map(|(k, v)| (!pred(k, v)).then_some(*k))
            .collect();
        for key in to_remove {
            self.remove(&key);
        }
    }
    /// The entry a key finds, with the key as it was inserted: `K`'s order may read
    /// less of a key than its encoding holds.
    fn stored(&self, key: &K) -> Option<Entry<K, V>> {
        let (key, slot) = self.index.get(key)?;
        let (&key, &value) = self.at(key, *slot);
        Some(Entry { key, value })
    }
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.check();
        self.poisoned = true;
        let old = self.insert_row(key, value);
        self.poisoned = false;
        old
    }
    fn insert_row(&mut self, key: K, value: V) -> Option<V> {
        let next = self.rows.as_ref().map_or(0, |rows| rows.len());
        if let Some(at) = self.index.insert_if_absent(key, next) {
            Some(match Self::SET {
                true => self.unit.replace(value).expect("a set's value"),
                false => std::mem::replace(&mut self.rows_mut().get_mut(at).unwrap().value, value),
            })
        } else {
            assert!(!self.fault_is(2), "seeded allocation failure");
            let _shared = self.fault_is(3).then(|| self.rows.clone());
            match Self::SET {
                true => self.unit = Some(value),
                false => self.rows_mut().push(Entry { key, value }),
            }
            None
        }
    }
    fn remove_slot(&mut self, stored: K, at: u32) -> V {
        if Self::SET {
            return *self.at(&stored, at).1;
        }
        let _shared = self.fault_is(3).then(|| self.rows.clone());
        assert!(!self.fault_is(2), "seeded allocation failure");
        if self.fault_is(1) {
            let value = *self.at(&stored, at).1;
            self.rows_mut().erase(at);
            return value;
        }
        let (removed, moved) = self.rows_mut().swap_remove_pair(at).unwrap();
        if let Some(tail) = moved {
            self.index.update_slot(&tail.key, at);
        }
        removed.value
    }
    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.check();
        self.poisoned = true;
        let old = self
            .index
            .remove_entry(key)
            .map(|(stored, at)| self.remove_slot(stored, at));
        self.poisoned = false;
        old
    }
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries(None)
    }
    /// The least key in the map, if any.
    pub fn first_key(&self) -> Option<&K> {
        self.check();
        self.index.first_key()
    }
    /// Removes and returns the least entry when `pred` accepts its key, leaving
    /// the map untouched otherwise.
    pub fn pop_first_if(&mut self, pred: impl FnOnce(&K) -> bool) -> Option<(K, V)> {
        self.check();
        if !pred(self.index.first_key()?) {
            return None;
        }
        self.poisoned = true;
        let popped = self.index.pop_first().map(|(stored, at)| {
            let value = self.remove_slot(stored, at);
            (stored, value)
        });
        self.poisoned = false;
        popped
    }
    fn entries(&self, from: Option<&K>) -> impl Iterator<Item = (&K, &V)> {
        self.check();
        self.index
            .range(from, self.fault_is(9))
            .map(|(key, slot)| self.at(key, *slot))
    }
    /// The entries from the first key at or after `from`, in ascending key order,
    /// each with its key as it was inserted. It finds the first from the
    /// directory's root and walks on along the directory's leaves, so reading
    /// `k` entries costs one search and `k` steps, allocates nothing, and reads
    /// nothing before `from`.
    pub fn range(&self, from: &K) -> impl Iterator<Item = (&K, &V)> + '_ {
        self.entries((!self.fault_is(8)).then_some(from))
    }
    /// The wrapping sum of each entry's hash (its key and value as a save
    /// writes them), kept by page until a write unless `cached` is false.
    pub fn digest(&self, cached: bool) -> u64 {
        self.check();
        if !Self::SET {
            return self.rows().digest(cached);
        }
        let (mut w, value) = (Writer::new(), self.unit);
        self.index.digest(cached, &mut |&key| {
            w.clear();
            Entry {
                key,
                value: value.expect("a set's value"),
            }
            .encode(&mut w);
            let mut hash = Hasher::new();
            hash.bytes(w.as_bytes());
            hash.finish()
        })
    }
    /// Visits exactly the keys whose stored entry (the key and the value, as a save
    /// writes them) differs or is missing on one side, in ascending key order, each as
    /// `self` stores it, or as `before` does where `self` has none. Candidates come
    /// from unshared pages; physical slot changes alone are invisible.
    pub fn changes(&self, before: &Self, mut visit: impl FnMut(K)) {
        self.check();
        before.check();
        let (mut a, mut b) = (Writer::new(), Writer::new());
        let mut compare = |now: Option<Entry<K, V>>, was: Option<Entry<K, V>>| {
            #[cfg(debug_assertions)]
            self.work().add(exact_game_store::Count::RowMarksProbed, 1);
            a.clear();
            b.clear();
            now.encode(&mut a);
            was.encode(&mut b);
            if self.fault_is(4) || self.fault_is(6) || a.as_bytes() != b.as_bytes() {
                visit(now.or(was).unwrap().key);
            }
        };
        if Self::SET {
            let walk_all =
                self.fault_is(7) || (self.fault_is(10) && self.depth() != before.depth());
            let entry =
                |key: Option<K>, unit| key.zip(unit).map(|(key, value)| Entry { key, value });
            self.index
                .changes(&before.index, !walk_all, &mut |now, was| {
                    compare(entry(now, self.unit), entry(was, before.unit));
                });
            return;
        }
        let (rows, was) = (self.rows(), before.rows());
        let mut keys = Vec::new();
        rows.changes(was, |i| {
            for row in [rows.get(i), was.get(i)].into_iter().flatten() {
                keys.push(row.key);
            }
        });
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            compare(self.stored(&key), before.stored(&key));
        }
    }
    /// The first differing key in canonical order; retained rows skip shared subtrees.
    pub fn first_difference(&self, other: &Self, field: Vec<u32>) -> Option<PagedDifference> {
        let mut first = None;
        self.changes(other, |key| {
            first.get_or_insert(key);
        });
        let key = first?;
        let (a, b) = (self.stored(&key), other.stored(&key));
        Some(PagedDifference::keyed(
            field,
            (
                a.as_ref().map_or(&key, |entry| &entry.key),
                a.as_ref().map(|entry| &entry.value),
            ),
            (
                b.as_ref().map_or(&key, |entry| &entry.key),
                b.as_ref().map(|entry| &entry.value),
            ),
        ))
    }
    /// The nodes on a path from its directory's root to a leaf: the pages a
    /// write copies where a checkpoint shares them all.
    #[doc(hidden)]
    pub fn depth(&self) -> usize {
        self.index.depth()
    }
    /// The counted work of its directory: [`PagedMap::work`] for a set.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn directory_work(&self) -> exact_game_store::Work {
        self.index.work.clone()
    }
    #[cfg(debug_assertions)]
    pub fn work(&self) -> exact_game_store::Work {
        self.rows
            .as_ref()
            .map_or(self.index.work.clone(), |rows| rows.work())
    }
}
impl<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> Data for PagedMap<K, V> {
    fn encode(&self, w: &mut Writer) {
        w.len(self.len());
        for (key, value) in self.iter() {
            key.encode(w);
            value.encode(w);
        }
    }
    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let mut out = Self::new();
        let mut last = None;
        for _ in 0..r.count()? {
            let at = r.position();
            let key = K::decode(r)?;
            if last.is_some_and(|last| last >= key) {
                return Err(DecodeError::Invalid {
                    at,
                    what: "paged keys must be unique and ascending; save the map in key order",
                });
            }
            out.insert(key, V::decode(r)?);
            last = Some(key);
        }
        Ok(out)
    }
    fn shape() -> Shape {
        Shape::Record(Record {
            id: MAP_ID,
            name: "PagedMap",
            fields: vec![Field {
                tag: 0,
                name: "entries",
                shape: Shape::Seq(Box::new(Entry::<K, V>::shape()), crate::data::Cap::NONE),
                default: None,
            }],
            retired: crate::data::Retired::default(),
        })
    }
}
impl<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> SavedField for PagedMap<K, V> {
    const INLINE: bool = false;
}
pub(crate) const MAP_ID: u64 = crate::data::fnv1a(b"exact.paged.map");
const ENTRY_ID: u64 = crate::data::fnv1a(b"exact.paged.entry");
/// The ids every paged map and its entries are written under, whatever their key
/// and value: a map's identity is its whole layout, which its entries' shapes say.
pub(crate) const SHARED_IDS: [u64; 2] = [MAP_ID, ENTRY_ID];

#[derive(Clone, Copy)]
struct Entry<K, V> {
    key: K,
    value: V,
}
impl<K: Data, V: Data> Data for Entry<K, V> {
    fn encode(&self, w: &mut Writer) {
        self.key.encode(w);
        self.value.encode(w);
    }
    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Self {
            key: K::decode(r)?,
            value: V::decode(r)?,
        })
    }
    fn shape() -> Shape {
        Shape::Record(Record {
            id: ENTRY_ID,
            name: "Entry",
            fields: vec![
                Field {
                    tag: 0,
                    name: "key",
                    shape: K::shape(),
                    default: None,
                },
                Field {
                    tag: 1,
                    name: "value",
                    shape: V::shape(),
                    default: None,
                },
            ],
            retired: crate::data::Retired::default(),
        })
    }
}

/// Sparse, CoW-friendly entity-keyed map resource (`PagedMap<Entity, V>`) (LLP 1183.020 P3).
pub type EntityMap<V> = PagedMap<exact_game_store::Entity, V>;

/// Removes every entry whose entity handle (index and generation) is no longer
/// live according to `alive`, returning how many entries were pruned (LLP 1183.020 P3).
pub fn prune_dead_entities<V: Data + Copy + 'static>(
    map: &mut EntityMap<V>,
    alive: impl Fn(exact_game_store::Entity) -> bool,
) -> usize {
    let before = map.len();
    map.retain(|entity, _| alive(*entity));
    before - map.len()
}

impl<V: Data + Copy + 'static> EntityMap<V> {
    /// Removes entries whose entity handle (index and generation) is no longer live in `world`.
    pub fn prune_dead(&mut self, world: &crate::Read<'_>) -> usize {
        prune_dead_entities(self, |entity| world.alive(entity))
    }
}

#[cfg(test)]
#[path = "../tests/paged/registration.rs"]
mod registration_tests;

mod stream;
