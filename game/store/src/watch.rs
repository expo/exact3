//! Development watches on named rows (LLP 1183.003 T8).
use crate::{column::Column, holds::At, Count, Fault, Kind};
use exact_game_data::{Data, Shape, Writer};
use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::panic::Location;

type Bytes = Option<Vec<u8>>;

/// What happened to a watched row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Changed,
    Inserted,
    Removed,
    Despawned,
    Restored,
}

/// Canonical values around one watched operation, with its source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wrote {
    pub component: u64,
    pub index: u32,
    pub how: How,
    pub before: Bytes,
    pub after: Bytes,
    pub at: At,
}
#[derive(Default)]
pub(crate) struct Watching {
    pub(crate) bits: Cell<u64>,
    codec: RefCell<Option<Kind>>,
    // Sorted indexes, one per watch, with the active guard's starting value.
    rows: RefCell<Vec<(u32, Bytes)>>,
}
impl Column {
    /// Supplies a derived watch's encoding; refuses a type unlike this column's.
    pub fn watch_as<C: Data + Clone + 'static>(&self) -> Shape {
        let k = self.kind();
        assert_eq!(k.type_id, TypeId::of::<C>(), "watch the column's type");
        *self.watching.codec.borrow_mut() = Some(Kind::saved_owned::<C>(k.id(), k.name(), k.rows));
        C::shape()
    }

    /// Watches a row. Multiple watches share its observation.
    pub fn watch(&self, index: u32) {
        let mut rows = self.watching.rows.borrow_mut();
        let at = rows.partition_point(|r| r.0 < index);
        rows.insert(at, (index, None));
        self.watching.bits.set(1);
    }

    /// Ends one watch; refuses a row with no watch.
    pub fn unwatch(&self, index: u32) {
        let mut rows = self.watching.rows.borrow_mut();
        let i = rows
            .binary_search_by_key(&index, |r| r.0)
            .expect("row is not watched: end a watch once");
        rows.remove(i);
        self.watching.bits.set(u64::from(!rows.is_empty()));
    }

    fn watched(&self, index: u32) -> Option<usize> {
        let work = &self.shared.work;
        let rows = self.watching.rows.borrow();
        let lookup = || {
            work.add(Count::WatchMembershipTests, 1);
            rows.binary_search_by_key(&index, |r| r.0).ok()
        };
        if work.fault(Fault::WatchExtraWork) {
            let _ = lookup();
        }
        lookup().or_else(|| work.fault(Fault::WatchEveryRow).then_some(0))
    }

    pub(crate) fn bytes(&self, index: u32) -> Bytes {
        self.shared.whole();
        if !self.has(index) {
            return None;
        }
        let codec = self.watching.codec.borrow();
        let kind = codec.as_ref().unwrap_or(self.kind());
        let (page, row) = (index as usize / kind.rows, index as usize % kind.rows);
        let mut w = Writer::new();
        self.shared.work.add(Count::RowsEncoded, 1);
        // SAFETY: the codec has this column's type and layout; the caller holds
        // the present row or store, read through its current page table.
        unsafe { kind.encode_row(self.page(page), row, &mut w) };
        Some(w.into_bytes())
    }

    /// Reads a watched row; refuses a conflicting write hold or a poisoned store.
    pub fn encoded(&self, index: u32, at: At) -> Bytes {
        let _reading = self.reading(at, "read for a watch", None);
        self.bytes(index)
    }

    #[inline(always)]
    pub(crate) fn watch_write(&self, index: u32, closing: bool) {
        #[cfg(test)]
        self.shared.work.add(Count::WatchMaskTests, 1);
        if self.watching.bits.get() != 0 {
            self.observe(index, closing);
        }
    }

    /// Observes the watched rows of a run a dense traversal lends, before its
    /// call and after it, as a guard's first write and its end observe one row.
    pub(crate) fn watch_run(&self, first: u32, len: usize, closing: bool) {
        if self.watching.bits.get() == 0 || self.shared.work.fault(Fault::DenseUnwatched) {
            return;
        }
        let run = first..first + len as u32;
        let mut rows: Vec<u32> = self.watching.rows.borrow().iter().map(|r| r.0).collect();
        rows.retain(|index| run.contains(index));
        rows.dedup();
        rows.into_iter()
            .for_each(|index| self.observe(index, closing));
    }

    #[cold]
    fn observe(&self, index: u32, closing: bool) {
        if closing
            && self.shared.poisoned().is_some()
            && !self.shared.work.fault(Fault::WatchReadsPoison)
        {
            return;
        }
        self.shared.whole();
        let Some(i) = self.watched(index) else { return };
        if closing && self.watching.rows.borrow()[i].1.is_none() {
            return;
        }
        let value = self.bytes(index);
        let before = std::mem::replace(&mut self.watching.rows.borrow_mut()[i].1, value);
        if closing {
            let after = self.watching.rows.borrow_mut()[i].1.take();
            if let Some(at) = self.holds.writer(index) {
                self.record(index, How::Changed, before, after, at);
            }
        }
    }

    fn record(&self, index: u32, how: How, before: Bytes, after: Bytes, at: At) {
        self.shared.work.add(Count::ChangesRecorded, 1);
        self.shared.wrote.borrow_mut().push(Wrote {
            component: self.kind().id(),
            index,
            how,
            before,
            after,
            at,
        });
    }

    pub(crate) fn seen(&self, index: u32) -> Option<Bytes> {
        if self.watching.bits.get() == 0 {
            return None;
        }
        self.watched(index).map(|_| self.bytes(index))
    }

    #[track_caller]
    pub(crate) fn did(&self, index: u32, how: How, seen: Option<Bytes>) {
        let Some(before) = seen else { return };
        let after = (how == How::Inserted).then(|| self.bytes(index)).flatten();
        if before.is_some() || after.is_some() {
            self.record(index, how, before, after, Location::caller());
        }
    }
}
impl crate::Store {
    /// Takes the watched operations in order since the last call.
    pub fn wrote(&self) -> Vec<Wrote> {
        std::mem::take(&mut *self.shared.wrote.borrow_mut())
    }

    /// Reads a watched row, falling back to the column's fallback when the own
    /// row is absent. Refuses a conflicting write hold or a poisoned store.
    pub fn column_encoded(&self, slot: usize, index: u32, at: At) -> Bytes {
        let col = &self.columns[slot];
        let _reading = col.reading(at, "read for a watch", None);
        let _fb = self
            .fallback_of(col)
            .map(|fb| fb.reading(at, "read for a watch", Some(col)));
        if col.has(index) {
            col.bytes(index)
        } else if let Some(fb) = self.fallback_of(col) {
            fb.bytes(index)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{column::Shared, guard::Mut, holds::Shape, Kind};
    use std::rc::Rc;

    fn bounded(n: u32, watches: u32, excess: bool) -> bool {
        let shared = Rc::new(Shared::default());
        let mut column = Column::new(Rc::new(Kind::saved::<u32>(1, "row", 64)), shared.clone());
        for index in 0..n {
            // SAFETY: this column's declared type is u32, and it is exclusively held.
            unsafe {
                column.insert(index, index);
            }
        }
        for index in n..n + watches {
            column.watch(index);
        }
        if excess {
            shared.work.inject(Fault::WatchExtraWork);
        }
        shared.work.reset();
        for index in 0..n {
            let hold = column
                .holds
                .acquire(index, true, Location::caller(), &Shape::ALL, true, None)
                .unwrap_or_else(|_| panic!("no other hold exists"));
            let mut guard = Mut::<u32>::new(&column, index, hold);
            *guard += 1;
        }
        let c = shared.work.counters();
        // Two executed mask tests per written guard; at most one search per test.
        c.watch_mask_tests() == 2 * n as u64
            && c.watch_membership_tests() == 2 * n as u64 * u64::from(watches != 0)
            && c.rows_encoded() == 0
            && c.changes_recorded() == 0
    }

    #[test]
    fn watch_mask_and_membership_law() {
        for n in [128, 1024] {
            for watches in [0, 1, 100] {
                assert!(bounded(n, watches, false));
            }
            assert!(!bounded(n, 1, true), "excess membership work passed at {n}");
        }
    }
}
