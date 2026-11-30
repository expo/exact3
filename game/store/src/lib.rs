//! The engine's storage (LLP 1183 D3 to D5): entities, and one column a component
//! of pages indexed by entity.
//!
//! - **Nothing moves.** An entity's index is its row in every column.
//! - **Pages are shared by reference.** A [`Capture`] copies page tables, never
//!   pages; the first write to a shared page copies that page. A store with no
//!   capture alive copies nothing.
//! - **A query takes one hold a column** and nothing per row; a single-row access
//!   scans the live holds ([`Store::get`], [`Store::query`]).
//! - **A write marks its row** with the store's [`Revision`], which advances at
//!   every marking write. Reading through a [`Mut`] marks nothing. The first write
//!   to a page pays the page's work; the writes to it that follow pay the mark.
//! - **A page caches the sum of its rows' hashes** until it is written, and the sum
//!   does not depend on the rows a page holds.
//!
//! Everything mutable hangs off a [`Store`]; two stores share nothing but the pages
//! a capture carried from one to the other.
//!
//! The store is not an interface of the engine for a game: a game reaches its
//! entities through the core's `World`, whose operations keep what the store does
//! not know of, such as the hierarchy's lists.
//!
//! # What makes this sound
//!
//! The engine's `unsafe` is in this crate; outside it there is only the call by
//! which a simulation passes on a seeded fault and the binding of `WorldPose` to
//! its layout-identical `Transform` fallback. It rests on ten invariants. No
//! sequence of safe calls breaks one: each is upheld by a type or by a check that
//! refuses, and `tests/sound.rs` and `tests/poison.rs` try each, under Miri
//! (`scripts/miri`).
//!
//! 1. **A page's presence bits name exactly its initialized rows.** A bit is set
//!    after its row is written (an insert, a page copy's clone, a load, a staged
//!    row) and cleared before its value is moved out or dropped (a remove, a
//!    despawn, a staged row installed). The rows of
//!    a page that nothing holds any longer are dropped by its bits, which are
//!    cleared before the page is used again.
//! 2. **A column's rows are of its kind's type.** A [`Kind`] is made by a
//!    constructor that takes the type, and its layout and functions are private. A
//!    page is copied as bytes only through `C: Copy` ([`Kind::saved`],
//!    [`Kind::derived`]) and cloned row by row otherwise. Every typed access checks
//!    the column's type ([`Store::get`]), and [`Store::install`] refuses a capture
//!    whose columns are not this store's.
//! 3. **A reference to a row is under a hold, and a hold for writing excludes every
//!    other on its rows.** A [`Ref`] or a [`Mut`] owns a hold or is yielded under
//!    its query's, and a slice a dense traversal lends ([`Query::for_each_run`])
//!    is under its query's, on the whole of each written column, for one call,
//!    over a page made this store's before the call. A guard reaches its row
//!    when its caller dereferences it; a slice is the store's own reference for
//!    the whole of its call, so the hold it is lent under is checked whatever
//!    fault is injected, before a reference to a row is formed: it is refused
//!    where it meets any hold, and every hold that meets it is refused
//!    (`tests/lent.rs`). A query takes all of its holds or none. Hashing,
//!    saving and
//!    [`Store::pages`] hold their whole column for reading, and refuse while a row
//!    of it is held for writing. [`Term`], [`Fetch`] and [`Reads`] are sealed, so
//!    no term outside this crate yields a reference. The faults that turn a check
//!    off are injected through an `unsafe` function ([`Work::inject_unsound`]).
//! 4. **A page is allocated while anything can reach it.** A table holds a counted
//!    reference to each of its pages. A page that a write replaces is kept until
//!    the last hold on its column is released, and a query holds the column of
//!    each term and of each `with` and `without` filter, whose presence words it
//!    reads: one given a filter after it was iterated releases its holds and
//!    takes them all again. A capture, a restore and a despawn take the store
//!    whole, so no guard is alive across one.
//! 5. **A page that is written is this store's alone.** The first write to a page
//!    after a capture or a restore copies it if another table holds it. The column
//!    remembers that page, with its rows and its marks, only until the next
//!    capture, restore, hash or read of the marks.
//! 6. **An index that is alive has a generation, and a row belongs to an entity
//!    that is alive.** A spawn writes the generation first, a despawn takes every
//!    row, and a load checks the allocator and each column's runs before it reads
//!    a row ([`Store::decode_allocator`], [`Store::decode_column`]). A row is
//!    staged only for an entity of a batch the store gives next, into a page of
//!    its column's own kind that only the [`Staged`] holds; a staging holds its
//!    store's identity, and is committed only to that store while it still gives
//!    the batch next, which spawns the batch before any row moves ([`Store::commit`]).
//! 7. **A query's columns are its store's, and every column of a store has one page
//!    size.** A plan is built only by [`Store::query`], over the store the query
//!    borrows; a store's columns are made with it and never move, and
//!    [`Store::new`] refuses a kind made for another page size.
//! 8. **A store's columns and its allocator are always from one capture.**
//!    [`Store::install`] retains the incoming tables, then installs every
//!    column's table, the allocator's two and the counters, and runs none of a
//!    component's code. A load is read and checked into a capture that no store
//!    holds, and installed so, so one that is refused leaves the store as it was.
//! 9. **A panic in a component poisons the store.** The store runs a component's
//!    `Clone` when it copies a page, and its `Drop` when it drops a row: of an
//!    insert over a row, a remove, a despawn, a clear, the pages a restore
//!    replaced, the pages writes replaced once the last guard or query on their
//!    column ends, and the store's own. The store is poisoned while that code
//!    runs, and stays poisoned if it unwinds, or if a call it made back into the
//!    store was refused, caught or not. A poisoned store refuses every call
//!    but [`Store::work`], by a panic that names what it was doing and to which
//!    component, so a `Clone` or a `Drop` that calls back into its store is
//!    refused before it can change what is being copied or released; and it runs
//!    no component's code again, so dropping it leaks what it holds. No path
//!    therefore has to leave a store whole when a component panics, and none is
//!    relied on to. What does hold through a panic is the count of references
//!    to every page a table holds: a copy changes none until it is whole, and a
//!    release lowers its count before it drops a row. So a capture taken before
//!    reads pages that are allocated, with every row dropped once or never. A
//!    guard taken before reads its row still, in a page that a poisoned store
//!    never releases; its first write to a page is refused.
//! 10. **A derived fallback column shares layout, validity, and read holds with
//!     its source.** [`Store::set_fallback`] is `unsafe` and checks that the two
//!     types have the same size and alignment, that the target is derived, and
//!     that fallback depth is at most one. Every shared read of the target
//!     ([`Store::get`], [`Store::pages`], [`Store::query`]) also takes a shared
//!     hold on the source, so writing the source conflicts with reading the target.
//!     Writes to the target never touch the source.
//!
//! What a caller cannot write: a term of its own, and a kind taken apart.
//!
//! ```compile_fail,E0277
//! struct Local;
//! impl exact_game_store::Reads for &mut Local {}
//! ```
//!
//! ```compile_fail,E0616
//! let mut kind = exact_game_store::Kind::derived::<u32>(1, "count", 64);
//! kind.codec = None;
//! ```

mod column;
mod component;
mod dense;
mod guard;
mod holds;
mod lending;
mod page;
mod pages;
mod query;
mod reduce;
mod refusal;
mod staged;
#[cfg(debug_assertions)]
mod watch;
mod work;

pub use column::Column;
pub use component::{listed_slot, Class, Component, Entity, ListId, Listed, Stored};
pub use dense::{Dense, Run};
pub use guard::{Mut, Ref};
pub use holds::At;
pub use lending::OtherRows;
pub use page::{Kind, Rows, RowsOwned};
pub use pages::{Page, Pages};
pub use query::{Fetch, Iter, Query, ReadObserver, Reads, Term};
pub use reduce::Rounded;
pub use staged::Staged;
#[cfg(debug_assertions)]
pub use watch::{How, Wrote};
#[cfg(debug_assertions)]
pub use work::Tie;
pub use work::{Count, Counters, Fault, Work};

use column::Shared;
use exact_game_data::{DecodeError, Hasher, Reader, Writer};
use holds::{Conflict, Shape};
use page::Table;
use refusal::Door;
use std::any::{type_name, TypeId};
use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

/// A point in a store's sequence of marking writes. It never goes back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Revision(pub u64);

/// Components to give an entity when it is spawned: one, or a tuple of up to eight.
/// It is sealed to those, so no code outside this crate is handed the store by a
/// spawn.
pub trait Bundle: bundle::Sealed {
    #[doc(hidden)]
    fn insert(self, store: &mut Store, entity: Entity);
}

mod bundle {
    use super::Store;

    /// Constructed only after the store has established that the entity is live.
    pub struct Destination<'a> {
        pub(super) store: &'a mut Store,
        pub(super) index: u32,
    }

    pub trait Sealed {
        fn write(self, destination: Destination<'_>);
    }
}

impl<B: bundle::Sealed> Bundle for B {
    fn insert(self, store: &mut Store, entity: Entity) {
        store.live(entity);
        self.write(bundle::Destination {
            store,
            index: entity.index,
        });
    }
}

impl bundle::Sealed for () {
    fn write(self, _: bundle::Destination<'_>) {}
}

impl<C: Stored> bundle::Sealed for C {
    #[inline]
    fn write(self, dst: bundle::Destination<'_>) {
        dst.store.insert_live(dst.index, self);
    }
}

macro_rules! bundle {
    ($($T:ident),+) => {
        impl<$($T: Stored),+> bundle::Sealed for ($($T,)+) {
            #[allow(non_snake_case)]
            #[inline]
            fn write(self, dst: bundle::Destination<'_>) {
                let ($($T,)+) = self;
                $(dst.store.insert_live(dst.index, $T);)+
            }
        }
    };
}

bundle!(A);
bundle!(A, B);
bundle!(A, B, C);
bundle!(A, B, C, D);
bundle!(A, B, C, D, E);
bundle!(A, B, C, D, E, F);
bundle!(A, B, C, D, E, F, G);
bundle!(A, B, C, D, E, F, G, H);

/// A store as it was at one moment: its page tables and its allocator, sharing
/// every page with the store it was taken from.
pub struct Capture {
    tables: Vec<Table>,
    fallbacks: Vec<Option<usize>>,
    bases: Vec<(ListId, u32)>,
    generations: Table,
    alive: Table,
    len: u32,
    free: u32,
    /// Dead indexes at the terminal generation, never reused.
    retired: u32,
}

/// The tables a store held before [`Store::install`] replaced them. Dropping it
/// releases their pages, which drops the rows that nothing else holds: a caller
/// keeps it until everything that goes with the capture is in place.
#[must_use = "the pages a restore replaced are released when this is dropped"]
pub struct Replaced {
    tables: Vec<Table>,
    shared: Rc<Shared>,
    /// How many page slots of component columns changed.
    pub pages: u64,
}

impl Drop for Replaced {
    /// In column order. A row whose `Drop` panics poisons the store, and the
    /// tables after it are leaked.
    fn drop(&mut self) {
        let mut tables = std::mem::ManuallyDrop::new(std::mem::take(&mut self.tables));
        if self.shared.poisoned().is_some() {
            return;
        }
        tables.reverse();
        while let Some(table) = tables.pop() {
            let name = table.kind.name;
            self.shared.changing("restoring over", name, || drop(table));
        }
        drop(std::mem::ManuallyDrop::into_inner(tables));
    }
}

/// While it lives, its store refuses writes through `&self`.
pub struct ReadOnly<'a>(&'a Store);

impl Drop for ReadOnly<'_> {
    fn drop(&mut self) {
        self.0.shared.frozen.set(false);
    }
}

/// Entities and their components.
pub struct Store {
    columns: Vec<Column>,
    bases: Vec<(ListId, u32)>,
    /// Each index's generation, for every index ever allocated.
    generations: Column,
    /// A row for each index that is alive.
    alive: Column,
    /// Indexes ever allocated.
    len: u32,
    /// Indexes below `len` that are free.
    free: u32,
    /// Dead indexes at the terminal generation, never reused.
    retired: u32,
    /// No free index is below this.
    lowest: u32,
    shared: Rc<Shared>,
}

const GENERATIONS: u64 = exact_game_data::fnv1a(b"exact.generations");
const ALIVE: u64 = exact_game_data::fnv1a(b"exact.alive");

type ReadHold<'a> = (&'a Column, u32, Option<(&'a Column, u32)>);

impl Store {
    /// A store with no entities. Each list brings its columns, in the list's
    /// order; a list's base is the number of columns before it. Pages hold `rows`
    /// rows: 64 or 512.
    ///
    /// # Panics
    /// When a kind was made for pages of another size: a query walks every
    /// column of a store a page at a time, so they share one.
    pub fn new(rows: usize, lists: Vec<(ListId, Vec<Kind>)>) -> Store {
        for kind in lists.iter().flat_map(|(_, kinds)| kinds) {
            assert!(
                kind.rows == rows,
                "the column of `{}` was made for pages of {} rows, and the store's hold {rows}",
                kind.name,
                kind.rows
            );
        }
        let shared = Rc::new(Shared::default());
        let column = |kind: Kind| Column::new(Rc::new(kind), shared.clone());
        let (mut columns, mut bases) = (Vec::new(), Vec::new());
        for (list, kinds) in lists {
            bases.push((list, columns.len() as u32));
            columns.extend(kinds.into_iter().map(column));
        }
        Store {
            columns,
            bases,
            generations: column(Kind::saved::<u32>(GENERATIONS, "generations", rows)),
            alive: column(Kind::saved::<()>(ALIVE, "alive", rows)),
            len: 0,
            free: 0,
            retired: 0,
            lowest: 0,
            shared,
        }
    }

    /// A new store over a capture's pages, with its own revision and work. Every
    /// page reads as changed. Its columns are the captured store's, list by list.
    /// It takes a reference to each page and drops nothing.
    pub fn open(capture: &Capture) -> Store {
        let shared = Rc::new(Shared::default());
        let adopt = |table: &Table| Column::adopt(table.clone(), shared.clone());
        let mut columns: Vec<Column> = capture.tables.iter().map(adopt).collect();
        for (column, &fallback) in columns.iter_mut().zip(&capture.fallbacks) {
            column.fallback = fallback;
        }
        Store {
            columns,
            bases: capture.bases.clone(),
            generations: adopt(&capture.generations),
            alive: adopt(&capture.alive),
            len: capture.len,
            free: capture.free,
            retired: capture.retired,
            lowest: 0,
            shared,
        }
    }

    /// Binds derived column `D` to read from `S` for any entity with no row in
    /// `D`. Reading `D` checks `D` first and falls back to `S`; writing `D`
    /// reaches only `D`. Bind before either column has rows or a capture.
    /// Repeating the same binding is valid, including on a store opened from a capture.
    ///
    /// # Safety
    /// `S` and `D` must have identical memory layout and validity: every
    /// initialized `S` must be a valid `D` at the same address (for example,
    /// two `#[repr(transparent)]` wrappers over one inner type).
    pub unsafe fn set_fallback<S: Stored, D: Stored>(&mut self) {
        self.shared.whole();
        let (s, d) = (self.slot::<S>(), self.slot::<D>());
        assert_ne!(s, d, "`{}` cannot fall back to itself", type_name::<D>());
        assert_eq!(
            (std::mem::size_of::<S>(), std::mem::align_of::<S>()),
            (std::mem::size_of::<D>(), std::mem::align_of::<D>()),
            "`{}` and `{}` differ in layout",
            type_name::<S>(),
            type_name::<D>()
        );
        assert!(
            self.columns[d].kind().class() == Class::Derived,
            "`{}` is not a derived column",
            type_name::<D>()
        );
        assert!(
            self.columns[s].fallback.is_none()
                && self.columns.iter().all(|c| c.fallback != Some(d)),
            "fallback chains are not allowed"
        );
        if let Some(bound) = self.columns[d].fallback {
            assert!(
                bound == s,
                "`{}` already falls back to another column",
                type_name::<D>()
            );
            return;
        }
        for slot in [s, d] {
            let table = &self.columns[slot].table;
            if Rc::strong_count(&table.kind) != 1 {
                exact_game_data::refusal::fallback_captured(table.kind.name);
            }
            if table.len() != 0 {
                exact_game_data::refusal::fallback_populated(table.kind.name);
            }
        }
        self.columns[d].fallback = Some(s);
    }

    /// The fallback column slot of `slot`, if one is bound.
    pub fn fallback(&self, slot: usize) -> Option<usize> {
        self.shared.whole();
        self.columns[slot].fallback
    }

    #[inline]
    pub(crate) fn fallback_of(&self, column: &Column) -> Option<&Column> {
        column.fallback.map(|slot| &self.columns[slot])
    }

    /// Whether an entity has a stored row in `C`'s own column (ignoring fallback).
    #[track_caller]
    pub fn own_has<C: Stored>(&self, entity: Entity) -> bool {
        self.alive(entity) && self.column::<C>().has(entity.index)
    }

    /// Whether `index` has a stored row in the column at `slot` (ignoring fallback).
    pub fn own_has_slot(&self, slot: usize, index: u32) -> bool {
        self.shared.whole();
        self.columns[slot].has(index)
    }

    /// How many page slots `C`'s own column currently holds (ignoring fallback).
    pub fn own_pages<C: Stored>(&self) -> usize {
        self.shared.whole();
        self.column::<C>().pages()
    }

    /// What poisoned the store, if it is poisoned: what it was doing, and to which
    /// component. A poisoned store refuses every other call but [`Store::work`].
    pub fn poisoned(&self) -> Option<(&'static str, &'static str)> {
        self.shared.poisoned()
    }

    /// The column table: every list's columns, at its base.
    #[track_caller]
    pub fn columns(&self) -> &[Column] {
        self.shared.whole();
        &self.columns
    }

    /// Removes every row of the column at a slot of the column table.
    #[track_caller]
    pub fn clear(&mut self, slot: usize) {
        self.shared.whole();
        self.columns[slot].clear();
    }

    /// Where `C`'s column is. A component of a list that is not registered has no
    /// column, and asking for one is refused.
    pub fn slot<C: Component>(&self) -> usize {
        let slot = listed_slot(
            &self.bases,
            C::LIST,
            C::INDEX,
            exact_game_data::shown(type_name::<C>()),
        );
        if !self
            .columns
            .get(slot)
            .is_some_and(|c| c.kind().type_id == TypeId::of::<C>())
        {
            #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
            exact_game_data::refusal::column_mismatch(C::INDEX);
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            panic!(
                "`{}` is not the component its list registered at index {}",
                type_name::<C>(),
                C::INDEX
            );
        }
        slot
    }

    /// `C`'s column. The type was checked against the column's kind.
    #[inline]
    pub(crate) fn column<C: Component>(&self) -> &Column {
        &self.columns[self.slot::<C>()]
    }

    pub(crate) fn generations(&self) -> &Column {
        &self.generations
    }

    /// How many entities are alive.
    #[track_caller]
    pub fn len(&self) -> usize {
        self.shared.whole();
        (self.len - self.free) as usize
    }

    #[track_caller]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    fn generation(&self, index: u32) -> u32 {
        // SAFETY: the caller checked the row is present; it is a `u32`.
        unsafe { *self.generations.row(index).cast() }
    }

    /// Whether the handle names an entity that is alive.
    #[inline]
    #[track_caller]
    pub fn alive(&self, entity: Entity) -> bool {
        self.shared.whole();
        self.work().add(Count::AllocatorProbes, 1);
        self.alive.has(entity.index) && self.generation(entity.index) == entity.generation
    }

    /// The entity at an index, if one is alive there.
    #[track_caller]
    pub fn at(&self, index: u32) -> Option<Entity> {
        self.shared.whole();
        self.work().add(Count::AllocatorProbes, 1);
        let generation = self.alive.has(index).then(|| self.generation(index))?;
        Some(Entity { index, generation })
    }

    /// The lowest reusable index at or above `from`. The caller has counted a
    /// reusable free slot there, so every candidate has a generation.
    fn first_free(&self, mut from: u32) -> u32 {
        if self.retired == 0 {
            return self.alive.first_absent(from);
        }
        loop {
            let index = self.alive.first_absent(from);
            self.work().add(Count::AllocatorProbes, 1);
            if self.generation(index) != u32::MAX {
                return index;
            }
            from = index + 1;
        }
    }

    /// A new entity with a bundle's components, at the lowest reusable index.
    /// Dead slots at generation `u32::MAX` are retired: each costs one index
    /// and retains its four-byte generation in saves. No old handle can recur.
    #[track_caller]
    pub fn spawn(&mut self, bundle: impl Bundle) -> Entity {
        self.shared.whole();
        let index = if self.free > self.retired {
            self.free -= 1;
            self.first_free(self.lowest)
        } else {
            self.len = self.len.checked_add(1).expect("fewer than 2^32 entities");
            self.len - 1
        };
        self.lowest = index + 1;
        // SAFETY (both): the columns hold `u32` and `()`, as `new` made them.
        unsafe {
            if !self.generations.has(index) {
                self.generations.insert(index, 0u32);
            }
            self.alive.insert(index, ());
        }
        let entity = Entity {
            index,
            generation: self.generation(index),
        };
        bundle.write(bundle::Destination { store: self, index });
        entity
    }

    /// Removes an entity and its components, in column order, and advances its
    /// index's generation. The terminal generation retires the index instead of
    /// wrapping; it is never issued by reuse. False when the handle is stale.
    #[track_caller]
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.alive(entity) {
            return false;
        }
        for column in &mut self.columns {
            column.remove(entity.index);
        }
        self.alive.remove(entity.index);
        if !self.shared.work.fault(Fault::KeepGeneration) {
            // SAFETY: the row is present and a `u32`, and the store is held whole.
            let generation = unsafe { &mut *self.generations.write(entity.index).cast::<u32>() };
            *generation = generation.saturating_add(1);
            if *generation == u32::MAX {
                self.retired += 1;
            }
        }
        self.free += 1;
        self.lowest = self.lowest.min(entity.index);
        true
    }

    #[track_caller]
    fn live(&self, entity: Entity) {
        assert!(self.alive(entity), "entity {entity} is not alive");
    }

    /// Sets a component on an entity, replacing the one it had.
    #[track_caller]
    pub fn insert<C: Stored>(&mut self, entity: Entity, value: C) {
        self.live(entity);
        self.insert_live(entity.index, value);
    }

    #[inline]
    #[track_caller]
    fn insert_live<C: Stored>(&mut self, index: u32, value: C) {
        let slot = self.slot::<C>();
        // SAFETY: `slot` checked that the column holds `C`.
        unsafe { self.columns[slot].insert(index, value) };
    }

    /// Takes a component off an entity.
    #[track_caller]
    pub fn remove<C: Stored>(&mut self, entity: Entity) -> Option<C> {
        let slot = self.alive(entity).then(|| self.slot::<C>())?;
        // SAFETY: `slot` checked that the column holds `C`.
        unsafe { self.columns[slot].take(entity.index) }
    }

    /// Whether an entity has a component.
    #[track_caller]
    pub fn has<C: Stored>(&self, entity: Entity) -> bool {
        if !self.alive(entity) {
            return false;
        }
        let column = self.column::<C>();
        column.has(entity.index)
            || self
                .fallback_of(column)
                .is_some_and(|fb| fb.has(entity.index))
    }

    /// Refuses a write while the store is read-only.
    #[track_caller]
    pub(crate) fn writable(&self, column: &Column, mutable: bool) {
        assert!(
            !(mutable && self.shared.frozen.get()),
            "`{}` cannot be written here: the world is read-only in `present` and `view`; \
             change saved state in `tick`",
            column.kind().name
        );
    }

    /// Panics naming the component, the entity and both source lines. Where
    /// either hold was taken for a read of a column that falls back to this one
    /// (`via` for the new hold), it names the column read too, with the fix that
    /// applies at `door`.
    #[cold]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn refuse(
        &self,
        column: &Column,
        entity: Option<Entity>,
        door: Door,
        mutable: bool,
        at: At,
        conflict: Conflict,
        via: Option<&Column>,
    ) -> ! {
        if let Some(read) = via.or(conflict.via()) {
            refusal::through(
                column,
                read,
                via.is_some(),
                door,
                entity,
                at,
                Some(&conflict),
            );
        }
        let name = column.kind().name;
        let how = |mutable| if mutable { "written" } else { "read" };
        let by = if conflict.query {
            "by the query"
        } else {
            "by the borrow"
        };
        match entity {
            Some(entity) => panic!(
                "`{name}` of entity {entity} is {} {by} at {}, so it cannot be {} at {at}",
                how(conflict.mutable),
                conflict.at,
                how(mutable)
            ),
            None => panic!(
                "`{name}` is {} {by} at {}, and the query at {at} can match the same \
                 entities: end the first, or add `.without::<…>()` so the two cannot overlap",
                how(conflict.mutable),
                conflict.at
            ),
        }
    }

    #[track_caller]
    fn hold(&self, slot: usize, entity: Entity, mutable: bool) -> Option<(&Column, u32)> {
        let column = &self.columns[slot];
        if !(self.alive(entity) && column.has(entity.index)) {
            return None;
        }
        self.writable(column, mutable);
        let at = Location::caller();
        let check = !self.shared.work.fault(Fault::NoHoldCheck);
        self.shared.work.add(Count::HoldsTaken, 1);
        match column
            .holds
            .acquire(entity.index, mutable, at, &Shape::ALL, check, None)
        {
            Ok(hold) => Some((column, hold)),
            Err(conflict) => {
                self.refuse(column, Some(entity), Door::Row, mutable, at, conflict, None)
            }
        }
    }

    /// An entity's component, read. `None` when the entity is stale or lacks it.
    #[track_caller]
    pub fn get<C: Stored>(&self, entity: Entity) -> Option<Ref<'_, C>> {
        let (read, hold, extra) = self.read_hold(self.slot::<C>(), entity)?;
        Some(Ref::new(read, entity.index, hold, extra))
    }

    /// Read holds on the entity's row of the column at `slot` and of its
    /// fallback, where one is bound: the column the row is read from, its hold,
    /// and the other column's. One body serves every component type.
    #[track_caller]
    fn read_hold(&self, slot: usize, entity: Entity) -> Option<ReadHold<'_>> {
        let column = &self.columns[slot];
        if !self.alive(entity) {
            return None;
        }
        let own = column.has(entity.index);
        let fb = self.fallback_of(column);
        if !own && !fb.is_some_and(|f| f.has(entity.index)) {
            return None;
        }
        let at = Location::caller();
        let check = !self.shared.work.fault(Fault::NoHoldCheck);
        self.shared.work.add(Count::HoldsTaken, 1);
        let hold = match column
            .holds
            .acquire(entity.index, false, at, &Shape::ALL, check, None)
        {
            Ok(hold) => hold,
            Err(conflict) => {
                self.refuse(column, Some(entity), Door::Row, false, at, conflict, None)
            }
        };
        let Some(fb) = fb else {
            return Some((column, hold, None));
        };
        self.shared.work.add(Count::HoldsTaken, 1);
        let fb_hold =
            match fb
                .holds
                .acquire(entity.index, false, at, &Shape::ALL, check, Some(column))
            {
                Ok(fb_hold) => fb_hold,
                Err(conflict) => {
                    column.release(hold);
                    self.refuse(
                        fb,
                        Some(entity),
                        Door::Row,
                        false,
                        at,
                        conflict,
                        Some(column),
                    );
                }
            };
        Some(if own {
            (column, hold, Some((fb, fb_hold)))
        } else {
            (fb, fb_hold, Some((column, hold)))
        })
    }

    /// An entity's component, held for writing.
    #[track_caller]
    pub fn get_mut<C: Stored>(&self, entity: Entity) -> Option<Mut<'_, C>> {
        let (column, hold) = self.hold(self.slot::<C>(), entity, true)?;
        Some(Mut::new(column, entity.index, hold))
    }

    #[track_caller]
    fn missing<C: Component>(&self, entity: Entity) -> ! {
        #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
        {
            let _ = entity;
            exact_game_data::refusal::column_missing(C::INDEX)
        }
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        {
            let state = if self.alive(entity) {
                "has no"
            } else {
                "is not alive, so it has no"
            };
            panic!("entity {entity} {state} `{}`", type_name::<C>())
        }
    }

    /// As [`Store::get`], for a component that must be there.
    #[track_caller]
    pub fn require<C: Stored>(&self, entity: Entity) -> Ref<'_, C> {
        self.get(entity)
            .unwrap_or_else(|| self.missing::<C>(entity))
    }

    /// As [`Store::get_mut`], for a component that must be there.
    #[track_caller]
    pub fn require_mut<C: Stored>(&self, entity: Entity) -> Mut<'_, C> {
        self.get_mut(entity)
            .unwrap_or_else(|| self.missing::<C>(entity))
    }

    /// `C`'s column, held for reading page by page. A row of it held for writing
    /// refuses this, naming both source lines.
    #[track_caller]
    pub fn pages<C: Stored>(&self) -> Pages<'_, C> {
        self.shared.whole();
        let at = Location::caller();
        let column = self.column::<C>();
        let reading = column.reading(at, "read by pages", None);
        let fallback = self
            .fallback_of(column)
            .map(|fb| fb.reading(at, "read by pages", Some(column)));
        Pages::new(reading, fallback)
    }

    /// A query over tuples of `&C`, `&mut C` and `Option<&C>`.
    #[track_caller]
    pub fn query<Q: Fetch>(&self) -> Query<'_, Q> {
        self.shared.whole();
        Query::new(self, Location::caller())
    }

    /// Makes a read query with the engine observer fixed for its lifetime.
    #[track_caller]
    pub fn observed_query<'w, Q: Reads>(&'w self, observer: &'w dyn ReadObserver) -> Query<'w, Q> {
        self.query().observe(observer)
    }

    /// The store's revision now. A consumer keeps the one it has read up to.
    #[track_caller]
    pub fn revision(&self) -> Revision {
        self.shared.whole();
        Revision(self.shared.revision.get())
    }

    /// Whether the column at `slot` (or its fallback) has a mark newer than `since`.
    pub fn column_any_marked(&self, slot: usize, since: Revision) -> bool {
        self.shared.whole();
        let column = &self.columns[slot];
        column.any_marked(since)
            || self
                .fallback_of(column)
                .is_some_and(|fb| fb.any_marked(since))
    }

    /// Whether `index` in the column at `slot` (or its fallback) was marked after `since`.
    pub fn column_row_marked(&self, slot: usize, index: u32, since: Revision) -> bool {
        self.shared.whole();
        let column = &self.columns[slot];
        column.row_marked(index, since)
            || self
                .fallback_of(column)
                .is_some_and(|fb| fb.row_marked(index, since))
    }

    /// Each row of the column at `slot` (or its fallback) marked after `since`,
    /// in order, with whether it is effectively present.
    pub fn column_marked(&self, slot: usize, since: u64) -> impl Iterator<Item = (u32, bool)> + '_ {
        self.shared.whole();
        let col = &self.columns[slot];
        let fb = self.fallback_of(col);
        MergeMarked {
            col,
            fb,
            a: col.marked(since).peekable(),
            b: fb.map(|f| f.marked(since).peekable()),
        }
    }

    /// Each page of the column at `slot` (or its fallback) marked after `since`,
    /// with its spanned marked rows.
    pub fn column_marked_pages(
        &self,
        slot: usize,
        since: u64,
    ) -> impl Iterator<Item = (usize, Range<usize>)> + '_ {
        self.shared.whole();
        let col = &self.columns[slot];
        MergePages {
            a: col.marked_pages(since).peekable(),
            b: self
                .fallback_of(col)
                .map(|f| f.marked_pages(since).peekable()),
        }
    }

    /// The entities whose `C` was marked after `since` and is still there, in
    /// entity order. Nothing is allocated.
    #[track_caller]
    pub fn changed<C: Stored>(&self, since: Revision) -> impl Iterator<Item = Entity> + '_ {
        self.shared.whole();
        let marked = self.column_marked(self.slot::<C>(), since.0);
        marked.filter_map(|(index, present)| present.then(|| self.at(index)).flatten())
    }

    /// The index of each row of `C` marked after `since`, in order: written, or
    /// removed. Nothing is allocated.
    #[track_caller]
    pub fn marked<C: Stored>(&self, since: Revision) -> impl Iterator<Item = u32> + '_ {
        self.shared.whole();
        self.column_marked(self.slot::<C>(), since.0)
            .map(|(index, _)| index)
    }

    /// Marked rows with their column's presence, including removals. Invariant 6
    /// makes a present row sufficient: no allocator probe is needed.
    pub fn marked_presence<C: Stored>(
        &self,
        since: Revision,
    ) -> impl Iterator<Item = (u32, bool)> + '_ {
        self.shared.whole();
        self.column_marked(self.slot::<C>(), since.0)
    }

    /// Allocator indexes marked since a revision, with the current live identity.
    /// Deaths and reused indexes remain visible; restores mark replaced pages.
    pub fn marked_entities(
        &self,
        since: Revision,
    ) -> impl Iterator<Item = (u32, Option<Entity>)> + '_ {
        self.alive
            .marked(since.0)
            .filter(|(_, present)| *present || !self.work().fault(Fault::SkipEntityDeaths))
            .map(|(index, _)| (index, self.at(index)))
    }

    /// Tests allocator marks without walking its pages or rows.
    pub fn life_marked(&self, index: Option<u32>, since: Revision) -> bool {
        index.map_or_else(
            || self.alive.any_marked(since),
            |i| self.alive.row_marked(i, since),
        )
    }

    /// Each page of `C` with a row marked after `since`: the page's number, and
    /// the rows from its first marked row to its last, so a consumer can copy one
    /// run a page ([`Store::pages`]). A removed row is marked too.
    #[track_caller]
    pub fn changed_pages<C: Stored>(
        &self,
        since: Revision,
    ) -> impl Iterator<Item = (usize, Range<usize>)> + '_ {
        self.shared.whole();
        self.column_marked_pages(self.slot::<C>(), since.0)
    }

    /// Advances the revision for a marking write outside the columns, and returns
    /// that write's mark.
    #[track_caller]
    pub fn mark(&self) -> Revision {
        self.shared.whole();
        self.shared.revision.set(self.shared.revision.get() + 1);
        self.revision()
    }

    /// Makes the store refuse writes through `&self` until the guard is dropped.
    #[track_caller]
    pub fn read_only(&self) -> ReadOnly<'_> {
        self.shared.whole();
        self.shared.frozen.set(true);
        ReadOnly(self)
    }

    /// Whether the store is read-only for now.
    #[track_caller]
    pub fn frozen(&self) -> bool {
        self.shared.whole();
        self.shared.frozen.get()
    }

    pub fn work(&self) -> &Work {
        &self.shared.work
    }

    /// The store as it is now, sharing every page.
    #[track_caller]
    pub fn capture(&mut self) -> Capture {
        self.shared.whole();
        Capture {
            tables: self.columns.iter_mut().map(Column::capture).collect(),
            fallbacks: self.columns.iter().map(|c| c.fallback).collect(),
            bases: self.bases.clone(),
            generations: self.generations.capture(),
            alive: self.alive.capture(),
            len: self.len,
            free: self.free,
            retired: self.retired,
        }
    }

    /// Every column: each component's, then the allocator's two.
    fn all_mut(&mut self) -> impl Iterator<Item = &mut Column> {
        let allocator = [&mut self.generations, &mut self.alive];
        self.columns.iter_mut().chain(allocator)
    }

    /// Makes the store what a capture of it holds, and returns the tables it held
    /// with how many page slots of component columns changed; the rows of each
    /// read as marked now.
    ///
    /// The capture's tables are retained first; then every column's table, the
    /// allocator's two and the counters are installed, with nothing dropped
    /// between them. Nothing here runs a component's code: the pages the store
    /// held are released when what is returned is dropped.
    ///
    /// # Panics
    /// When the capture is of a store with other columns: a store restores its own
    /// captures, those of a store opened over one, and a load read for it
    /// ([`Store::decode_allocator`]).
    #[track_caller]
    pub fn install(&mut self, capture: &Capture) -> Replaced {
        self.shared.whole();
        let same = |column: &Column, table: &Table| Rc::ptr_eq(&column.table.kind, &table.kind);
        assert!(
            self.columns.len() == capture.tables.len()
                && self
                    .columns
                    .iter()
                    .zip(&capture.tables)
                    .all(|(c, t)| same(c, t))
                && self
                    .columns
                    .iter()
                    .zip(&capture.fallbacks)
                    .all(|(c, f)| c.fallback == *f)
                && same(&self.generations, &capture.generations)
                && same(&self.alive, &capture.alive),
            "the capture is of another store; restore a capture of this store, or `open` it"
        );
        let tables = capture.tables.iter();
        let tables = tables.chain([&capture.generations, &capture.alive]);
        let incoming: Vec<Table> = self
            .all_mut()
            .zip(tables)
            .map(|(column, table)| column.incoming(table))
            .collect();
        let mut replaced = Replaced {
            tables: Vec::with_capacity(incoming.len()),
            shared: self.shared.clone(),
            pages: 0,
        };
        let (revision, components) = (self.shared.advance(), self.columns.len());
        for (at, (column, table)) in self.all_mut().zip(incoming).enumerate() {
            let (held, changed) = column.install(table, revision);
            replaced.pages += if at < components { changed } else { 0 };
            replaced.tables.push(held);
        }
        (self.len, self.free, self.lowest) = (capture.len, capture.free, 0);
        self.retired = capture.retired;
        replaced
    }

    /// As [`Store::install`], releasing the pages the store held at once. Returns
    /// how many page slots of component columns changed.
    #[track_caller]
    pub fn restore(&mut self, capture: &Capture) -> u64 {
        self.install(capture).pages
    }

    /// The hash of the allocator: how many indexes it has given out, which are
    /// alive, and each one's generation. It does not depend on the page size.
    pub fn allocator_root(&self, scratch: &mut Writer, cached: bool, at: At) -> u64 {
        self.shared.whole();
        let mut hash = Hasher::new();
        hash.u64(self.len as u64);
        hash.u64(self.generations.root(scratch, cached, at));
        hash.u64(self.alive.root(scratch, cached, at));
        hash.finish()
    }

    /// Appends the allocator: how many indexes it has given out, each one's
    /// generation, and which are alive.
    pub fn encode_allocator(&self, w: &mut Writer, at: At) {
        self.shared.whole();
        w.u32(self.len);
        self.generations.encode(w, at);
        self.alive.encode(w, at);
    }

    /// Reads a saved allocator into a capture that no store holds yet, with every
    /// component column empty: [`Store::decode_column`] fills it, and
    /// [`Store::restore`] installs it whole, so a load that is refused at any
    /// point leaves this store as it was. An index is alive only where it has a
    /// generation, and the allocator is refused unless every index it has given
    /// out has one. That its bytes hold a generation for every index is checked
    /// before any page is made, so what a load holds is bounded by its bytes.
    pub fn decode_allocator(&self, r: &mut Reader) -> Result<Capture, DecodeError> {
        self.shared.whole();
        let (len, work) = (r.u32()?, &self.shared.work);
        let kind = &self.generations.table.kind;
        let each = Some(std::mem::size_of::<u32>());
        let generations = Table::decode(kind, r, len, None, each, work)?;
        let within = (&generations, "a generation for every entity that is alive");
        let alive = Table::decode(&self.alive.table.kind, r, len, Some(within), None, work)?;
        if generations.len() as u32 != len {
            return Err(DecodeError::Invalid {
                at: r.position(),
                what: "a generation for every entity ever made",
            });
        }
        let retired = (0..len)
            .filter(|&index| {
                if alive.has(index) {
                    return false;
                }
                let (page, row) = (index as usize / kind.rows, index as usize % kind.rows);
                // SAFETY: decoding checked a u32 generation for every index below
                // len, and these tables are private to the incoming capture.
                unsafe { *kind.row(generations.slot(page).ptr, row).cast::<u32>() == u32::MAX }
            })
            .count() as u32;
        let empty = |column: &Column| Table::new(column.table.kind.clone());
        Ok(Capture {
            tables: self.columns.iter().map(empty).collect(),
            fallbacks: self.columns.iter().map(|c| c.fallback).collect(),
            bases: self.bases.clone(),
            free: len - alive.len() as u32,
            retired,
            generations,
            alive,
            len,
        })
    }

    /// Reads a saved column into the empty column at a slot of a capture that
    /// [`Store::decode_allocator`] made. A row of an entity that is not alive is
    /// refused before any row is read, and so is a column read twice.
    pub fn decode_column(
        &self,
        into: &mut Capture,
        slot: usize,
        r: &mut Reader,
    ) -> Result<(), DecodeError> {
        self.shared.whole();
        let (table, at) = (&into.tables[slot], r.position());
        if !table.slots.is_empty() {
            let what = "a column read once";
            return Err(DecodeError::Invalid { at, what });
        }
        let alive = (&into.alive, "rows of entities that are alive");
        let work = &self.shared.work;
        let rows = Table::decode(&table.kind, r, into.len, Some(alive), None, work)?;
        into.tables[slot] = rows;
        Ok(())
    }
}

impl Column {
    /// Releases a hold, and the pages writes replaced once none is left.
    pub(crate) fn release(&self, hold: u32) {
        self.holds.release(hold);
        self.settle();
    }
}

struct MergeMarked<'a, A: Iterator<Item = (u32, bool)>, B: Iterator<Item = (u32, bool)>> {
    col: &'a Column,
    fb: Option<&'a Column>,
    a: std::iter::Peekable<A>,
    b: Option<std::iter::Peekable<B>>,
}

impl<A, B> Iterator for MergeMarked<'_, A, B>
where
    A: Iterator<Item = (u32, bool)>,
    B: Iterator<Item = (u32, bool)>,
{
    type Item = (u32, bool);
    fn next(&mut self) -> Option<Self::Item> {
        let Some(b) = &mut self.b else {
            return self.a.next();
        };
        let fb = self.fb.unwrap();
        match (self.a.peek(), b.peek()) {
            (Some(&(ia, _)), Some(&(ib, _))) if ia < ib => {
                let (i, pa) = self.a.next().unwrap();
                Some((i, pa || fb.has(i)))
            }
            (Some(&(ia, _)), Some(&(ib, _))) if ib < ia => {
                let (i, pb) = b.next().unwrap();
                Some((i, pb || self.col.has(i)))
            }
            (Some(_), Some(_)) => {
                let (i, pa) = self.a.next().unwrap();
                let (_, pb) = b.next().unwrap();
                Some((i, pa || pb))
            }
            (Some(_), None) => {
                let (i, pa) = self.a.next().unwrap();
                Some((i, pa || fb.has(i)))
            }
            (None, Some(_)) => {
                let (i, pb) = b.next().unwrap();
                Some((i, pb || self.col.has(i)))
            }
            (None, None) => None,
        }
    }
}

struct MergePages<
    A: Iterator<Item = (usize, Range<usize>)>,
    B: Iterator<Item = (usize, Range<usize>)>,
> {
    a: std::iter::Peekable<A>,
    b: Option<std::iter::Peekable<B>>,
}

impl<A, B> Iterator for MergePages<A, B>
where
    A: Iterator<Item = (usize, Range<usize>)>,
    B: Iterator<Item = (usize, Range<usize>)>,
{
    type Item = (usize, Range<usize>);
    fn next(&mut self) -> Option<Self::Item> {
        let Some(b) = &mut self.b else {
            return self.a.next();
        };
        match (self.a.peek(), b.peek()) {
            (Some(&(pa, _)), Some(&(pb, _))) if pa < pb => self.a.next(),
            (Some(&(pa, _)), Some(&(pb, _))) if pb < pa => b.next(),
            (Some(_), Some(_)) => {
                let (p, ra) = self.a.next().unwrap();
                let (_, rb) = b.next().unwrap();
                Some((p, ra.start.min(rb.start)..ra.end.max(rb.end)))
            }
            (Some(_), None) => self.a.next(),
            (None, Some(_)) => b.next(),
            (None, None) => None,
        }
    }
}

#[cfg(doctest)]
mod reduction_key_contract {
    //! Keys use Fn; direct mutation of a captured counter is refused.
    //! ```compile_fail
    //! use exact_game_store::{Query, Stored};
    //! fn key<C: Stored>(q: &mut Query<&C>) {
    //!     let mut visits = 0;
    //!     q.min_by_key(|_| { visits += 1; visits });
    //! }
    //! ```
    //! ```compile_fail
    //! use exact_game_store::{Query, Stored};
    //! fn key<C: Stored>(q: &mut Query<&C>) {
    //!     let mut visits = 0;
    //!     q.max_by_key(|_| { visits += 1; visits });
    //! }
    //! ```
    //! ```compile_fail
    //! use exact_game_store::{Query, Stored};
    //! fn key<C: Stored>(q: &mut Query<&C>) {
    //!     let mut visits = 0.0;
    //!     q.nearest([0.0], |_| { visits += 1.0; [visits] });
    //! }
    //! ```
    //! ```
    //! use exact_game_store::{Query, Stored};
    //! fn key<C: Stored>(q: &mut Query<&C>) {
    //!     q.min_by_key(|_| 0);
    //!     q.max_by_key(|_| 0);
    //!     q.nearest([0.0], |_| [1.0]);
    //! }
    //! ```
}

mod sparse;
#[doc(hidden)]
pub use sparse::Sparse;

mod indexed;
pub use indexed::Indexed;

mod present_work;
pub use present_work::{PresentFault, PresentWork};
mod staging;
pub use indexed::Key;
pub use staging::{contract, Staging};

mod prepared;
pub use prepared::PreparedMap;

mod paged;
pub use paged::{PagedFault, PagedMut, PagedPage, PagedVec};

mod paged_difference;
pub use paged_difference::{paged_text, PagedDifference};
