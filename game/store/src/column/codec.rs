use super::*;

impl Column {
    /// A row's hash: of its entity's index, then its canonical encoding. One
    /// component's encoding says where it ends, so the pair is one byte string.
    #[inline]
    fn row_hash(&self, index: u32, encoding: &[u8]) -> u64 {
        if self.work().fault(Fault::FoldRowWords) {
            // Seeded: each word is folded in by one multiply and one shift.
            let fold = |state: u64, word: u64| {
                let x = (state ^ word).wrapping_mul(0xff51_afd7_ed55_8ccd);
                x ^ (x >> 29)
            };
            let word = |bytes: &[u8]| bytes.iter().rev().fold(0, |w, b| w << 8 | *b as u64);
            let words = encoding.chunks(8).map(word);
            return words.fold(fold(0x9e37_79b9_7f4a_7c15, index as u64), fold);
        }
        let mut hash = Hasher::new();
        hash.u64(index as u64);
        hash.raw(encoding);
        hash.finish()
    }

    /// The hash of the column's rows, or zero when it holds none.
    ///
    /// A row hashes as its entity's index and its canonical encoding. A page's
    /// value is the wrapping sum of its rows' hashes, cached until the page is
    /// written (`cached` false computes every one again); the root is the sum of
    /// the pages' values, mixed with the column's id. A sum does not depend on how
    /// rows are grouped, so the root is the same at any page size.
    ///
    /// The column is held for reading meanwhile: a row held for writing refuses
    /// the hash, naming `at`.
    pub fn root(&self, scratch: &mut Writer, cached: bool, at: At) -> u64 {
        let _reading = self.reading(at, "hashed", None);
        // A page hashed now has its hash cleared by the next write to it.
        if !self.work().fault(Fault::HashKeepsPrepared) {
            self.close();
        }
        let kind = &*self.table.kind;
        let mut sum = 0u64;
        for (page, side) in self.sides.iter().enumerate() {
            let ptr = self.page(page);
            if !(cached && side.hashed.get()) {
                let (mut value, mut bytes) = (0u64, 0u64);
                // SAFETY (both): a non-null slot is a page this table holds, each
                // row named by its mask is present, and the read hold keeps every
                // writer away.
                let rows = (!ptr.is_null()).then(|| unsafe { kind.present(ptr) });
                for row in rows.into_iter().flatten() {
                    scratch.clear();
                    unsafe { kind.encode_row(ptr, row, scratch) };
                    let hash = self.row_hash(self.index(page, row), scratch.as_bytes());
                    value = value.wrapping_add(hash);
                    bytes += scratch.as_bytes().len() as u64;
                }
                if value != 0 && self.work().fault(Fault::HashPageNumber) {
                    value = value.wrapping_add(page as u64 + 1);
                }
                side.hash.set(value);
                side.hashed.set(true);
                self.work().add(Count::BytesHashed, bytes);
            }
            sum = sum.wrapping_add(side.hash.get());
        }
        if sum == 0 {
            return 0;
        }
        let mut root = Hasher::new();
        root.u64(kind.id());
        root.u64(sum);
        root.finish()
    }

    /// The present rows, in index order.
    fn rows(&self) -> impl Iterator<Item = (*mut u8, usize, usize)> + '_ {
        let pages = (0..self.pages()).map(|page| (page, self.page(page)));
        pages
            .filter(|(_, ptr)| !ptr.is_null())
            .flat_map(move |(page, ptr)| {
                // SAFETY: a non-null slot is a page this table holds.
                unsafe { self.table.kind.present(ptr) }.map(move |row| (ptr, page, row))
            })
    }

    /// Appends the column: its runs of consecutive present rows, each a first
    /// index and a length, then every present row in index order with no tag. The
    /// runs do not follow pages, so the bytes are the same at any page size. The
    /// column is held for reading meanwhile, as [`Column::root`] holds it.
    pub fn encode(&self, w: &mut Writer, at: At) {
        let _reading = self.reading(at, "saved", None);
        let by_page = self.work().fault(Fault::SaveRunsByPage);
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for (_, page, row) in self.rows() {
            let index = self.index(page, row);
            match runs.last_mut() {
                Some((start, len)) if *start + *len == index && !(by_page && row == 0) => *len += 1,
                _ => runs.push((index, 1)),
            }
        }
        w.len(runs.len());
        for (start, len) in runs {
            w.u32(start);
            w.u32(len);
        }
        for (ptr, _, row) in self.rows() {
            // SAFETY: the row is present in a page this table holds, and the read
            // hold keeps every writer away.
            unsafe { self.table.kind.encode_row(ptr, row, w) };
        }
    }

    /// Encodes a single page's entity span `[page * page_rows, (page + 1) * page_rows)`
    /// as global-index runs `(start_entity, len)` followed by its present row bytes
    /// (LLP 1183.019 A1). Returns `false` (writing nothing) when the page is empty
    /// or unallocated. Holds the column for reading while encoding (Invariant 3).
    pub fn encode_span(&self, page: usize, w: &mut Writer, at: At) -> bool {
        let _reading = self.reading(at, "saved", None);
        if page >= self.pages() {
            return false;
        }
        let ptr = self.page(page);
        if ptr.is_null() {
            return false;
        }
        let mut runs: Vec<(u32, u32)> = Vec::new();
        // SAFETY: `ptr` is a non-null page slot held by this table, and `_reading`
        // excludes concurrent writes to this column (Invariants 1, 2, 3, 4).
        for row in unsafe { self.table.kind.present(ptr) } {
            let index = self.index(page, row);
            match runs.last_mut() {
                Some((start, len)) if *start + *len == index => *len += 1,
                _ => runs.push((index, 1)),
            }
        }
        if runs.is_empty() {
            return false;
        }
        w.len(runs.len());
        for (start, len) in runs {
            w.u32(start);
            w.u32(len);
        }
        // SAFETY: same as above; each present row is initialized and immutable under `_reading`.
        for row in unsafe { self.table.kind.present(ptr) } {
            unsafe { self.table.kind.encode_row(ptr, row, w) };
        }
        true
    }

    /// Resets this column's debug-only copy/write counters (LLP 1183.020 P1).
    pub(crate) fn reset_counters(&self) {
        #[cfg(debug_assertions)]
        {
            self.counters.pages_copied.set(0);
            self.counters.bytes_copied.set(0);
            self.counters.rows_written.set(0);
            self.counters.copied_subpages_64.set(0);
            for side in &self.sides {
                side.copied_epoch.set(0);
                side.copied_subpages.set(0);
            }
        }
    }

    /// Snapshot of this column's occupancy and CoW copy statistics (LLP 1183.020 P1).
    pub fn stats(&self) -> ColumnStats {
        self.shared.whole();
        let kind = &self.table.kind;
        let allocated_pages = self
            .table
            .slots
            .iter()
            .filter(|slot| !slot.get().ptr.is_null())
            .count();
        #[cfg(debug_assertions)]
        let (pages_copied, bytes_copied, rows_written, copied_subpages_64) = (
            self.counters.pages_copied.get(),
            self.counters.bytes_copied.get(),
            self.counters.rows_written.get(),
            self.counters.copied_subpages_64.get(),
        );
        #[cfg(not(debug_assertions))]
        let (pages_copied, bytes_copied, rows_written, copied_subpages_64) = (0, 0, 0, 0);
        ColumnStats {
            id: kind.id(),
            name: kind.name(),
            class: kind.class(),
            row_bytes: kind.size,
            page_rows: kind.rows,
            live_rows: self.table.len(),
            allocated_pages,
            page_slots: self.table.slots.len(),
            pages_copied,
            bytes_copied,
            rows_written,
            copied_subpages_64,
        }
    }

    /// Rewrites saved runs and rows together. `row` consumes exactly one old row;
    /// false removes it. Refuses unordered, empty or overflowing runs and trailing bytes.
    pub fn rewrite_saved(
        bytes: &[u8],
        allocator: &crate::Capture,
        mut row: impl FnMut(
            &mut exact_game_data::Reader,
            &mut Writer,
        ) -> Result<bool, exact_game_data::DecodeError>,
    ) -> Result<Vec<u8>, exact_game_data::DecodeError> {
        use exact_game_data::{DecodeError, Reader};
        let mut r = Reader::new(bytes);
        let mut runs = Vec::new();
        let mut end = 0;
        for _ in 0..r.count()? {
            let (start, len) = (r.u32()?, r.u32()?);
            let next = start
                .checked_add(len)
                .filter(|next| {
                    len > 0
                        && start >= end
                        && *next <= allocator.len
                        && (start..*next).all(|i| allocator.alive.has(i))
                })
                .ok_or(DecodeError::Invalid {
                    at: r.position(),
                    what: exact_game_data::shown("ordered live rows; repair the save"),
                })?;
            runs.push(start..next);
            end = next;
        }
        let mut kept: Vec<(u32, u32)> = Vec::new();
        let mut values = Writer::new();
        for index in runs.into_iter().flatten() {
            let mut value = Writer::new();
            if row(&mut r, &mut value)? {
                match kept.last_mut() {
                    Some((start, len)) if *start + *len == index => *len += 1,
                    _ => kept.push((index, 1)),
                }
                values.raw(value.as_bytes());
            }
        }
        r.finish()?;
        let mut out = Writer::new();
        out.len(kept.len());
        for (start, len) in kept {
            out.u32(start);
            out.u32(len);
        }
        out.raw(values.as_bytes());
        Ok(out.into_bytes())
    }
}
