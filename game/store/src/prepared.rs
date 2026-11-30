//! An index prepared apart from its committed reader; commit only swaps storage.
use exact_game_data::{shared_sort_by_with, OrderedMap, SortScratch};

/// Edits a spare index and publishes it without allocation or comparison. After a
/// commit, [`PreparedMap::settle`] brings the spare level with what was published,
/// so the next edit costs only its own changes. An abandoned edit is rebuilt from
/// the committed index at the next edit.
pub struct PreparedMap<K, V> {
    current: OrderedMap<K, V>,
    next: OrderedMap<K, V>,
    changes: Vec<(K, Option<V>)>,
    arrivals: Vec<(K, V)>,
    arrival_epoch: u64,
    epoch: u64,
    editing: bool,
    rebuild: bool,
    peak: usize,
    #[cfg(debug_assertions)]
    replayed: u64,
}
impl<K: Ord, V> Default for PreparedMap<K, V> {
    fn default() -> Self {
        Self {
            current: OrderedMap::new(),
            next: OrderedMap::new(),
            changes: Vec::new(),
            arrivals: Vec::new(),
            arrival_epoch: 0,
            epoch: 0,
            editing: false,
            rebuild: false,
            peak: 0,
            #[cfg(debug_assertions)]
            replayed: 0,
        }
    }
}
impl<K: Ord, V> std::ops::Deref for PreparedMap<K, V> {
    type Target = OrderedMap<K, V>;
    fn deref(&self) -> &Self::Target {
        &self.current
    }
}
fn copied<K: Ord + Clone, V: Clone>(map: &OrderedMap<K, V>) -> OrderedMap<K, V> {
    let mut out = OrderedMap::new();
    out.merge_sorted(map, &[]);
    out
}
impl<K: Ord + Clone, V: Clone> Clone for PreparedMap<K, V> {
    fn clone(&self) -> Self {
        Self {
            current: copied(&self.current),
            next: copied(&self.current),
            peak: self.peak,
            ..Self::default()
        }
    }
}
impl<K: Ord + Clone, V: Clone> PreparedMap<K, V> {
    fn prepare(&mut self, epoch: u64) {
        if self.editing && self.epoch == epoch {
            return;
        }
        if self.editing {
            self.editing = false;
            self.rebuild = true;
        }
        self.settle();
        self.editing = true;
        self.epoch = epoch;
    }
    /// Brings the spare index level with the published one: the last batch's
    /// changes are replayed into it, or it is copied after a contraction or an
    /// abandoned edit. A settle a panic interrupts leaves the spare to be copied.
    pub fn settle(&mut self) {
        if self.editing {
            return;
        }
        let rebuild = std::mem::replace(&mut self.rebuild, true);
        let work = if rebuild {
            self.next = copied(&self.current);
            self.current.len()
        } else {
            for (key, value) in &self.changes {
                match value {
                    Some(value) => {
                        self.next.insert(key.clone(), value.clone());
                    }
                    None => {
                        self.next.remove(key);
                    }
                }
            }
            self.changes.len()
        };
        self.rebuild = false;
        self.changes.clear();
        if rebuild {
            self.changes.shrink_to_fit();
        }
        #[cfg(debug_assertions)]
        {
            self.replayed += work as u64;
        }
        #[cfg(not(debug_assertions))]
        let _ = work;
    }
    /// Entries replayed or copied into the spare since the last call; zero in a
    /// release.
    pub fn take_replayed(&mut self) -> u64 {
        #[cfg(debug_assertions)]
        return std::mem::take(&mut self.replayed);
        #[cfg(not(debug_assertions))]
        0
    }
    fn planned_index(&self, epoch: u64) -> &OrderedMap<K, V> {
        if self.editing && self.epoch == epoch {
            &self.next
        } else {
            &self.current
        }
    }
    /// The result of edits in this epoch, or the committed value before editing.
    pub fn planned(&self, epoch: u64, key: &K) -> Option<&V> {
        self.planned_index(epoch).get(key)
    }
    /// Collects a distinct final insertion. Call `finish_inserts` during
    /// preparation, after this epoch's removals and before publication.
    pub fn stage_insert(&mut self, epoch: u64, key: K, value: V) {
        if self.arrival_epoch != epoch {
            self.arrivals.clear();
            self.arrival_epoch = epoch;
        }
        self.arrivals.push((key, value));
    }

    /// Applies the collected insertions to the spare. A caller supplying no
    /// sorting scratch has already ordered its distinct keys.
    pub fn finish_inserts(&mut self, epoch: u64, sort: Option<&mut SortScratch>) {
        if self.arrival_epoch != epoch {
            self.arrivals.clear();
        }
        let bound = self.planned_len(epoch).max(self.arrivals.len());
        crate::contract(&mut self.arrivals, bound);
        if self.arrivals.is_empty() {
            return;
        }
        let mut arrivals = std::mem::take(&mut self.arrivals);
        if Self::dense(self.planned_len(epoch), arrivals.len()) {
            if let Some(scratch) = sort {
                shared_sort_by_with(&mut arrivals, scratch, |a, b| a.0.cmp(&b.0));
            }
            self.merge_inserts(epoch, &arrivals);
            arrivals.clear();
        } else {
            for (key, value) in arrivals.drain(..) {
                self.insert(epoch, key, value);
            }
        }
        self.arrivals = arrivals;
    }

    fn dense(held: usize, arrivals: usize) -> bool {
        arrivals >= 32 && arrivals >= held.div_ceil(8)
    }

    fn merge_inserts(&mut self, epoch: u64, arrivals: &[(K, V)]) {
        let edited = self.editing && self.epoch == epoch;
        self.prepare(epoch);
        if edited {
            let source = std::mem::take(&mut self.next);
            self.next.merge_sorted(&source, arrivals);
        } else {
            self.next.merge_sorted(&self.current, arrivals);
        }
        self.rebuild = true;
        self.peak = self.peak.max(self.next.len());
    }

    pub fn insert(&mut self, epoch: u64, key: K, value: V) {
        self.prepare(epoch);
        self.changes.push((key.clone(), Some(value.clone())));
        self.next.insert(key, value);
        self.peak = self.peak.max(self.next.len());
    }
    pub fn remove(&mut self, epoch: u64, key: &K) -> Option<V> {
        self.prepare(epoch);
        self.changes.push((key.clone(), None));
        self.next.remove(key)
    }
    pub fn planned_len(&self, epoch: u64) -> usize {
        self.planned_index(epoch).len()
    }
    pub fn commit(&mut self, epoch: u64) {
        if self.editing && self.epoch == epoch {
            std::mem::swap(&mut self.current, &mut self.next);
            self.editing = false;
        }
    }
    pub fn contract(&mut self, epoch: u64, retain: bool) {
        let held = self.planned_len(epoch);
        if !retain && self.peak > 4 * held {
            self.compact(epoch);
            self.peak = held;
        }
    }
    pub fn peak(&self) -> usize {
        self.peak
    }
    /// Reclaims index storage during preparation after a contraction.
    pub fn compact(&mut self, epoch: u64) {
        self.prepare(epoch);
        self.next = copied(&self.next);
        #[cfg(debug_assertions)]
        {
            self.replayed += self.next.len() as u64;
        }
        self.rebuild = true;
        self.changes.shrink_to_fit();
    }
    #[cfg(debug_assertions)]
    pub fn set_fault(&mut self, fault: exact_game_data::IndexFault) {
        self.current.set_fault(fault);
    }
}

impl<K: Ord + Clone> PreparedMap<K, usize> {
    /// Prepares a row index before any individual edit in the epoch. Returns
    /// the comparisons made locating the arrivals in the published index.
    pub(crate) fn locate_arrivals<'a>(
        &mut self,
        epoch: u64,
        count: usize,
        keys: impl Iterator<Item = &'a K>,
        mut assign: impl FnMut(&K, Option<(&K, usize)>, Option<(&K, usize)>, bool) -> usize,
    ) -> u64
    where
        K: 'a,
    {
        self.prepare(epoch);
        let before = self.next.comparisons();
        self.next.merge_at(
            &self.current,
            count,
            keys.map(|k| (k, ())),
            |key, (), preceding, next, equal| {
                assign(
                    key,
                    preceding.map(|(k, v)| (k, *v)),
                    next.map(|(k, v)| (k, *v)),
                    equal,
                )
            },
        );
        self.rebuild = true;
        self.peak = self.peak.max(self.next.len());
        self.next.comparisons() - before
    }

    pub(crate) fn dense_arrival(held: usize, count: usize) -> bool {
        // A matched row also supplies its slot and its instance's owner.
        count >= 32 && count >= held.div_ceil(20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contraction_settles_the_spare_index_without_another_edit() {
        let mut map = PreparedMap::default();
        for key in 0..64 {
            map.insert(1, key, key);
        }
        map.contract(1, false);
        map.commit(1);
        for key in 8..64 {
            map.remove(2, &key);
        }
        map.contract(2, false);
        map.commit(2);
        map.settle();
        assert!(
            map.next.len() <= 4 * map.current.len()
                && map.changes.capacity() <= 4 * map.current.len()
        );
    }
    /// The contraction law, stated before the run, at 8,000 and 64,000 entries:
    /// removing seven in eight in one batch, contracting after each removal, then
    /// settling, copies and replays at most one entry into the spare a removal.
    /// `remove` is the removal a batch makes.
    #[cfg(debug_assertions)]
    fn contraction_law(remove: fn(&mut PreparedMap<u32, u32>, u64, u32)) -> Result<(), String> {
        for peak in [8_000u32, 64_000] {
            let mut map = PreparedMap::default();
            for key in 0..peak {
                map.insert(1, key, key);
            }
            map.commit(1);
            map.settle();
            map.take_replayed();
            let (removed, mut work) = (peak - peak / 8, 0);
            for key in peak / 8..peak {
                remove(&mut map, 2, key);
                work += map.take_replayed();
                if work > u64::from(removed) {
                    return Err(format!(
                        "{peak} contracted: {work} copied or replayed by removal {key}; \
                         the law is at most {removed}"
                    ));
                }
            }
            map.commit(2);
            map.settle();
            work += map.take_replayed();
            if work > u64::from(removed) || map.len() != (peak / 8) as usize {
                return Err(format!(
                    "{peak} contracted to {}: {work} copied or replayed; the law is at \
                     most {removed}",
                    map.len()
                ));
            }
        }
        Ok(())
    }
    #[cfg(debug_assertions)]
    #[test]
    #[cfg_attr(miri, ignore = "a count over 72,000 entries")]
    fn a_contraction_copies_at_most_one_entry_a_removal() {
        contraction_law(|map, epoch, key| {
            map.remove(epoch, &key);
            map.contract(epoch, false);
        })
        .unwrap();
    }
    #[cfg(debug_assertions)]
    #[test]
    #[cfg_attr(miri, ignore = "a count over 72,000 entries")]
    fn seeded_a_compaction_at_every_removal_is_refused() {
        let found = contraction_law(|map, epoch, key| {
            map.remove(epoch, &key);
            map.compact(epoch);
        })
        .expect_err("the law passed the seed");
        assert!(
            found.contains("8000 contracted: ") && found.contains("by removal"),
            "refused, but not while the batch compacted: {found}"
        );
    }
    #[test]
    fn an_abandoned_batch_keeps_the_reader_and_the_next_edit_starts_over() {
        let mut map = PreparedMap::default();
        map.insert(1, 1, 10);
        map.insert(1, 2, 20);
        map.commit(1);
        map.remove(2, &1);
        map.insert(2, 2, 21);
        assert_eq!(map.get(&1), Some(&10));
        assert_eq!(map.get(&2), Some(&20));
        map.insert(3, 3, 30);
        map.commit(3);
        assert_eq!(map.get(&1), Some(&10));
        assert_eq!(map.get(&2), Some(&20));
        map.remove(4, &1);
        map.commit(4);
        assert_eq!(map.get(&1), None);
        assert_eq!(map.get(&3), Some(&30));
    }
}

#[cfg(all(test, debug_assertions))]
#[path = "prepared_arrival_tests.rs"]
mod arrival_tests;

#[cfg(test)]
mod crossover {
    use super::*;

    #[test]
    #[ignore = "measures the crossover of sparse edits and a sorted merge"]
    fn measure_arrival_crossover() {
        use std::time::Instant;
        for old in [128u32, 4096, 65_536] {
            for new in [
                1,
                8,
                32,
                old / 64,
                old / 32,
                old / 16,
                old / 8,
                old / 4,
                old,
            ] {
                let arrivals: Vec<_> = (0..new).map(|i| (2 * (i * (old / new)) + 1, i)).collect();
                for sample in 0..5 {
                    for merged in [sample % 2 == 0, sample % 2 != 0] {
                        let mut map = PreparedMap::default();
                        let initial: Vec<_> = (0..old).map(|i| (2 * i, i)).collect();
                        map.merge_inserts(1, &initial);
                        map.commit(1);
                        map.settle();
                        let start = Instant::now();
                        if merged {
                            map.merge_inserts(2, &arrivals);
                        } else {
                            for &(key, value) in &arrivals {
                                map.insert(2, key, value);
                            }
                        }
                        map.commit(2);
                        map.settle();
                        let ns = start.elapsed().as_nanos();
                        std::hint::black_box(&map);
                        println!("held={old} new={new} sample={sample} merged={merged} ns={ns}");
                    }
                }
            }
        }
    }
}
