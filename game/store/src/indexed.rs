//! Ordered rows with stable slots until removal, for checked batch publication.
mod bands;
use bands::Bands;
use exact_game_data::{Data, Writer};

/// The key of a look instance: any `Data + Eq` value, or a `str`.
pub trait Key {
    #[doc(hidden)]
    fn write(&self, w: &mut Writer);
}

impl<T: Data + Eq> Key for T {
    fn write(&self, w: &mut Writer) {
        self.encode(w);
    }
}

impl Key for str {
    fn write(&self, w: &mut Writer) {
        w.str(self);
    }
}

/// A located slot survives insertions and changes to other rows. Removal ends
/// its lifetime; callers finish a batch of slot writes before removing rows.
pub struct Indexed<K, V> {
    index: Bands<K>,
    epoch: u64,
    added: usize,
    removed: usize,
    preparing: bool,
    #[cfg(debug_assertions)]
    searches: std::cell::Cell<u64>,
    values: Vec<Option<V>>,
    free: Vec<usize>,
}
impl<K: Ord + Clone, V> Default for Indexed<K, V> {
    fn default() -> Self {
        Self::new()
    }
}
impl<K: Ord + Clone, V> Indexed<K, V> {
    pub fn new() -> Self {
        Self::partitioned(|_| 0)
    }
    /// Keys in an earlier band must sort before all keys in a later band.
    /// Arrivals receive their published neighbours within the same band.
    pub fn partitioned(band: fn(&K) -> u64) -> Self {
        Self {
            index: Bands::new(band),
            epoch: 0,
            preparing: false,
            added: 0,
            removed: 0,
            #[cfg(debug_assertions)]
            searches: Default::default(),
            values: Vec::new(),
            free: Vec::new(),
        }
    }
    fn searched<'a, T>(
        &'a self,
        key: &K,
        find: impl FnOnce(&'a crate::PreparedMap<K, usize>) -> Option<T>,
    ) -> Option<T> {
        #[cfg(debug_assertions)]
        let directory = self.index.comparisons();
        let page = self.index.read(key);
        #[cfg(debug_assertions)]
        let before = page.map_or(0, |p| p.comparisons());
        let found = page.and_then(find);
        #[cfg(debug_assertions)]
        self.searches.set(
            self.searches
                .get()
                .saturating_add(self.index.comparisons() - directory)
                .saturating_add(page.map_or(0, |p| p.comparisons()) - before),
        );
        found
    }
    pub fn locate(&self, key: &K) -> Option<usize> {
        self.searched(key, |page| page.get(key).copied())
    }
    pub fn searches(&self) -> u64 {
        #[cfg(debug_assertions)]
        return self.searches.get();
        #[cfg(not(debug_assertions))]
        0
    }
    /// Probes a retained slot; removal leaves it empty until reuse.
    pub fn probe(&self, slot: usize) -> Option<&V> {
        #[cfg(debug_assertions)]
        self.searches.set(self.searches.get().saturating_add(1));
        self.values.get(slot)?.as_ref()
    }
    pub fn at(&self, slot: usize) -> &V {
        self.values[slot].as_ref().expect("a live indexed slot")
    }
    pub fn at_mut(&mut self, slot: usize) -> &mut V {
        self.values[slot].as_mut().expect("a live indexed slot")
    }
    pub fn get(&self, key: &K) -> Option<&V> {
        self.locate(key).map(|slot| self.at(slot))
    }
    pub fn prepare(&mut self) {
        self.epoch += 1;
        self.preparing = true;
        self.added = 0;
        self.removed = 0;
    }
    pub fn prepare_insert(&mut self, key: K) -> usize {
        let slot = self.reserve_slot();
        self.index
            .edit((self.index.key)(&key))
            .insert(self.epoch, key, slot);
        slot
    }
    /// Whether a sorted arrival is large enough to walk the published index.
    pub fn dense_arrival(&self, count: usize) -> bool {
        crate::PreparedMap::<K, usize>::dense_arrival(self.index.len, count)
    }

    /// Locates a strictly increasing run as the first edit after `prepare`.
    /// Refuses a batch with individual edits already staged. The callback sees
    /// the reserved slot, whether the old row is present,
    /// and the adjacent published rows that can own another look of its key.
    pub fn locate_arrivals<'a>(
        &mut self,
        count: usize,
        keys: impl Iterator<Item = &'a K>,
        mut found: impl FnMut(&K, usize, bool, Option<(&K, &V)>, Option<(&K, &V)>),
    ) where
        K: 'a,
    {
        assert!(
            self.added == 0 && self.removed == 0,
            "locate arrivals before individual edits"
        );
        let values = &self.values;
        let free = &self.free;
        let mut added = 0;
        let band = self.index.key;
        let mut keys = keys.peekable();

        while let Some(&first) = keys.peek() {
            let id = band(first);
            #[cfg(debug_assertions)]
            let directory = self.index.comparisons();
            let in_band = std::iter::from_fn(|| keys.next_if(|k| band(k) == id));
            let work = self.index.edit(id).locate_arrivals(
                self.epoch,
                count.min(256),
                in_band,
                |key, before, next, equal| {
                    let slot = if equal {
                        next.unwrap().1
                    } else {
                        let slot = Self::insertion_slot(values.len(), free, added);
                        added += 1;
                        slot
                    };
                    let row = |slot: usize| values[slot].as_ref().expect("a published row is live");
                    found(
                        key,
                        slot,
                        equal,
                        before.map(|(k, s)| (k, row(s))),
                        next.map(|(k, s)| (k, row(s))),
                    );
                    slot
                },
            );
            #[cfg(debug_assertions)]
            self.searches.set(
                self.searches
                    .get()
                    .saturating_add(work + self.index.comparisons() - directory),
            );
            #[cfg(not(debug_assertions))]
            let _ = work;
        }
        self.added = added;
        // Keep room for the first sparse publications after a dense arrival.
        self.values
            .reserve(added.saturating_sub(free.len()).saturating_add(32));
    }
    fn insertion_slot(held: usize, free: &[usize], added: usize) -> usize {
        if added < free.len() {
            free[free.len() - added - 1]
        } else {
            held + added - free.len()
        }
    }
    fn reserve_slot(&mut self) -> usize {
        let slot = Self::insertion_slot(self.values.len(), &self.free, self.added);
        self.added += 1;
        self.values
            .reserve(self.added.saturating_sub(self.free.len()));
        slot
    }
    pub fn prepare_remove(&mut self, key: &K) -> Option<usize> {
        self.removed += 1;
        self.free.reserve(self.removed);
        let page = self.index.edit((self.index.key)(key));
        let slot = page.remove(self.epoch, key);
        page.contract(self.epoch, false);
        slot
    }
    pub fn publish_insert(&mut self, slot: usize, value: V) {
        if slot == self.values.len() {
            self.values.push(Some(value));
        } else {
            self.free.pop();
            self.values[slot] = Some(value);
        }
    }
    pub fn publish_remove(&mut self, slot: usize) -> V {
        self.free.push(slot);
        self.values[slot]
            .take()
            .expect("a prepared removal is live")
    }
    /// Brings the spare index level with the published one ([`PreparedMap::settle`]).
    pub fn settle(&mut self) {
        if !self.preparing {
            self.index.settle();
        }
    }
    /// Bands visited to commit prepared edits, including empty ones.
    #[cfg(debug_assertions)]
    pub fn committed_band_visits(&self) -> u64 {
        self.index.visits
    }
    pub fn take_replayed(&mut self) -> u64 {
        self.index.take_replayed()
    }
    pub fn publish(&mut self) {
        self.index.commit(self.epoch);
        self.preparing = false;
    }
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.index.iter().map(|(key, slot)| (key, self.at(*slot)))
    }
    /// Returns the first published row whose key is at least `key`.
    pub fn lower_bound(&self, key: &K) -> Option<(&K, &V)> {
        let (found, slot) = self
            .searched(key, |page| page.lower_bound(key))
            .or_else(|| self.index.following(key))?;
        Some((found, self.at(*slot)))
    }
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.index.iter().map(|(k, _)| k)
    }
    pub fn len(&self) -> usize {
        self.index.len
    }
    pub fn is_empty(&self) -> bool {
        self.index.len == 0
    }
    pub fn clear(&mut self) {
        *self = Self::partitioned(self.index.key);
    }
}
impl<K: Ord + Clone, V: Clone> Clone for Indexed<K, V> {
    fn clone(&self) -> Self {
        Self {
            index: self.index.clone(),
            epoch: self.epoch,
            preparing: self.preparing,
            added: self.added,
            removed: self.removed,
            values: self.values.clone(),
            free: self.free.clone(),
            #[cfg(debug_assertions)]
            searches: self.searches.clone(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    impl<K: Ord + Clone, V> Indexed<K, V> {
        pub fn insert(&mut self, key: K, value: V) {
            if let Some(slot) = self.locate(&key) {
                self.values[slot] = Some(value);
                return;
            }
            self.prepare();
            let slot = self.prepare_insert(key);
            self.publish_insert(slot, value);
            self.publish();
        }
        pub fn remove(&mut self, key: &K) -> Option<V> {
            self.prepare();
            let slot = self.prepare_remove(key)?;
            let value = self.publish_remove(slot);
            self.publish();
            Some(value)
        }
    }

    #[test]
    fn located_rows_survive_growth_and_neighbor_removal() {
        let mut rows = Indexed::new();
        rows.insert(4, 40);
        let slot = rows.locate(&4).unwrap();
        for key in 5..1000 {
            rows.insert(key, key * 10);
        }
        rows.remove(&5);
        *rows.at_mut(slot) = 41;
        assert_eq!(rows.get(&4), Some(&41));
        assert_eq!(rows.keys().next(), Some(&4));
    }

    #[test]
    #[cfg(debug_assertions)]
    fn sparse_arrivals_after_a_merge_leave_the_row_storage_in_place() {
        for n in [128, 1024] {
            for packed in [false, true] {
                let mut rows = Indexed::new();
                let keys: Vec<_> = (0..n).collect();
                rows.prepare();
                rows.locate_arrivals(n, keys.iter(), |_, _, _, _, _| {});
                for key in 0..n {
                    rows.publish_insert(key, key);
                }
                rows.publish();
                rows.settle();
                if packed {
                    rows.values.shrink_to_fit();
                }
                let capacity = rows.values.capacity();
                for key in n..n + 8 {
                    rows.insert(key, key);
                    rows.settle();
                }
                assert_eq!(rows.values.capacity() != capacity, packed, "{n} held");
                assert_eq!(rows.get(&(n + 7)), Some(&(n + 7)));
            }
        }
    }

    #[test]
    fn arrivals_reuse_free_slots_without_overwriting_a_pending_retirement() {
        let mut rows = Indexed::new();
        for i in 0..64 {
            rows.insert(i, i);
        }
        let reusable = rows.locate(&0).unwrap();
        let retiring = rows.locate(&1).unwrap();
        rows.remove(&0);
        rows.prepare();
        let keys: Vec<_> = (64..128).collect();
        let mut arrivals = Vec::new();
        rows.locate_arrivals(keys.len(), keys.iter(), |key, slot, exists, _, _| {
            assert!(!exists);
            arrivals.push((*key, slot));
        });
        assert_eq!(rows.prepare_remove(&1), Some(retiring));
        assert_eq!(arrivals[0].1, reusable);
        assert!(arrivals.iter().all(|(_, slot)| *slot != retiring));
        assert_eq!(rows.get(&1), Some(&1));
        assert_eq!(rows.get(&64), None);
        for (key, slot) in arrivals {
            rows.publish_insert(slot, key);
        }
        assert_eq!(rows.publish_remove(retiring), 1);
        rows.publish();
        rows.settle();
        assert_eq!(rows.get(&1), None);
        assert_eq!(rows.get(&64), Some(&64));
        assert!(rows
            .iter()
            .map(|(k, v)| (*k, *v))
            .eq((2..128).map(|k| (k, k))));
    }
}

#[cfg(all(test, debug_assertions))]
mod bands_test;
