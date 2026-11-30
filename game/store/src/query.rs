//! Queries: the rows that have every required component, in entity order
//! (LLP 1183 D4).

use crate::column::Column;
use crate::component::{Entity, Stored};
use crate::guard::{Mut, COVERED};
use crate::holds::{At, Shape, FILTERS, ROWS, TERMS};
use crate::page::{offset_of, Kind};
use crate::refusal::{self, Door};
use crate::work::{Count, Fault, Work};
use crate::Store;
use std::marker::PhantomData;

/// What keeps the query traits closed: only this module implements them, so no
/// term outside it can yield a reference its hold does not cover, and no plan can
/// name a column of another store.
mod sealed {
    pub trait Term {}
    pub trait Fetch {}
    pub trait Reads {}
}

/// One term of a query: `&C`, `&mut C` or `Option<&C>`. No other type is a term.
///
/// # Safety
/// `item` reads only the row it is given, as shared unless `MUTABLE`.
pub unsafe trait Term: sealed::Term {
    type Item<'q>;
    type Component: Stored;
    const MUTABLE: bool;
    const REQUIRED: bool;
    /// # Safety
    /// `page` is the page of `column` (or its fallback when the column's page is
    /// absent) holding `index`, or null when the term is not required and neither
    /// has a page; `alt` is the fallback's page when both exist, else null; `row`
    /// is `index`'s place in it; the row is present when the term is required; and
    /// the query's holds are live for `'q`.
    unsafe fn item<'q>(
        column: &'q Column,
        page: *mut u8,
        alt: *mut u8,
        row: usize,
        index: u32,
    ) -> Self::Item<'q>;
}

/// The row at `row` of a page of `C`.
#[inline]
unsafe fn at<'q, C>(page: *mut u8, row: usize) -> &'q C {
    &*page.add(offset_of::<C>()).cast::<C>().add(row)
}

impl<C: Stored> sealed::Term for &C {}
impl<C: Stored> sealed::Term for &mut C {}
impl<C: Stored> sealed::Term for Option<&C> {}
impl<C: Stored> sealed::Reads for &C {}
impl<C: Stored> sealed::Reads for Option<&C> {}
impl<C: Stored> Reads for &C {}
impl<C: Stored> Reads for Option<&C> {}

// SAFETY: reads the one row, shared.
unsafe impl<C: Stored> Term for &C {
    type Item<'q> = &'q C;
    type Component = C;
    const MUTABLE: bool = false;
    const REQUIRED: bool = true;
    #[inline]
    unsafe fn item(_: &Column, page: *mut u8, alt: *mut u8, row: usize, _: u32) -> &C {
        let src = if !alt.is_null() && Kind::mask(page)[row / 64].get() >> (row % 64) & 1 == 0 {
            alt
        } else {
            page
        };
        at(src, row)
    }
}

// SAFETY: yields a guard over the one row; the guard reaches it through the table.
unsafe impl<C: Stored> Term for &mut C {
    type Item<'q> = Mut<'q, C>;
    type Component = C;
    const MUTABLE: bool = true;
    const REQUIRED: bool = true;
    #[inline]
    unsafe fn item<'q>(
        column: &'q Column,
        _: *mut u8,
        _: *mut u8,
        _: usize,
        index: u32,
    ) -> Mut<'q, C> {
        let mut guard = Mut::<C>::new(column, index, COVERED);
        if column.shared.work.fault(Fault::MarkOnBorrow) {
            guard.mark();
        }
        guard
    }
}

// SAFETY: reads the one row, shared, when its page and its bit are there.
unsafe impl<C: Stored> Term for Option<&C> {
    type Item<'q> = Option<&'q C>;
    type Component = C;
    const MUTABLE: bool = false;
    const REQUIRED: bool = false;
    #[inline]
    unsafe fn item(_: &Column, page: *mut u8, alt: *mut u8, row: usize, _: u32) -> Option<&C> {
        if !page.is_null() && Kind::mask(page)[row / 64].get() >> (row % 64) & 1 == 1 {
            return Some(at(page, row));
        }
        if !alt.is_null() && Kind::mask(alt)[row / 64].get() >> (row % 64) & 1 == 1 {
            return Some(at(alt, row));
        }
        None
    }
}

/// Each term's fallback page at the cursor's page, or null.
type Alts = [*mut u8; TERMS];

/// No term's fallback page.
const NO_ALTS: Alts = [std::ptr::null_mut(); TERMS];

/// The columns a query reads and the ones that only filter it.
pub struct Plan {
    terms: [*const Column; TERMS],
    fallbacks: [*const Column; TERMS],
    pub(crate) len: usize,
    pub(crate) mutable: u8,
    required: u8,
    filters: [*const Column; FILTERS],
    filter_fallbacks: [*const Column; FILTERS],
    filtered: usize,
    excluded: u8,
}

impl Plan {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn new(store: &Store, fill: fn(&Store, &mut Plan)) -> Self {
        let mut plan = Self {
            terms: [std::ptr::null(); TERMS],
            fallbacks: [std::ptr::null(); TERMS],
            len: 0,
            mutable: 0,
            required: 0,
            filters: [std::ptr::null(); FILTERS],
            filter_fallbacks: [std::ptr::null(); FILTERS],
            filtered: 0,
            excluded: 0,
        };
        fill(store, &mut plan);
        assert!(
            plan.required != 0,
            "a query needs one term that is not optional"
        );
        plan
    }

    fn term<T: Term>(&mut self, store: &Store) {
        let column = store.column::<T::Component>();
        self.terms[self.len] = column;
        self.fallbacks[self.len] = if T::MUTABLE {
            std::ptr::null()
        } else {
            store
                .fallback_of(column)
                .map_or(std::ptr::null(), |c| c as *const Column)
        };
        self.mutable |= (T::MUTABLE as u8) << self.len;
        self.required |= (T::REQUIRED as u8) << self.len;
        self.len += 1;
    }

    fn filter(&mut self, store: &Store, column: &Column, excluded: bool) {
        assert!(
            self.filtered < FILTERS,
            "a query takes at most four `with` and `without` filters, and `{}` would be a \
             fifth: test the fifth in the loop with `has`, or split the query",
            column.kind().name
        );
        self.filters[self.filtered] = column;
        self.filter_fallbacks[self.filtered] = store
            .fallback_of(column)
            .map_or(std::ptr::null(), |c| c as *const Column);
        self.excluded |= (excluded as u8) << self.filtered;
        self.filtered += 1;
    }

    // SAFETY (all): a plan names columns of the store its query borrows.
    pub(crate) fn column(&self, i: usize) -> &Column {
        unsafe { &*self.terms[i] }
    }

    fn fallback(&self, i: usize) -> Option<&Column> {
        (!self.fallbacks[i].is_null()).then(|| unsafe { &*self.fallbacks[i] })
    }

    fn filter_column(&self, i: usize) -> &Column {
        unsafe { &*self.filters[i] }
    }

    fn filter_fallback(&self, i: usize) -> Option<&Column> {
        (!self.filter_fallbacks[i].is_null()).then(|| unsafe { &*self.filter_fallbacks[i] })
    }

    /// The column read through `column`, its fallback, by a read term or a
    /// filter of the plan, if one is.
    fn read_through(&self, column: &Column) -> Option<&Column> {
        let column: *const Column = column;
        for i in 0..self.len {
            if self.fallbacks[i] == column {
                return Some(self.column(i));
            }
        }
        for i in 0..self.filtered {
            if self.filter_fallbacks[i] == column {
                return Some(self.filter_column(i));
            }
        }
        None
    }

    /// A column the plan writes and reads through a column that falls back to
    /// it, which no hold can allow: the column read, the one written, and
    /// [`Door::Empty`] where a `without` filter excludes the column read, so
    /// the query can write no row, else [`Door::Own`].
    fn own(&self) -> Option<(&Column, &Column, Door)> {
        for i in 0..self.len {
            if self.mutable >> i & 1 == 0 {
                continue;
            }
            let held = self.column(i);
            for f in 0..self.filtered {
                if self.excluded >> f & 1 == 1 && self.filter_fallbacks[f] == self.terms[i] {
                    return Some((self.filter_column(f), held, Door::Empty));
                }
            }
            if let Some(read) = self.read_through(held) {
                return Some((read, held, Door::Own));
            }
        }
        None
    }

    fn shape(&self, store: &Store) -> Shape {
        let mut shape = Shape::of(store.columns.as_ptr());
        for i in (0..self.len).filter(|i| self.required >> i & 1 == 1) {
            shape.push(self.column(i), self.fallback(i).is_some(), false);
        }
        for i in 0..self.filtered {
            shape.push(
                self.filter_column(i),
                self.filter_fallback(i).is_some(),
                self.excluded >> i & 1 == 1,
            );
        }
        shape
    }
}

/// The terms of a query: one [`Term`], or a tuple of up to six.
pub trait Fetch: sealed::Fetch {
    type Item<'q>;
    #[doc(hidden)]
    fn plan(store: &Store, plan: &mut Plan);
    /// # Safety
    /// As [`Term::item`], for each term in order.
    #[doc(hidden)]
    unsafe fn item<'q>(
        plan: &'q Plan,
        pages: &[*mut u8; TERMS],
        alt_pages: &[*mut u8; TERMS],
        row: usize,
        index: u32,
    ) -> Self::Item<'q>;
}

/// Terms that only read: `&C`, `Option<&C>`, and tuples of them. A read-only handle
/// on a world takes no other query.
#[diagnostic::on_unimplemented(
    message = "the query `{Self}` writes, and the world is read-only here",
    label = "a term of this query is `&mut`",
    note = "`present` and `view` only read the world: change saved state in `tick`, \
            through `&mut World`, and write a look through `Present`"
)]
pub trait Reads: Fetch + sealed::Reads {}

impl<T: Term> sealed::Fetch for T {}

impl<T: Term> Fetch for T {
    type Item<'q> = T::Item<'q>;
    fn plan(store: &Store, plan: &mut Plan) {
        plan.term::<T>(store);
    }
    #[inline]
    unsafe fn item<'q>(
        plan: &'q Plan,
        pages: &[*mut u8; TERMS],
        alt_pages: &[*mut u8; TERMS],
        row: usize,
        index: u32,
    ) -> T::Item<'q> {
        T::item(plan.column(0), pages[0], alt_pages[0], row, index)
    }
}

macro_rules! fetch {
    ($($T:ident $i:tt),+) => {
        impl<$($T: Term),+> sealed::Fetch for ($($T,)+) {}
        impl<$($T: Term + Reads),+> sealed::Reads for ($($T,)+) {}
        impl<$($T: Term + Reads),+> Reads for ($($T,)+) {}
        impl<$($T: Term),+> Fetch for ($($T,)+) {
            type Item<'q> = ($($T::Item<'q>,)+);
            fn plan(store: &Store, plan: &mut Plan) {
                $(plan.term::<$T>(store);)+
            }
            #[inline]
            unsafe fn item<'q>(
                plan: &'q Plan,
                pages: &[*mut u8; TERMS],
                alt_pages: &[*mut u8; TERMS],
                row: usize,
                index: u32,
            ) -> Self::Item<'q> {
                ($($T::item(plan.column($i), pages[$i], alt_pages[$i], row, index),)+)
            }
        }
    };
}

fetch!(A 0);
fetch!(A 0, B 1);
fetch!(A 0, B 1, C 2);
fetch!(A 0, B 1, C 2, D 3);
fetch!(A 0, B 1, C 2, D 3, E 4);
fetch!(A 0, B 1, C 2, D 3, E 4, F 5);

/// Records the columns a read-only query inspects, including its filters.
pub trait ReadObserver {
    fn column(&self, id: u64);
}

/// A query over a store. It takes its holds when it is first iterated and keeps
/// them until it is dropped; what it yields borrows from it. It holds each term's
/// column, and each filter's for reading: a `with` or `without` column is read a
/// presence word at a time, so its pages are kept as a term's are. A filter added
/// after an iteration releases the holds, and the next iteration takes them all.
///
/// [`Query::for_each`] and [`Query::for_each_entity`] are loops over pages: the
/// holds are taken once, presence is tested a word at a time, and a matching row
/// costs its item and nothing else. [`Query::iter`] yields the same rows as an
/// iterator, each with its entity.
pub struct Query<'w, Q: Fetch> {
    state: QueryState<'w>,
    _terms: PhantomData<fn() -> Q>,
}

struct QueryState<'w> {
    store: &'w Store,
    plan: Plan,
    observer: Option<&'w dyn ReadObserver>,
    at: At,
    holding: Holding,
}

impl<'w> QueryState<'w> {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn new(store: &'w Store, at: At, fill: fn(&Store, &mut Plan)) -> Self {
        Self {
            store,
            plan: Plan::new(store, fill),
            observer: None,
            at,
            holding: Holding {
                holds: [(std::ptr::null(), 0); 2 * (TERMS + FILTERS)],
                held: 0,
                whole: false,
            },
        }
    }
}

impl<'w, Q: Fetch> Query<'w, Q> {
    pub(crate) fn new(store: &'w Store, at: At) -> Self {
        Self {
            state: QueryState::new(store, at, Q::plan),
            _terms: PhantomData,
        }
    }

    pub(crate) fn store(&self) -> &'w Store {
        self.state.store
    }

    /// Observes each iteration, so a query made before a scope records in the scope.
    pub(crate) fn observe(mut self, observer: &'w dyn ReadObserver) -> Self
    where
        Q: Reads,
    {
        self.state.observer = Some(observer);
        self
    }

    /// Keeps only entities that also have `C`.
    pub fn with<C: Stored>(mut self) -> Self {
        self.refine();
        self.state
            .plan
            .filter(self.state.store, self.state.store.column::<C>(), false);
        self
    }

    /// Keeps only entities that do not have `C`.
    pub fn without<C: Stored>(mut self) -> Self {
        self.refine();
        self.state
            .plan
            .filter(self.state.store, self.state.store.column::<C>(), true);
        self
    }

    /// Releases the holds an iteration took, before a filter changes the plan:
    /// the next iteration takes the whole revised set, the filter's among them.
    fn refine(&mut self) {
        if !self.state.store.work().fault(Fault::RefineKeepsHolds) {
            self.release();
        }
    }

    /// Releases every hold the query has.
    fn release(&mut self) {
        self.state.holding.release();
    }

    /// Takes the holds and starts a scan before the first page.
    pub(crate) fn cursor(&mut self, whole: bool) -> Cursor<'_> {
        Cursor::start(
            self.state.store,
            &self.state.plan,
            self.state.observer,
            self.state.at,
            &mut self.state.holding,
            whole,
        )
    }

    /// Calls `row` with the cursor at each page, the fallback pages its rows are
    /// read from, and each matching row of it.
    #[inline(always)]
    fn scan(&mut self, entities: bool, row: impl FnMut(&Cursor<'_>, &Alts, usize)) {
        let mut cursor = self.cursor(false);
        #[cfg(debug_assertions)]
        if let Some(seed) = cursor.work.permuted() {
            return cursor.scan_permuted(seed, entities, row);
        }
        cursor.scan_rows(entities, row);
    }

    /// Calls `each` with every matching row, in entity order.
    #[inline]
    pub fn for_each(&mut self, mut each: impl FnMut(Q::Item<'_>)) {
        // SAFETY: as `Iter::next`: the row is present in every required term's
        // page, and the holds are live for the call, which is all an item lives.
        self.scan(false, |cursor, alts, row| {
            each(unsafe { cursor.item_in::<Q>(alts, row) })
        });
    }

    /// As [`Query::for_each`], with each row's entity.
    #[inline]
    pub fn for_each_entity(&mut self, mut each: impl FnMut(Entity, Q::Item<'_>)) {
        // SAFETY: as `for_each`; the cursor entered the page with its generations.
        self.scan(true, |cursor, alts, row| unsafe {
            each(cursor.entity(row), cursor.item_in::<Q>(alts, row))
        });
    }

    /// The matching rows, in entity order, each with its entity.
    pub fn iter(&mut self) -> Iter<'_, Q> {
        let cursor = self.cursor(false);
        #[cfg(debug_assertions)]
        let (cursor, shuffled) = {
            let (seed, mut cursor) = (cursor.work.permuted(), cursor);
            let shuffled = seed.map(|seed| Box::new(cursor.shuffled(seed, true).into_iter()));
            (cursor, shuffled)
        };
        Iter {
            page: cursor.first_page.wrapping_sub(1),
            cursor,
            word: usize::MAX - 1,
            bits: 0,
            low: 0,
            #[cfg(debug_assertions)]
            shuffled,
            _terms: PhantomData,
        }
    }

    /// The one matching row. None or several are refused by count.
    #[track_caller]
    pub fn one(&mut self) -> (Entity, Q::Item<'_>) {
        let mut rows = self.iter();
        let first = rows.next();
        let more = rows.count();
        match first {
            Some(row) if more == 0 => row,
            first => panic!(
                "`one` found {} rows of `{}`; it needs exactly one",
                more + first.is_some() as usize,
                std::any::type_name::<Q>()
            ),
        }
    }
}

/// The holds a query has taken, each with the column it is on.
struct Holding {
    holds: [(*const Column, u32); 2 * (TERMS + FILTERS)],
    held: usize,
    /// Whether the holds on written columns are on the whole column.
    whole: bool,
}

impl Holding {
    fn release(&mut self) {
        let taken = self.holds[..std::mem::take(&mut self.held)].iter();
        // SAFETY: every column pointer names a column of the store this query borrows.
        taken.for_each(|(column, hold)| unsafe { (**column).release(*hold) });
    }

    /// Takes a hold on every term's column, its fallback (for read terms) and a
    /// shared one on every filter's column and fallback that no term holds, or
    /// none: a column that is refused releases the holds taken before it, so a
    /// query whose refusal was caught is refused again and never iterates under
    /// part of its holds. A plan that writes a column it also reads through is
    /// refused before it takes one. With `whole`, a written column is held whole, as a
    /// dense traversal lends rows the query's shape does not name, and its plan
    /// and its holds are checked whatever fault is injected: the slices it lends
    /// are the store's own references, which no caller can keep apart from a
    /// second one. One body for every query's type: it reads nothing of the
    /// terms' types.
    #[inline(never)]
    fn take(&mut self, store: &Store, plan: &Plan, at: At, whole: bool) {
        if self.held > 0 && (self.whole || !whole) {
            return;
        }
        self.release();
        store.shared.whole();
        let lends = whole && plan.mutable != 0;
        let whole = whole && !store.work().fault(Fault::DenseShapeHold);
        self.whole = whole;
        let (work, shape) = (store.work(), plan.shape(store));
        let term = |i: usize| (plan.column(i), plan.mutable >> i & 1 == 1);
        (0..plan.len).for_each(|i| store.writable(plan.column(i), term(i).1));
        let a_term = |column: &Column| (0..plan.len).any(|i| std::ptr::eq(plan.column(i), column));
        let a_read_term = |column: &Column| {
            (0..plan.len)
                .any(|i| plan.mutable >> i & 1 == 0 && std::ptr::eq(plan.column(i), column))
        };
        let check = lends || !work.fault(Fault::NoQueryHoldCheck);
        if let Some((read, held, door)) = plan.own().filter(|_| check) {
            refusal::through(held, read, false, door, None, at, None);
        }
        let mut held = 0;
        let mut shared_mask = 0u32;
        // `via` is the column, a term's or a filter's, read through `column`, its
        // fallback; such a hold is shared and taken once. Every hold on a column
        // the plan reads through records that read, whichever term took it, so a
        // refusal names both columns in every order of the terms.
        let mut acquire = |column: &Column, mutable: bool, via: Option<&Column>| {
            if via.is_some()
                && (0..held)
                    .any(|k| shared_mask >> k & 1 == 1 && std::ptr::eq(self.holds[k].0, column))
            {
                return;
            }
            let via = if via.is_some() {
                via
            } else {
                plan.read_through(column)
            };
            column.shared.work.add(Count::HoldsTaken, 1);
            let rows = if whole && mutable {
                &Shape::ALL
            } else {
                &shape
            };
            match column.holds.acquire(ROWS, mutable, at, rows, check, via) {
                Ok(hold) => {
                    self.holds[held] = (column, hold);
                    shared_mask |= (!mutable as u32) << held;
                    held += 1;
                }
                Err(conflict) => {
                    if work.fault(Fault::KeepPartialHolds) {
                        self.held = held;
                    } else {
                        let taken = self.holds[..held].iter().rev();
                        // SAFETY: every column pointer names a column of `store`.
                        taken.for_each(|(col, hold)| unsafe { (**col).release(*hold) });
                    }
                    store.refuse(column, None, Door::Query, mutable, at, conflict, via)
                }
            }
        };
        for i in 0..plan.len {
            let (col, mutable) = term(i);
            acquire(col, mutable, None);
            if let Some(fb) = plan.fallback(i) {
                acquire(fb, false, Some(col));
            }
        }
        if !work.fault(Fault::NoFilterHold) {
            for i in 0..plan.filtered {
                let col = plan.filter_column(i);
                if !a_term(col) {
                    acquire(col, false, None);
                }
                if let Some(fb) = plan.filter_fallback(i) {
                    if !a_read_term(fb) {
                        acquire(fb, false, Some(col));
                    }
                }
            }
        }
        self.held = held;
    }
}

impl<Q: Fetch> Drop for Query<'_, Q> {
    fn drop(&mut self) {
        self.release();
    }
}

impl<'q, Q: Fetch> IntoIterator for &'q mut Query<'_, Q> {
    type Item = (Entity, Q::Item<'q>);
    type IntoIter = Iter<'q, Q>;
    fn into_iter(self) -> Iter<'q, Q> {
        self.iter()
    }
}

/// Where a scan is: the page of each term and each filter that it is in.
#[derive(Clone)]
pub(crate) struct Cursor<'q> {
    pub(crate) plan: &'q Plan,
    gens: &'q Column,
    pub(crate) work: &'q Work,
    pub(crate) pages: [*mut u8; TERMS],
    pub(crate) alt_pages: [*mut u8; TERMS],
    filters: [*mut u8; FILTERS],
    alt_filters: [*mut u8; FILTERS],
    gens_page: *mut u8,
    /// The index of the current page's first row.
    pub(crate) first: u32,
    /// No required match is possible on an earlier page.
    pub(crate) first_page: usize,
    /// The pages to scan: no required column has a page at or past it.
    pub(crate) last: usize,
    pub(crate) words: usize,
    pub(crate) shift: u32,
}

impl<'q> Cursor<'q> {
    /// Query setup depends on its plan, not on the types its rows carry.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn start(
        store: &'q Store,
        plan: &'q Plan,
        observer: Option<&dyn ReadObserver>,
        at: At,
        holding: &mut Holding,
        whole: bool,
    ) -> Self {
        if let Some(observer) = observer {
            for i in 0..plan.len {
                observer.column(plan.column(i).kind().id());
            }
            for i in 0..plan.filtered {
                observer.column(plan.filter_column(i).kind().id());
            }
        }
        holding.take(store, plan, at, whole);
        // A term with a fallback matches a row either column holds, so its pages
        // run from the lower of their first pages to the higher of their ends.
        let mut first_page = 0;
        let mut last = usize::MAX;
        let mut require = |column: &Column, fallback: Option<&Column>| {
            let (first, pages) = fallback.map_or((column.first_page, column.pages()), |fb| {
                (
                    column.first_page.min(fb.first_page),
                    column.pages().max(fb.pages()),
                )
            });
            first_page = first_page.max(first);
            last = last.min(pages);
        };
        for i in 0..plan.len {
            if plan.required >> i & 1 == 1 {
                require(plan.column(i), plan.fallback(i));
            }
        }
        for i in 0..plan.filtered {
            if plan.excluded >> i & 1 == 0 {
                require(plan.filter_column(i), plan.filter_fallback(i));
            }
        }
        let gens = store.generations();
        Self {
            plan,
            gens,
            work: store.work(),
            pages: [std::ptr::null_mut(); TERMS],
            alt_pages: [std::ptr::null_mut(); TERMS],
            filters: [std::ptr::null_mut(); FILTERS],
            alt_filters: [std::ptr::null_mut(); FILTERS],
            gens_page: std::ptr::null_mut(),
            first: 0,
            first_page: if store.work().fault(Fault::QueryScanFromZero) {
                0
            } else {
                first_page.min(last)
            },
            last,
            words: gens.kind().rows / 64,
            shift: gens.kind().rows.trailing_zeros(),
        }
    }

    #[inline(always)]
    fn scan_rows(&mut self, entities: bool, mut row: impl FnMut(&Self, &Alts, usize)) {
        for page in self.first_page..self.last {
            if !self.enter(page, entities) {
                continue;
            }
            // A page no term reads a fallback row of is scanned with the
            // fallback pages known to be absent, so no row tests for one.
            // A delivery keeps one loop, for its bytes.
            let none = self.alt_pages.iter().all(|alt| alt.is_null());
            if none && cfg!(not(target_arch = "wasm32")) {
                self.rows(&NO_ALTS, &mut row);
            } else {
                let alts = self.alt_pages;
                self.rows(&alts, &mut row);
            }
        }
    }

    #[inline(always)]
    fn rows(&self, alts: &Alts, row: &mut impl FnMut(&Self, &Alts, usize)) {
        for word in 0..self.words {
            let mut bits = self.matching(word);
            while bits != 0 {
                row(self, alts, word << 6 | bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
    }

    /// Moves to a page. False when a required column has no page there, or, when
    /// entities are asked for, no entity of it was ever made.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    pub(crate) fn enter(&mut self, page: usize, entities: bool) -> bool {
        self.work.add(Count::QueryPagesProbed, 1);
        if entities {
            self.gens_page = self.gens.page(page);
            if self.gens_page.is_null() {
                return false;
            }
        }
        for i in 0..self.plan.len {
            let primary = self.plan.column(i).page(page);
            let fb = self
                .plan
                .fallback(i)
                .map_or(std::ptr::null_mut(), |c| c.page(page));
            if primary.is_null() {
                self.pages[i] = fb;
                self.alt_pages[i] = std::ptr::null_mut();
            } else {
                self.pages[i] = primary;
                // A page whose own rows cover every fallback row reads none. A
                // delivery reads both pages there, as at a mixed page, for its bytes.
                let scanned = !fb.is_null() && cfg!(not(target_arch = "wasm32"));
                self.alt_pages[i] = match scanned && self.covers(primary, fb) {
                    true => std::ptr::null_mut(),
                    false => fb,
                };
            }
            if self.pages[i].is_null() && self.plan.required >> i & 1 == 1 {
                return false;
            }
        }
        for i in 0..self.plan.filtered {
            let primary = self.plan.filter_column(i).page(page);
            let fb = self
                .plan
                .filter_fallback(i)
                .map_or(std::ptr::null_mut(), |c| c.page(page));
            if primary.is_null() {
                self.filters[i] = fb;
                self.alt_filters[i] = std::ptr::null_mut();
            } else {
                self.filters[i] = primary;
                self.alt_filters[i] = fb;
            }
            if self.filters[i].is_null() && self.plan.excluded >> i & 1 == 0 {
                return false;
            }
        }
        self.first = (page << self.shift) as u32;
        true
    }

    /// Whether every row present in `fallback` is present in `own`, two pages
    /// at one place of a column and its fallback. It reads every presence word
    /// of both pages, and counts them as inspected.
    #[inline]
    fn covers(&self, own: *mut u8, fallback: *mut u8) -> bool {
        // SAFETY: both are pages their columns' tables hold, as `enter` read them.
        let (own, fallback) = unsafe { (Kind::mask(own), Kind::mask(fallback)) };
        let words = own.iter().zip(fallback).take(self.words);
        self.work.add(Count::WordsInspected, 2 * self.words as u64);
        words.fold(true, |all, (o, f)| all & (f.get() & !o.get() == 0))
    }

    /// The rows of a word of the current page that match: one presence word of
    /// each required term and each filter, and no row looked at on its own.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    pub(crate) fn matching(&self, word: usize) -> u64 {
        // SAFETY: every page read here is non-null and held by its column's table;
        // `enter` refused the page otherwise.
        let read = |page: *mut u8| unsafe { Kind::mask(page)[word].get() };
        let (mut bits, mut words) = (!0, 0);
        for i in (0..self.plan.len).filter(|i| self.plan.required >> i & 1 == 1) {
            let mut has = read(self.pages[i]);
            if !self.alt_pages[i].is_null() {
                has |= read(self.alt_pages[i]);
                words += 1;
            }
            bits &= has;
            words += 1;
        }
        for i in 0..self.plan.filtered {
            let present = !self.filters[i].is_null();
            let mut has = if present { read(self.filters[i]) } else { 0 };
            if !self.alt_filters[i].is_null() {
                has |= read(self.alt_filters[i]);
                words += 1;
            }
            words += present as u64;
            bits &= if self.plan.excluded >> i & 1 == 1 {
                !has
            } else {
                has
            };
        }
        self.work.add(Count::WordsInspected, words);
        if self.work.fault(Fault::MatchDropsRow) {
            bits &= !(1 << 63);
        }
        if self.work.fault(Fault::InspectEveryRow) {
            // Seeded: each row of the word is tested on its own.
            let found = (0..64).filter(|row| {
                self.work.add(Count::RowsInspected, 1);
                bits >> row & 1 == 1
            });
            return found.fold(0, |bits, row| bits | 1 << row);
        }
        self.work
            .add(Count::RowsInspected, bits.count_ones() as u64);
        bits
    }

    /// # Safety
    /// `row` is a row [`Cursor::matching`] named in the page [`Cursor::enter`]
    /// accepted, and the query's holds are live for `'q`.
    #[inline(always)]
    unsafe fn item<Q: Fetch>(&self, row: usize) -> Q::Item<'q> {
        self.item_in::<Q>(&self.alt_pages, row)
    }

    /// # Safety
    /// As [`Cursor::item`], with `alts` the page's fallback pages or none.
    #[inline(always)]
    unsafe fn item_in<Q: Fetch>(&self, alts: &Alts, row: usize) -> Q::Item<'q> {
        Q::item(self.plan, &self.pages, alts, row, self.first | row as u32)
    }

    /// # Safety
    /// As [`Cursor::item`], in a page entered with entities.
    #[inline(always)]
    unsafe fn entity(&self, row: usize) -> Entity {
        // The row is present in the generations' page because its entity is alive.
        Entity {
            index: self.first | row as u32,
            generation: *at::<u32>(self.gens_page, row),
        }
    }
}

// The order test permutes pages and their matching rows (LLP 1183.001 A10).
#[cfg(debug_assertions)]
impl Cursor<'_> {
    #[cold]
    fn scan_permuted(
        &mut self,
        seed: u64,
        entities: bool,
        mut row: impl FnMut(&Self, &Alts, usize),
    ) {
        let mut page = usize::MAX;
        for index in self.shuffled(seed, entities) {
            let at = self.seek(&mut page, index, entities);
            let alts = self.alt_pages;
            row(self, &alts, at);
        }
    }

    #[cold]
    pub(crate) fn shuffled(&mut self, seed: u64, entities: bool) -> Vec<u32> {
        let mut rows = Vec::new();
        self.scan_rows(entities, |cursor, _, row| {
            rows.push(cursor.first | row as u32)
        });
        let mix = |x: u64| (x ^ x >> 31).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let key = |x: u32| mix(mix(seed.wrapping_add(1)) ^ x as u64);
        let key = |row: &u32| (key(row >> self.shift), key(!row));
        let compare = |a: &u32, b: &u32| {
            self.work.add(Count::SortComparisons, 1);
            key(a).cmp(&key(b))
        };
        if self.work.fault(Fault::SortExtraWork) {
            for a in &rows {
                for b in rows.iter().take(3 * (rows.len().ilog2() as usize + 1)) {
                    let _ = compare(a, b);
                }
            }
        }
        rows.sort_unstable_by(compare);
        rows
    }

    fn seek(&mut self, entered: &mut usize, index: u32, entities: bool) -> usize {
        let page = (index >> self.shift) as usize;
        if *entered != page {
            assert!(self.enter(page, entities), "the walk's page must exist");
            *entered = page;
        }
        index as usize & ((1 << self.shift) - 1)
    }
}

/// The rows of a query, in entity order.
pub struct Iter<'q, Q: Fetch> {
    cursor: Cursor<'q>,
    page: usize,
    word: usize,
    bits: u64,
    /// The row of the current word's first bit.
    low: usize,
    /// The rows still to yield, when the order test permutes the walk.
    #[cfg(debug_assertions)]
    shuffled: Option<Box<std::vec::IntoIter<u32>>>,
    _terms: PhantomData<fn() -> Q>,
}

impl<'q, Q: Fetch> Iterator for Iter<'q, Q> {
    type Item = (Entity, Q::Item<'q>);

    /// Inlined whole, so a loop over a query keeps the iterator in registers; out
    /// of line, each row would reload it from memory.
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.bits != 0 {
                let row = self.low | self.bits.trailing_zeros() as usize;
                self.bits &= self.bits - 1;
                // SAFETY: the row is present in every required term's page, and in
                // the generations' page because the entity is alive; the query's
                // holds are live for `'q`, which the borrow of the query bounds.
                return Some(unsafe { (self.cursor.entity(row), self.cursor.item::<Q>(row)) });
            }
            #[cfg(debug_assertions)]
            if let Some(rows) = &mut self.shuffled {
                let row = self.cursor.seek(&mut self.page, rows.next()?, true);
                // SAFETY: as above. `shuffled` found the row in this page's
                // presence words, which nothing changes while the query borrows
                // the store, and `seek` entered the page with its generations.
                return Some(unsafe { (self.cursor.entity(row), self.cursor.item::<Q>(row)) });
            }
            self.word = self.word.wrapping_add(1);
            if self.word >= self.cursor.words {
                loop {
                    let page = self.page.wrapping_add(1);
                    if page >= self.cursor.last {
                        self.word = usize::MAX - 1;
                        return None;
                    }
                    self.page = page;
                    if self.cursor.enter(page, true) {
                        break;
                    }
                }
                self.word = 0;
            }
            self.low = self.word << 6;
            self.bits = self.cursor.matching(self.word);
        }
    }
}
