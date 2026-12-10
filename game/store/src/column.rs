//! A column: one component's table of pages, with the marks, the cached hashes and
//! the holds that are this world's and no capture's (LLP 1183 D4, D5).

use crate::holds::{At, Holds, Shape, ROWS};
use crate::page::{offset_of, Kind, Slot, Table};
use crate::refusal::{self, Door};
use crate::work::{Count, Fault, Work};
use crate::{Revision, Store, Stored};
use exact_game_data::{Hasher, Writer};
use std::any::type_name;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

mod codec;
mod derive;
mod marks;

/// What the columns of one store share: its revision, its work, whether it is
/// read-only for now, and whether it is poisoned.
#[derive(Default)]
pub(crate) struct Shared {
    pub revision: Cell<u64>,
    /// CoW pages copied in this store (counted in both debug and release for budget enforcement).
    pub pages_copied: Cell<u64>,
    /// The revision of the last presentation's watermark: a page's recent bits
    /// turn over at its first write after it.
    pub watermark: Cell<u64>,
    pub frozen: Cell<bool>,
    pub work: Work,
    /// What the store is doing while it runs a component's `Clone` or `Drop`, and
    /// to which component. It stays set when that code unwinds.
    changing: Cell<Option<(&'static str, &'static str)>>,
    /// Whether a call was refused while `changing` was set. The step that set it
    /// then leaves it set: code that caught the refusal has still poisoned the
    /// store.
    refused: Cell<bool>,
    /// The changes to watched rows that no one has taken yet.
    #[cfg(debug_assertions)]
    pub wrote: RefCell<Vec<crate::Wrote>>,
}

impl Shared {
    /// The next revision: the mark of the write being made.
    #[inline]
    pub fn advance(&self) -> u64 {
        let next = self.revision.get() + 1;
        self.revision.set(next);
        next
    }

    /// What poisoned the store, if it is: what it was doing, and to which
    /// component.
    #[inline]
    pub fn poisoned(&self) -> Option<(&'static str, &'static str)> {
        match self.work.fault(Fault::ForgetPoison) {
            true => None,
            false => self.changing.get(),
        }
    }

    /// Refuses a call on a poisoned store, naming what poisoned it.
    #[inline]
    #[track_caller]
    pub fn whole(&self) {
        if let Some((what, component)) = self.poisoned() {
            self.refused.set(true);
            refuse_poisoned(what, component);
        }
    }

    /// Runs a step that calls a `Clone` or a `Drop` of `component`. The store is
    /// poisoned while the step runs, so that code is refused if it calls back
    /// into the store. It stays poisoned if the step unwinds, and if the step
    /// returns after such a refusal, which is then this call's own.
    #[track_caller]
    pub fn changing<T>(
        &self,
        what: &'static str,
        component: &'static str,
        step: impl FnOnce() -> T,
    ) -> T {
        self.whole();
        self.changing.set(Some((what, component)));
        let out = step();
        if self.refused.get() && !self.work.fault(Fault::ReturnClearsPoison) {
            refuse_poisoned(what, component);
        }
        self.changing.set(None);
        out
    }
}

#[cold]
#[track_caller]
fn refuse_poisoned(what: &str, component: &str) -> ! {
    panic!(
        "the store is poisoned: {what} `{component}` did not finish, because a `Clone` or a \
         `Drop` of the component panicked or called back into the store. Nothing more is \
         read from this store: open a capture taken before it (`Store::open`)"
    )
}

/// No page: what [`Column::prepared`] holds when none is being written.
const NONE: usize = usize::MAX;

/// What a store keeps beside each page of a column and never shares with a capture.
#[derive(Default)]
struct Side {
    /// The revision each row was last marked at. Empty until the page exists.
    marks: Box<[Cell<u64>]>,
    /// A bit for each row marked after `from[0]`, and for each marked after
    /// `from[1]` until then: a reader since either probes those rows' marks alone.
    recent: [[Cell<u64>; 8]; 2],
    from: [Cell<u64>; 2],
    /// At least the newest mark in this page, once its writes are closed.
    newest: Cell<u64>,
    /// The revision at which a restore or a load replaced this page: every row of
    /// it reads as marked then.
    floor: Cell<u64>,
    /// The column's epoch when this page was last known to be this store's alone.
    epoch: Cell<u64>,
    /// The wrapping sum of the page's row hashes, when `hashed`. A page with no
    /// rows sums to zero, so an emptied page and one never made hash alike.
    hash: Cell<u64>,
    hashed: Cell<bool>,
    /// Epoch in which this page was CoW-copied, and which 64-row subpages were touched (LLP 1183.020 P1).
    #[cfg(debug_assertions)]
    copied_epoch: Cell<u64>,
    #[cfg(debug_assertions)]
    copied_subpages: Cell<u8>,
}

#[cfg(debug_assertions)]
use crate::column_stats::ColumnCounters;
pub use crate::column_stats::ColumnStats;

/// One component's rows, by entity index.
pub struct Column {
    pub(crate) table: Table,
    sides: Vec<Side>,
    /// Advanced by a capture and a restore: a page last owned in an older epoch may
    /// be shared, and is checked before it is written.
    epoch: Cell<u64>,
    newest: Cell<u64>,
    /// The page being written: this store's own in this epoch, with no cached
    /// hash. A write to it marks its row and does nothing else. [`NONE`] between
    /// writes: after the marks or the hashes are read, a capture or a restore.
    prepared: Cell<usize>,
    /// The prepared page's rows, marks and newest recent bits, read by every write.
    /// All are its own while `prepared` names it: its slot and the sides change only
    /// after its writes are closed, and its marks are allocated once and kept while
    /// the column lives.
    hot: Cell<(*mut u8, *const Cell<u64>, *const Cell<u64>)>,
    pub(crate) holds: Holds,
    #[cfg(debug_assertions)]
    pub(crate) watching: crate::watch::Watching,
    /// Pages a write replaced while borrows could still see them.
    retired: RefCell<Vec<Slot>>,
    pub(crate) shared: Rc<Shared>,
    shift: u32,
    /// Slot of the column read when this column has no row at an index.
    pub(crate) fallback: Option<usize>,
    /// Least allocated page, or usize::MAX when the table is empty.
    pub(crate) first_page: usize,
    #[cfg(debug_assertions)]
    counters: ColumnCounters,
}

/// A whole column held for reading while it is hashed, saved or read by pages. No
/// row of it can be written through the store until this is dropped.
pub(crate) struct Reading<'a>(&'a Column, u32);

impl<'a> Reading<'a> {
    pub fn column(&self) -> &'a Column {
        self.0
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.release(self.1);
    }
}

impl Column {
    pub(crate) fn new(kind: Rc<Kind>, shared: Rc<Shared>) -> Column {
        Self::adopt(Table::new(kind), shared)
    }

    /// A column over a captured table. Every page reads as changed.
    pub(crate) fn adopt(table: Table, shared: Rc<Shared>) -> Column {
        let shift = table.kind.rows.trailing_zeros();
        let mut column = Column {
            table,
            sides: Vec::new(),
            epoch: Cell::new(1),
            newest: Cell::new(0),
            prepared: Cell::new(NONE),
            hot: Cell::new((std::ptr::null_mut(), std::ptr::null(), std::ptr::null())),
            holds: Holds::default(),
            #[cfg(debug_assertions)]
            watching: Default::default(),
            retired: RefCell::default(),
            shared,
            shift,
            fallback: None,
            first_page: usize::MAX,
            #[cfg(debug_assertions)]
            counters: ColumnCounters::default(),
        };
        let revision = column.shared.advance();
        for page in 0..column.table.slots.len() {
            if !column.table.slot(page).ptr.is_null() {
                column.first_page = column.first_page.min(page);
            }
            column.ready(page);
            column.replaced(page, revision);
        }
        column
    }

    pub fn kind(&self) -> &Kind {
        &self.table.kind
    }

    /// Holds every row for reading, to be `what`, for a read of `via` when this
    /// column is its fallback. A row held for writing refuses it, naming the
    /// component and both source lines.
    pub(crate) fn reading(&self, at: At, what: &str, via: Option<&Column>) -> Reading<'_> {
        self.shared.whole();
        self.work().add(Count::HoldsTaken, 1);
        let check = !self.work().fault(Fault::NoHoldCheck);
        match self.holds.acquire(ROWS, false, at, &Shape::ALL, check, via) {
            Ok(hold) => Reading(self, hold),
            Err(conflict) => match via {
                Some(read) => {
                    refusal::through(self, read, true, Door::Whole, None, at, Some(&conflict))
                }
                None => panic!(
                    "`{}` is written by the {} at {}, so it cannot be {what} at {at}: end \
                     the write first",
                    self.table.kind.name,
                    if conflict.query { "query" } else { "borrow" },
                    conflict.at
                ),
            },
        }
    }

    pub(crate) fn work(&self) -> &Work {
        &self.shared.work
    }

    #[inline]
    fn split(&self, index: u32) -> (usize, usize) {
        (
            (index >> self.shift) as usize,
            index as usize & (self.table.kind.rows - 1),
        )
    }

    /// How many page slots the column has.
    #[inline]
    pub fn pages(&self) -> usize {
        self.table.slots.len()
    }

    /// How many rows each page holds.
    #[inline]
    pub fn page_rows(&self) -> usize {
        self.table.kind.rows
    }

    /// Presence word `word` of `page` in this column alone (ignoring any fallback).
    #[inline]
    pub fn page_word(&self, page: usize, word: usize) -> u64 {
        self.shared.whole();
        let ptr = self.page(page);
        if ptr.is_null() {
            0
        } else {
            // SAFETY: a non-null slot is a page this table holds.
            unsafe { Kind::mask(ptr)[word].get() }
        }
    }

    /// The page at a slot, or null.
    #[inline]
    pub(crate) fn page(&self, page: usize) -> *mut u8 {
        self.table.slot(page).ptr
    }

    /// Whether the row is present.
    #[inline]
    pub(crate) fn has(&self, index: u32) -> bool {
        self.work().add(Count::PresenceProbes, 1);
        let (page, row) = self.split(index);
        let ptr = self.page(page);
        // SAFETY: a non-null slot is a page this table holds.
        !ptr.is_null() && unsafe { Kind::mask(ptr)[row / 64].get() } >> (row % 64) & 1 == 1
    }

    /// The address of a row.
    ///
    /// # Safety
    /// The row is present.
    #[inline]
    pub(crate) unsafe fn row(&self, index: u32) -> *mut u8 {
        self.work().add(Count::RowLayoutReads, 1);
        let (page, row) = self.split(index);
        self.table
            .kind
            .row(self.table.slots.get_unchecked(page).get().ptr, row)
    }

    /// The address of a row with its layout fixed by the caller's type.
    ///
    /// # Safety
    /// The row is present and `C` is this column's component.
    #[inline]
    pub(crate) unsafe fn row_as<C>(&self, index: u32) -> *mut C {
        if self.work().fault(Fault::DynamicRowLayout) {
            return self.row(index).cast();
        }
        let (page, row) = self.split(index);
        // SAFETY: the present row has a page in the live table, of `C`'s layout.
        self.table
            .slots
            .get_unchecked(page)
            .get()
            .ptr
            .add(offset_of::<C>())
            .cast::<C>()
            .add(row)
    }

    /// The first index at or after `from` whose row is absent.
    pub(crate) fn first_absent(&self, from: u32) -> u32 {
        let mut index = from;
        loop {
            let (page, row) = self.split(index);
            let ptr = self.page(page);
            // SAFETY: a non-null slot is a page this table holds.
            let word = if ptr.is_null() {
                0
            } else {
                unsafe { Kind::mask(ptr)[row / 64].get() }
            };
            let absent = !word >> (row % 64);
            if absent != 0 {
                return index + absent.trailing_zeros();
            }
            index = (index | 63) + 1;
        }
    }

    /// Makes the slot and its marks exist.
    fn ready(&mut self, page: usize) {
        if self.table.slots.len() <= page {
            self.table.slots.resize(page + 1, Cell::new(Slot::NONE));
        }
        if self.sides.len() <= page {
            self.grow_sides(page + 1);
        }
        if self.sides[page].marks.is_empty() {
            self.sides[page].marks = (0..self.table.kind.rows).map(|_| Cell::new(0)).collect();
        }
    }

    /// Makes the page this store's own, copying it first if a capture shares it.
    /// The copy runs the component's `Clone`. One that panics leaves the slot and
    /// every count as they were. One that calls back into the store is refused
    /// before a second copy of this page could retire it twice.
    #[cold]
    fn own(&self, page: usize) {
        let slot = self.table.slots[page].get();
        if !slot.ptr.is_null() && self.table.kind.shared(slot.id) {
            let kind = &self.table.kind;
            // SAFETY: the slot is a page this table holds.
            let copy = || unsafe { kind.copy(slot, self.work()) };
            let copy = self.shared.changing("copying a page of", kind.name, copy);
            self.table.slots[page].set(copy);
            self.retired.borrow_mut().push(slot);
            self.shared
                .pages_copied
                .set(self.shared.pages_copied.get() + 1);
            self.work().add(Count::PagesCopied, 1);
            self.work()
                .add(Count::BytesCopied, self.table.kind.page_bytes());
            #[cfg(debug_assertions)]
            {
                self.counters
                    .pages_copied
                    .set(self.counters.pages_copied.get() + 1);
                self.counters
                    .bytes_copied
                    .set(self.counters.bytes_copied.get() + self.table.kind.page_bytes());
                self.sides[page].copied_epoch.set(self.epoch.get());
                self.sides[page].copied_subpages.set(0);
            }
        }
        self.sides[page].epoch.set(self.epoch.get());
    }

    /// Makes a page ready to be written: this store's own, copied first if a
    /// capture shares it, with no cached hash. The writes that follow pay none of
    /// this until another page is written or the page's writes are closed.
    #[inline(never)]
    fn prepare(&self, page: usize) {
        // A guard taken before the store was poisoned is refused its first write
        // to a page here.
        self.shared.whole();
        self.close();
        let side = &self.sides[page];
        if side.epoch.get() != self.epoch.get() {
            self.own(page);
        }
        side.hashed.set(false);
        if side.from[0].get() < self.shared.watermark.get() {
            for (now, before) in side.recent[0].iter().zip(&side.recent[1]) {
                before.set(now.replace(0));
            }
            side.from[1].set(side.from[0].replace(self.shared.revision.get()));
        }
        let rows = self.table.slots[page].get().ptr;
        // What `mark` relies on: the page is there, with a mark for each row.
        assert!(!rows.is_null() && side.marks.len() == self.table.kind.rows);
        self.hot
            .set((rows, side.marks.as_ptr(), side.recent[0].as_ptr()));
        self.prepared.set(page);
        self.work().add(Count::PagesPrepared, 1);
    }

    /// Ends the writes to the prepared page: its newest mark is recorded as the
    /// store's revision, which no mark in it is past, and the next write prepares
    /// again. Called before marks or cached hashes are read, and before a page
    /// can become shared.
    fn close(&self) {
        let page = self.prepared.replace(NONE);
        if page != NONE {
            let revision = self.shared.revision.get();
            self.sides[page].newest.set(revision);
            self.newest.set(revision);
        }
    }

    /// Marks a row as written now and returns its page and its place in it. The
    /// first write to a page prepares it; a later one sets the row's mark,
    /// advances the revision and does nothing else.
    ///
    /// The caller holds the row exclusively, or the whole store.
    #[inline]
    fn mark(&self, index: u32) -> (*mut u8, usize) {
        let (page, row) = self.split(index);
        if self.prepared.get() != page || self.work().fault(Fault::PrepareEveryWrite) {
            self.prepare(page);
        }
        let (rows, marks, recent) = self.hot.get();
        // SAFETY: `prepared` names this page, so `marks` is its marks, one for each
        // of its rows, `recent` its newest bits, a word for each 64 rows, and `row`
        // is less than the rows a page holds.
        unsafe {
            (*marks.add(row)).set(self.shared.advance());
            let word = &*recent.add(row / 64);
            word.set(word.get() | 1 << (row % 64));
        }
        #[cfg(debug_assertions)]
        {
            let side = &self.sides[page];
            if side.copied_epoch.get() == self.epoch.get() {
                let bit = 1u8 << (row / 64);
                let prev = side.copied_subpages.get();
                if prev & bit == 0 {
                    side.copied_subpages.set(prev | bit);
                    self.counters
                        .copied_subpages_64
                        .set(self.counters.copied_subpages_64.get() + 1);
                }
            }
        }
        self.work().add(Count::RowsMarked, 1);
        (rows, row)
    }

    /// Marks a row as written now and returns its address ([`Column::mark`]).
    #[inline]
    pub(crate) fn touch(&self, index: u32) -> *mut u8 {
        let (page, row) = self.mark(index);
        // SAFETY: the slot holds a page and `row` is within it.
        unsafe { self.table.kind.row(page, row) }
    }

    /// As [`Column::touch`], counted as a row written.
    #[inline]
    pub(crate) fn write(&self, index: u32) -> *mut u8 {
        self.work().add(Count::RowsWritten, 1);
        #[cfg(debug_assertions)]
        self.counters
            .rows_written
            .set(self.counters.rows_written.get() + 1);
        self.touch(index)
    }

    /// As [`Column::write`], for a caller that knows the column's component: the
    /// row's address is computed from the type, with nothing read from the kind.
    ///
    /// # Safety
    /// `C` is this column's component.
    #[inline]
    pub(crate) unsafe fn write_as<C>(&self, index: u32) -> *mut C {
        self.work().add(Count::RowsWritten, 1);
        #[cfg(debug_assertions)]
        self.counters
            .rows_written
            .set(self.counters.rows_written.get() + 1);
        let (page, row) = self.mark(index);
        // SAFETY: the slot holds a page of `C`, and `row` is within it.
        page.add(crate::page::offset_of::<C>()).cast::<C>().add(row)
    }

    /// Closes any page prepared by row-wise writes before a dense traversal.
    #[inline]
    pub(crate) fn close_writes(&self) {
        self.close();
    }

    /// Prepares a page as a write does, before a dense traversal lends any row of
    /// it; it stays this store's while the traversal holds the column.
    #[inline]
    pub(crate) fn lend(&self, page: usize) -> *mut u8 {
        self.shared.whole();
        let (side, work) = (&self.sides[page], self.work());
        if work.fault(Fault::DenseLendShared) {
            side.epoch.set(self.epoch.get());
        }
        if side.epoch.get() != self.epoch.get() {
            self.own(page);
        }
        if !work.fault(Fault::DenseHashAfter) {
            side.hashed.set(false);
        }
        work.add(Count::PagesPrepared, 1);
        self.table.slots[page].get().ptr
    }

    /// A seeded fault's order: the hash cleared after the page's calls.
    pub(crate) fn unhash(&self, page: usize) {
        self.sides[page].hashed.set(false);
    }

    /// Marks `0..pages` whole at `revision` by their floors, after a dense
    /// traversal that matched every row on every visited page.
    pub(crate) fn publish_full(&self, pages: usize, revision: u64) {
        let work = self.work();
        for side in &self.sides[..pages] {
            side.floor.set(revision);
            side.newest.set(revision);
        }
        self.newest.set(revision);
        work.add(Count::FloorsSet, pages as u64);
    }

    /// Marks at `revision` the rows `words` names: a whole page by its floor, any
    /// other in one pass.
    pub(crate) fn publish(&self, page: usize, words: &[u64], revision: u64) {
        let (side, work) = (&self.sides[page], self.work());
        let (each, skip) = (
            work.fault(Fault::DenseMarkEachRow),
            work.fault(Fault::DenseSkipLastRow),
        );
        if words.iter().all(|w| *w == !0) && !each && !skip {
            side.floor.set(revision);
            work.add(Count::FloorsSet, 1);
        } else {
            work.add(Count::MarkPasses, 1);
            let last = words.iter().rposition(|w| *w != 0);
            let last = last.map(|i| i * 64 + 63 - words[i].leading_zeros() as usize);
            for (now, word) in side.recent[0].iter().zip(words) {
                now.set(now.get() | word);
            }
            for (i, word) in words.iter().enumerate() {
                let mut bits = *word;
                while bits != 0 {
                    let row = i * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if !(skip && Some(row) == last) {
                        let mark = if each {
                            self.shared.advance()
                        } else {
                            revision
                        };
                        side.marks[row].set(mark);
                        work.add(Count::RowsMarked, 1);
                    }
                }
            }
        }
        side.newest.set(self.shared.revision.get());
        self.newest.set(self.shared.revision.get());
        #[cfg(debug_assertions)]
        {
            let touched_rows: u64 = words.iter().map(|w| u64::from(w.count_ones())).sum();
            self.counters
                .rows_written
                .set(self.counters.rows_written.get() + touched_rows);
            if side.copied_epoch.get() == self.epoch.get() {
                let mut mask = side.copied_subpages.get();
                let mut added = 0u64;
                for (i, &w) in words.iter().enumerate() {
                    if w != 0 {
                        let bit = 1u8 << i;
                        if mask & bit == 0 {
                            mask |= bit;
                            added += 1;
                        }
                    }
                }
                side.copied_subpages.set(mask);
                self.counters
                    .copied_subpages_64
                    .set(self.counters.copied_subpages_64.get() + added);
            }
        }
    }

    /// Releases the pages writes replaced, once no borrow can see them. A page
    /// leaves the list before its rows are dropped, so it is released once. A
    /// poisoned store releases nothing: a guard that ends while a component's
    /// code runs, or after it panicked, leaves the list as it is.
    pub(crate) fn settle(&self) {
        let pop = || self.retired.borrow_mut().pop();
        if self.holds.is_empty() && self.shared.poisoned().is_none() {
            let kind = &self.table.kind;
            while let Some(slot) = pop() {
                let release = || kind.release(slot);
                self.shared
                    .changing("releasing a replaced page of", kind.name, release);
            }
        }
    }

    /// Makes the slot, its marks and its page exist.
    fn grow(&mut self, page: usize) {
        self.ready(page);
        if self.page(page).is_null() {
            let slot = self.table.kind.alloc(self.work());
            self.table.slots[page].set(slot);
            self.first_page = self.first_page.min(page);
        }
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn insertion(&mut self, index: u32) -> (*mut u8, *const Cell<u64>, u64) {
        let (page, row) = self.split(index);
        self.grow(page);
        let at = self.write(index);
        // SAFETY (invariants 4 and 5): this store holds the prepared page alone.
        let word = unsafe { &Kind::mask(self.page(page))[row / 64] };
        self.settle();
        (at, word, 1 << (row % 64))
    }

    /// Sets a row, replacing the value it had.
    ///
    /// # Safety
    /// `C` is this column's component.
    // Inline, so each crate that spawns compiles its own copy into its caller: the
    // store's own spawn of an empty entity (a staging's commit) would otherwise be
    // the one shared copy, called from every page.
    #[inline]
    #[track_caller]
    pub(crate) unsafe fn insert<C>(&mut self, index: u32, value: C) {
        #[cfg(debug_assertions)]
        let seen = self.seen(index);
        let (at, word, bit) = self.insertion(index);
        // SAFETY (invariants 1, 2, 4 and 5): insertion prepared this column's
        // page, which holds C; its presence word remains allocated with the row.
        let (at, word) = (at.cast::<C>(), &*word);
        if word.get() & bit != 0 {
            let (old, name) = (at.replace(value), self.table.kind.name);
            self.shared
                .changing("replacing a row of", name, || drop(old));
        } else {
            at.write(value);
            word.set(word.get() | bit);
        }
        #[cfg(debug_assertions)]
        self.did(index, crate::How::Inserted, seen);
    }

    /// Sets an absent row to the value at `from`, moved: a staged row's step.
    ///
    /// # Safety
    /// `from` is an initialized value of this column's component that the
    /// caller gives up, so it is moved once and never dropped where it was.
    #[track_caller]
    pub(crate) unsafe fn insert_moved(&mut self, index: u32, from: *const u8) {
        #[cfg(debug_assertions)]
        let seen = self.seen(index);
        let (page, row) = self.split(index);
        self.grow(page);
        let at = self.write(index);
        let word = &Kind::mask(self.page(page))[row / 64];
        self.settle();
        assert!(
            word.get() >> (row % 64) & 1 == 0,
            "a staged row lands on none"
        );
        // SAFETY: `at` is row `row` of a page that is now this store's alone,
        // absent, and of the component `from` holds; the bit is set after.
        from.copy_to_nonoverlapping(at, self.table.kind.size);
        word.set(word.get() | 1 << (row % 64));
        #[cfg(debug_assertions)]
        self.did(index, crate::How::Inserted, seen);
    }

    /// Takes a row out, if it is present.
    ///
    /// # Safety
    /// `C` is this column's component.
    #[track_caller]
    pub(crate) unsafe fn take<C>(&mut self, index: u32) -> Option<C> {
        #[cfg(debug_assertions)]
        self.did(index, crate::How::Removed, self.seen(index));
        // SAFETY: `vacate` cleared the row's bit, so the value is moved out once.
        Some(self.vacate(index)?.cast::<C>().read())
    }

    /// Makes a present row absent and returns its address. The value is still
    /// there, and is the caller's to move out or drop, once.
    pub(crate) fn vacate(&mut self, index: u32) -> Option<*mut u8> {
        if !self.has(index) {
            return None;
        }
        let (page, row) = self.split(index);
        let at = self.write(index);
        // SAFETY: the row is present in a page that is now this store's alone.
        let word = unsafe { &Kind::mask(self.page(page))[row / 64] };
        word.set(word.get() & !(1 << (row % 64)));
        self.settle();
        Some(at)
    }

    /// Removes a row, if it is present, and drops its value: a despawn's step.
    #[track_caller]
    pub(crate) fn remove(&mut self, index: u32) {
        #[cfg(debug_assertions)]
        self.did(index, crate::How::Despawned, self.seen(index));
        let (row, kind) = (self.vacate(index), &self.table.kind);
        if let Some(row) = row.filter(|_| kind.drops()) {
            // SAFETY: the row was present and its bit is clear, so it is dropped once.
            let drop_row = || unsafe { kind.drop_one(row) };
            self.shared
                .changing("removing a row of", kind.name, drop_row);
        }
    }

    /// Records that a page slot now holds other rows than it did.
    fn replaced(&self, page: usize, revision: u64) {
        let side = &self.sides[page];
        side.floor.set(revision);
        self.sides[page].newest.set(revision);
        side.hashed.set(false);
        self.newest.set(revision);
    }

    /// Removes every row.
    pub(crate) fn clear(&mut self) {
        let empty = self.incoming(&Table::new(self.table.kind.clone()));
        let revision = self.shared.advance();
        let (held, name) = (self.install(empty, revision).0, self.table.kind.name);
        self.shared.changing("clearing", name, || drop(held));
    }

    /// The table as it is now, sharing every page. Later writes copy what they reach.
    pub(crate) fn capture(&mut self) -> Table {
        self.close();
        self.epoch.set(self.epoch.get() + 1);
        if self.work().fault(Fault::CopyOnCapture) {
            (0..self.pages()).for_each(|page| {
                let slot = self.table.slots[page].get();
                if !slot.ptr.is_null() {
                    // SAFETY: the slot is a page this table holds.
                    self.table.slots[page].set(unsafe { self.table.kind.copy(slot, self.work()) });
                    self.table.kind.release(slot);
                    self.work().add(Count::PagesCopied, 1);
                    self.work()
                        .add(Count::BytesCopied, self.table.kind.page_bytes());
                }
            });
        }
        self.table.clone()
    }

    /// A table made ready to be this column's: a reference to each of its pages,
    /// a slot for every page the column keeps marks for, and marks for each page
    /// that will change. The column's rows are as they were.
    pub(crate) fn incoming(&mut self, table: &Table) -> Table {
        for page in 0..self.pages().max(table.slots.len()) {
            if self.table.slot(page).ptr != table.slot(page).ptr {
                self.ready(page);
            }
        }
        let mut table = table.clone();
        table.slots.resize(self.sides.len(), Cell::new(Slot::NONE));
        table
    }

    /// Makes a table that [`Column::incoming`] readied this column's, and returns
    /// the table it held with how many page slots changed; each reads as marked
    /// at `revision`. It allocates nothing and drops nothing, so it cannot fail:
    /// the pages the column held are the caller's to release.
    #[must_use]
    pub(crate) fn install(&mut self, table: Table, revision: u64) -> (Table, u64) {
        self.close();
        let mut changed = 0;
        self.first_page = usize::MAX;
        for page in 0..self.sides.len() {
            let incoming = table.slot(page).ptr;
            if !incoming.is_null() {
                self.first_page = self.first_page.min(page);
            }
            if self.table.slot(page).ptr != incoming {
                self.replaced(page, revision);
                changed += 1;
            }
        }
        self.epoch.set(self.epoch.get() + 1);
        (std::mem::replace(&mut self.table, table), changed)
    }

    /// The index of a row of a page.
    #[inline]
    fn index(&self, page: usize, row: usize) -> u32 {
        (page << self.shift | row) as u32
    }
}

impl Drop for Column {
    /// Releases the column's pages. A poisoned store releases none, and so runs
    /// no `Drop` of a component after one has panicked: what it holds is leaked.
    fn drop(&mut self) {
        let kind = self.table.kind.clone();
        let table = std::mem::replace(&mut self.table, Table::new(kind.clone()));
        if self.shared.poisoned().is_some() {
            return std::mem::forget(table);
        }
        // The table goes first: a slot of the list has no destructor, so the
        // pages still in it are leaked if a row of the table panics.
        let retired = std::mem::take(self.retired.get_mut());
        self.shared.changing("dropping", kind.name, || {
            drop(table);
            retired.into_iter().for_each(|slot| kind.release(slot));
        });
    }
}

impl Column {
    /// Makes `pages` sides, closing the prepared page's writes first: the pointer
    /// to its recent bits points into the sides.
    fn grow_sides(&mut self, pages: usize) {
        self.close();
        self.sides.resize_with(pages, Side::default);
    }
}
