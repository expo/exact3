//! Holds: who may read or write which rows of a column (LLP 1183 D4).
//!
//! A hold covers one row (`get`, `require`) or the rows a query's terms match. A
//! query takes one hold on each of its columns and nothing per row. A single-row
//! access scans the live holds, and conflicts with a query's only when its entity
//! matches that query's shape, so reading another entity's component inside a loop
//! over a mutable query works when that entity is outside the query's rows.
//!
//! A guard reaches its row when its caller dereferences it. A slice a dense
//! traversal lends is the store's own reference, formed before the call it is
//! lent to and live until that call returns, so no caller can keep a second
//! reference apart from it. The hold a slice is lent under, on the whole of a
//! written column, is therefore checked whatever fault is injected: it is
//! refused where it meets any hold, and every hold that meets it is refused,
//! before a reference to a row is formed (LLP 1183.005 P1).

use crate::column::Column;
use std::cell::RefCell;
use std::panic::Location;

/// Where a hold was taken, for the refusal that names it.
pub type At = &'static Location<'static>;

/// The row of a hold that covers a shape's rows. No entity index reaches it.
pub(crate) const ROWS: u32 = u32::MAX;

/// The most terms a query has, and the most `with` and `without` filters.
pub(crate) const TERMS: usize = 6;
pub(crate) const FILTERS: usize = 4;

/// The rows a query matches: the columns it requires and the ones it excludes. It
/// has room for every term and every filter a query may have. A column read with
/// its fallback matches the fallback's rows too; the fallback is found by its slot
/// among the store's columns, so a shape, copied into every hold, stays small.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    columns: [*const Column; TERMS + FILTERS],
    /// The store's columns, for a fallback's slot; null in a shape with none.
    store: *const Column,
    len: u8,
    /// Bit `i` is set when `columns[i]` is excluded.
    excluded: u16,
    /// Bit `i` is set when `columns[i]` is read with its fallback.
    fell: u16,
}

impl Shape {
    pub const ALL: Shape = Shape {
        columns: [std::ptr::null(); TERMS + FILTERS],
        store: std::ptr::null(),
        len: 0,
        excluded: 0,
        fell: 0,
    };

    /// A shape of the query over the store whose columns begin at `store`.
    pub fn of(store: *const Column) -> Shape {
        Shape {
            store,
            ..Shape::ALL
        }
    }

    pub fn push(&mut self, column: &Column, fallback: bool, excluded: bool) {
        let at = self.len as usize;
        self.columns[at] = column;
        self.fell |= ((fallback && column.fallback.is_some()) as u16) << at;
        self.excluded |= (excluded as u16) << at;
        self.len += 1;
    }

    /// Each column with its optional fallback and whether it is excluded.
    pub fn terms(&self) -> impl Iterator<Item = (&Column, Option<&Column>, bool)> {
        // SAFETY: a shape names columns of the store whose holds or query carry it,
        // and `store` is that store's columns, which a fallback's slot indexes.
        // The store's columns are allocated once and outlive both.
        (0..self.len as usize).map(|i| {
            let column = unsafe { &*self.columns[i] };
            let fell = self.fell >> i & 1 == 1;
            let fallback = column
                .fallback
                .filter(|_| fell)
                .map(|slot| unsafe { &*self.store.add(slot) });
            (column, fallback, self.excluded >> i & 1 == 1)
        })
    }

    fn matches(&self, row: u32) -> bool {
        self.terms().all(|(column, fallback, excluded)| {
            let has = column.has(row) || fallback.is_some_and(|fb| fb.has(row));
            has != excluded
        })
    }

    /// Whether no entity can match both shapes: one requires a column the other
    /// excludes.
    fn disjoint(&self, other: &Shape) -> bool {
        self.terms().any(|(a, _, a_excluded)| {
            other
                .terms()
                .any(|(b, _, b_excluded)| std::ptr::eq(a, b) && a_excluded != b_excluded)
        })
    }
}

#[derive(Clone, Copy)]
struct Hold {
    row: u32,
    mutable: bool,
    live: bool,
    at: At,
    shape: Shape,
    /// The column read through this one, its fallback, or null for a hold
    /// taken on this column for itself.
    via: *const Column,
}

/// Whether a hold lends slices: one for writing on every row of a column, which
/// only a dense traversal takes.
#[cfg(debug_assertions)]
fn lends(row: u32, mutable: bool, shape: &Shape) -> bool {
    mutable && row == ROWS && shape.len == 0
}

/// The live hold that refused another.
pub(crate) struct Conflict {
    pub at: At,
    pub mutable: bool,
    pub query: bool,
    /// Whether it holds every row, which a development build's sentence says.
    #[cfg_attr(all(target_arch = "wasm32", not(debug_assertions)), allow(dead_code))]
    pub whole: bool,
    via: *const Column,
}

impl Conflict {
    /// The column whose read took this hold on its fallback, if one did.
    pub fn via(&self) -> Option<&Column> {
        // SAFETY: a hold names columns of the store whose holds carry it, and the
        // store's columns are allocated once and outlive every refusal of it.
        (!self.via.is_null()).then(|| unsafe { &*self.via })
    }
}

/// The live holds on one column, as a stack: a hold's place stays put until it is
/// released, and released tops are popped.
#[derive(Default)]
pub(crate) struct Holds {
    stack: RefCell<Vec<Hold>>,
}

impl Holds {
    /// Takes a hold on `row`, or on the rows of `shape` when `row` is [`ROWS`],
    /// for a read of `via` when this column is its fallback. With `check` false
    /// (a seeded fault) the hold is taken over any that clashes with it but one:
    /// a hold that lends slices is refused where it meets any hold, and every
    /// hold that meets one is refused.
    pub fn acquire(
        &self,
        row: u32,
        mutable: bool,
        at: At,
        shape: &Shape,
        check: bool,
        via: Option<&Column>,
    ) -> Result<u32, Conflict> {
        let mut stack = self.stack.borrow_mut();
        let clash = |h: &&Hold| {
            h.live
                && (mutable || h.mutable)
                && match (row == ROWS, h.row == ROWS) {
                    (false, false) => row == h.row,
                    (false, true) => h.shape.matches(row),
                    (true, false) => shape.matches(h.row),
                    (true, true) => !shape.disjoint(&h.shape),
                }
        };
        let found = stack.iter().position(|h| clash(&h)).filter(|_| check);
        // A release build has no fault: `check` is true there.
        #[cfg(debug_assertions)]
        let found = match check {
            true => found,
            false => {
                let lent = lends(row, mutable, shape);
                let lends = |h: &Hold| lent || lends(h.row, h.mutable, &h.shape);
                stack.iter().position(|h| clash(&h) && lends(h))
            }
        };
        if let Some(slot) = found {
            let h = &stack[slot];
            return Err(Conflict {
                at: h.at,
                mutable: h.mutable,
                query: h.row == ROWS,
                whole: h.row == ROWS && h.shape.len == 0,
                via: h.via,
            });
        }
        stack.push(Hold {
            row,
            mutable,
            live: true,
            at,
            shape: *shape,
            via: via.map_or(std::ptr::null(), |c| c as *const Column),
        });
        Ok(stack.len() as u32 - 1)
    }

    /// Releases a hold. True when none is left.
    pub fn release(&self, slot: u32) -> bool {
        let mut stack = self.stack.borrow_mut();
        stack[slot as usize].live = false;
        while stack.last().is_some_and(|h| !h.live) {
            stack.pop();
        }
        stack.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.stack.borrow().is_empty()
    }

    #[cfg(debug_assertions)]
    pub fn writer(&self, index: u32) -> Option<At> {
        let covers = |h: &&Hold| {
            h.live && h.mutable && (h.row == index || h.row == ROWS && h.shape.matches(index))
        };
        self.stack.borrow().iter().rev().find(covers).map(|h| h.at)
    }
}
