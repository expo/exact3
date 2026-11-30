//! Reusable staging slots and declaration order for a checked batch.
use exact_game_data::{shared_sort_by_with, SortScratch};

/// Releases excess storage below one-quarter of the retained bound.
pub fn contract<T>(values: &mut Vec<T>, bound: usize) {
    if values.capacity() > 4 * bound.max(1) {
        values.truncate(bound);
        values.shrink_to(bound);
    }
}

#[derive(Clone, Default)]
pub struct Staging<T> {
    rows: Vec<T>,
    free: Vec<usize>,
    retired: Vec<T>,
    order: Vec<(usize, usize)>,
    sort: SortScratch,
}
impl<T> std::ops::Deref for Staging<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.rows
    }
}
impl<T> std::ops::DerefMut for Staging<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.rows
    }
}
impl<T: Default> Staging<T> {
    /// A slot remains assigned until released or remapped by compaction.
    pub fn acquire(&mut self) -> usize {
        self.free.pop().unwrap_or_else(|| {
            self.rows.push(T::default());
            self.rows.len() - 1
        })
    }
    pub fn reserve_releases(&mut self, count: usize) {
        self.free.reserve(count);
        self.retired.reserve(count);
    }
    pub fn release(&mut self, slot: usize) {
        self.retired.push(std::mem::take(&mut self.rows[slot]));
        self.free.push(slot);
    }
    pub fn retire(&mut self) {
        self.retired.clear();
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// Compacts below one-quarter occupancy and reports each surviving slot.
    pub fn compact(&mut self, live: impl Fn(&T) -> bool, mut remap: impl FnMut(usize, &T)) {
        if self.free.len() * 4 <= self.rows.len() * 3 {
            return;
        }
        let mut slot = 0;
        self.rows.retain(|row| {
            if !live(row) {
                return false;
            }
            remap(slot, row);
            slot += 1;
            true
        });
        self.free.clear();
        self.free.shrink_to_fit();
        contract(&mut self.retired, slot);
        self.rows.shrink_to_fit();
    }
    /// Orders only active declarations: first those `kept` accepts, in the order
    /// of `active` and of each slot's declarations, then the rest by key. Returns
    /// the order and how many it kept; returning the order retains its storage.
    pub fn ordered<K: Ord>(
        &mut self,
        active: &[usize],
        count: impl Fn(&T) -> usize,
        key: impl Fn(&T, usize) -> &K,
        kept: impl Fn(&T, usize) -> bool,
        retain: bool,
    ) -> (Vec<(usize, usize)>, usize) {
        self.order.clear();
        for &i in active {
            let row = &self.rows[i];
            self.order
                .extend((0..count(row)).filter(|&r| kept(row, r)).map(|r| (i, r)));
        }
        let split = self.order.len();
        for &i in active {
            let row = &self.rows[i];
            self.order
                .extend((0..count(row)).filter(|&r| !kept(row, r)).map(|r| (i, r)));
        }
        if !retain && self.order.capacity() > 4 * self.order.len().max(1) {
            self.order.shrink_to_fit();
            self.sort = SortScratch::default();
        }
        let rows = &self.rows;
        let at = |&(i, r): &(usize, usize)| key(&rows[i], r);
        let rest = &mut self.order[split..];
        if !rest.windows(2).all(|w| at(&w[0]) <= at(&w[1])) {
            shared_sort_by_with(rest, &mut self.sort, |a, b| at(a).cmp(at(b)));
        }
        (std::mem::take(&mut self.order), split)
    }
    /// Retained inline bytes plus a conservative ceiling for the shared sorter
    /// (two u32 vectors, each below twice the ordering capacity).
    #[cfg(debug_assertions)]
    pub fn retained_bytes(&self) -> usize {
        (self.rows.capacity() + self.retired.capacity()) * std::mem::size_of::<T>()
            + self.free.capacity() * std::mem::size_of::<usize>()
            + self.order.capacity() * (std::mem::size_of::<(usize, usize)>() + 16)
    }
    pub fn recycle_order(&mut self, order: Vec<(usize, usize)>) {
        self.order = order;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_batch_reuses_slots_and_remaps_its_survivors() {
        let mut staging = Staging::<Vec<u32>>::default();
        for value in [5, 4, 3, 2, 1] {
            let slot = staging.acquire();
            staging[slot].push(value);
        }
        let (order, split) = staging.ordered(
            &[0, 1, 2, 3, 4],
            Vec::len,
            |row, i| &row[i],
            |_, _| false,
            false,
        );
        assert_eq!(
            (&order[..], split),
            (&[(4, 0), (3, 0), (2, 0), (1, 0), (0, 0)][..], 0)
        );
        staging.recycle_order(order);
        let kept = |row: &Vec<u32>, i: usize| row[i] % 2 == 1;
        let (order, split) =
            staging.ordered(&[0, 1, 2, 3, 4], Vec::len, |row, i| &row[i], kept, false);
        assert_eq!(
            (&order[..], split),
            (&[(0, 0), (2, 0), (4, 0), (3, 0), (1, 0)][..], 3)
        );
        staging.recycle_order(order);
        for slot in 0..4 {
            staging.release(slot);
        }
        let mut remapped = Vec::new();
        staging.compact(
            |row| !row.is_empty(),
            |slot, row| remapped.push((slot, row[0])),
        );
        assert_eq!(remapped, [(0, 1)]);
        assert_eq!(staging.len(), 1);
        assert_eq!(staging.acquire(), 1);
    }
}
