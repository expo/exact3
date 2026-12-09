use super::*;
use std::ops::Range;

impl Store {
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
