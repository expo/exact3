use super::*;
use crate::page::Table;
use exact_game_data::{DecodeError, Hasher, Reader, Writer};

/// Dirty page indices discovered for saved columns and the allocator since a baseline
/// [`Revision`] (LLP 1183.019 A1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirtyPages {
    pub columns: Vec<(usize, Vec<usize>)>,
    pub generations: Vec<usize>,
    pub alive: Vec<usize>,
}

/// A store as it was at one moment: its page tables and its allocator, sharing
/// every page with the store it was taken from.
pub struct Capture {
    tables: Vec<Table>,
    fallbacks: Vec<Option<usize>>,
    bases: Vec<(ListId, u32)>,
    generations: Table,
    pub(crate) alive: Table,
    pub(crate) len: u32,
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

impl Store {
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

    /// Total entity indices ever allocated (`len` in the allocator section).
    pub fn allocator_len(&self) -> u32 {
        self.shared.whole();
        self.len
    }

    /// Page counts `(generations_pages, alive_pages)` of the allocator columns.
    pub fn allocator_pages(&self) -> (usize, usize) {
        self.shared.whole();
        (self.generations.pages(), self.alive.pages())
    }

    /// Encodes one page of the allocator's `generations` column (LLP 1183.019 A1).
    pub fn encode_generations_span(&self, page: usize, w: &mut Writer, at: At) -> bool {
        self.shared.whole();
        self.generations.encode_span(page, w, at)
    }

    /// Encodes one page of the allocator's `alive` column (LLP 1183.019 A1).
    pub fn encode_alive_span(&self, page: usize, w: &mut Writer, at: At) -> bool {
        self.shared.whole();
        self.alive.encode_span(page, w, at)
    }

    /// Dirty page indices for each column in `saved_slots` and the allocator's
    /// two columns since `since`, without shifting the presentation watermark
    /// (LLP 1183.019 A1).
    pub fn dirty_saved_pages(&self, saved_slots: &[usize], since: Revision) -> DirtyPages {
        self.shared.whole();
        let mut columns = Vec::new();
        for &slot in saved_slots {
            let pages = self.columns[slot].dirty_page_indices(since);
            if !pages.is_empty() {
                columns.push((slot, pages));
            }
        }
        DirtyPages {
            columns,
            generations: self.generations.dirty_page_indices(since),
            alive: self.alive.dirty_page_indices(since),
        }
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
