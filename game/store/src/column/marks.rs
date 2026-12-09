use super::*;

/// Each row of a column marked after a revision, in order ([`Column::marked`]).
struct Marked<'a> {
    column: &'a Column,
    since: u64,
    pages: usize,
    page: usize,
    words: [u64; 8],
    w: usize,
    base: usize,
}

impl Iterator for Marked<'_> {
    type Item = (u32, bool);

    fn next(&mut self) -> Option<(u32, bool)> {
        loop {
            while let Some(word) = self.words.get_mut(self.w) {
                if *word != 0 {
                    let row = self.w << 6 | word.trailing_zeros() as usize;
                    *word &= word.wrapping_sub(1);
                    let index = (self.base | row) as u32;
                    return Some((index, self.column.has(index)));
                }
                self.w += 1;
            }
            let (column, since) = (self.column, self.since);
            let (page, side) = column.next_marked(&mut self.page, self.pages, since)?;
            let words = column.marked_rows(side, since);
            (self.words, self.w, self.base) = (words, 0, page << column.shift);
        }
    }
}

impl Column {
    /// Whether this column has a mark newer than the consumer.
    pub fn any_marked(&self, since: Revision) -> bool {
        self.shared.whole();
        self.close();
        self.newest.get() > since.0
    }
    /// Whether one row, including an absent row, was marked after the consumer.
    pub fn row_marked(&self, index: u32, since: Revision) -> bool {
        self.shared.whole();
        self.close();
        self.sides
            .get(index as usize >> self.shift)
            .is_some_and(|side| {
                side.floor.get() > since.0
                    || side
                        .marks
                        .get(index as usize & ((1 << self.shift) - 1))
                        .is_some_and(|mark| mark.get() > since.0)
            })
    }

    /// How many pages a reader since `since` walks: none when no mark is newer.
    fn marked_extent(&self, since: u64) -> usize {
        self.shared.whole();
        self.close();
        match self.newest.get() > since {
            true => self.sides.len(),
            false => 0,
        }
    }

    /// The next page from `page` on with a mark newer than `since`, and its
    /// number, each page probed counted; `page` is left after it.
    fn next_marked(&self, page: &mut usize, pages: usize, since: u64) -> Option<(usize, &Side)> {
        while let Some(side) = self.sides[..pages].get(*page) {
            let at = std::mem::replace(page, *page + 1);
            self.work().add(Count::MarkPagesProbed, 1);
            if self.work().fault(Fault::ExcessMarkScan) {
                std::hint::black_box(side.newest.get());
                self.work().add(Count::MarkPagesProbed, 1);
            }
            if side.newest.get() > since {
                return Some((at, side));
            }
        }
        None
    }

    /// The pages that hold a row marked after `since`, in order.
    fn marked_sides(&self, since: u64) -> impl Iterator<Item = (usize, &Side)> {
        let (mut page, pages) = (0, self.marked_extent(since));
        std::iter::from_fn(move || self.next_marked(&mut page, pages, since))
    }

    /// A word for each 64 rows of a page naming those marked after `since`. A page
    /// a restore replaced reads whole; otherwise only the marks of the rows its
    /// recent bits name are probed, or all of a word's when `since` is older or
    /// past a quarter of its rows are named, which reading in order makes cheaper.
    pub(super) fn marked_rows(&self, side: &Side, since: u64) -> [u64; 8] {
        let (mut words, [now, before]) = ([0; 8], &side.recent);
        let whole = side.floor.get() > since;
        let every = self.work().fault(Fault::ProbeEveryMark) || since < side.from[1].get();
        let older = since < side.from[0].get();
        for (w, marks) in side.marks.chunks_exact(64).enumerate().take(8) {
            let mut candidates = match older {
                true => now[w].get() | before[w].get(),
                false => now[w].get(),
            };
            if whole {
                words[w] = !0;
            } else if every || candidates.count_ones() > 16 {
                self.work().add(Count::RowMarksProbed, 64);
                words[w] = marks
                    .iter()
                    .rev()
                    .fold(0, |at, m| at << 1 | (m.get() > since) as u64);
            } else {
                while candidates != 0 {
                    let row = candidates.trailing_zeros() as usize;
                    candidates &= candidates - 1;
                    self.work().add(Count::RowMarksProbed, 1);
                    let after = marks.get(row).is_some_and(|mark| mark.get() > since);
                    words[w] |= u64::from(after) << row;
                }
            }
        }
        words
    }

    /// Each row marked after `since`, in order, with whether it is present. Pages
    /// whose newest mark is older are skipped, and nothing is allocated.
    pub fn marked(&self, since: u64) -> impl Iterator<Item = (u32, bool)> + '_ {
        let pages = self.marked_extent(since);
        Marked {
            column: self,
            since,
            pages,
            page: 0,
            words: [0; 8],
            w: 8,
            base: 0,
        }
    }

    pub fn marked_words(&self, since: u64) -> impl Iterator<Item = (usize, [u64; 8], bool)> + '_ {
        self.marked_sides(since).map(move |(page, side)| {
            let whole = side.floor.get() > since;
            let words = self.marked_rows(side, since);
            (
                page,
                words,
                whole || self.work().fault(Fault::PageSpanWhole),
            )
        })
    }

    /// Each page with a row marked after `since`: its number, and the rows from
    /// its first marked row to its last. A page a restore replaced is marked whole.
    pub fn marked_pages(&self, since: u64) -> impl Iterator<Item = (usize, Range<usize>)> + '_ {
        self.marked_sides(since).filter_map(move |(page, side)| {
            let words = self.marked_rows(side, since);
            let first = words.iter().position(|w| *w != 0)?;
            let last = words.iter().rposition(|w| *w != 0)?;
            let first = first * 64 + words[first].trailing_zeros() as usize;
            Some((
                page,
                first..last * 64 + 64 - words[last].leading_zeros() as usize,
            ))
        })
    }

    /// Page indices with any row marked after `since`, including pages emptied
    /// by removals, without touching the presentation watermark (LLP 1183.019 A1).
    pub fn dirty_page_indices(&self, since: Revision) -> Vec<usize> {
        self.marked_sides(since.0).map(|(page, _)| page).collect()
    }
}

impl Store {
    /// Closes pending page writes before a presentation keeps its watermark.
    pub fn close_marks(&self) {
        self.shared.whole();
        self.shared.watermark.set(self.shared.revision.get());
        for column in &self.columns {
            column.close();
        }
        self.alive.close();
    }
}
