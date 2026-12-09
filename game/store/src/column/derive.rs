use super::*;

impl Column {
    /// Sets each row of a page of `D` to `copy` of its row of `S` when every row of
    /// the source is present and named by `words`, and `test` accepts them. False,
    /// and nothing written, otherwise.
    fn derive_whole<S, D: Copy>(
        &mut self,
        page: usize,
        source: *mut u8,
        words: &[u64],
        test: &mut impl FnMut(&[S]) -> bool,
        copy: &mut impl FnMut(&S) -> D,
    ) -> bool {
        let rows = self.table.kind.rows;
        // SAFETY: `source` is a page of another column's table.
        let full = unsafe { Kind::mask(source)[..rows / 64].iter() }.all(|w| w.get() == !0);
        #[cfg(debug_assertions)]
        let full = full && self.watching.bits.get() == 0;
        if !(full && words.iter().all(|w| *w == !0)) {
            return false;
        }
        // SAFETY: every row of `source` is present and of `S`, and no write reaches
        // it: `S` is another column, and the store is borrowed whole.
        let from = unsafe { std::slice::from_raw_parts(source.add(offset_of::<S>()).cast(), rows) };
        if !test(from) {
            return false;
        }
        self.grow(page);
        self.prepare(page);
        let (at, work) = (self.hot.get().0, self.work());
        let rewrite = work.fault(Fault::RewriteDerivedPresence);
        // SAFETY: the page is prepared, so this store's alone.
        let mask = unsafe { &Kind::mask(at)[..rows / 64] };
        let present = || {
            for word in mask.iter().filter(|w| w.get() != !0 || rewrite) {
                word.set(!0);
                work.add(Count::DerivedPresenceWrites, 1);
            }
        };
        let early = work.fault(Fault::DerivePresenceFirst);
        if early {
            present();
        }
        let unwound = Unwound(self, page);
        let to = at.wrapping_add(offset_of::<D>()).cast::<D>();
        for (row, s) in from.iter().enumerate() {
            // SAFETY: a place of `D` in a page this store alone holds. `D` is
            // `Copy`, so the value it replaces needs no drop; the slot holds a
            // whole `D` before and after, and is made present only after the last.
            unsafe { to.add(row).write(copy(s)) };
        }
        std::mem::forget(unwound);
        if !early {
            present();
        }
        let revision = self.shared.advance();
        let side = &self.sides[page];
        side.floor.set(revision);
        side.newest.set(revision);
        self.newest.set(revision);
        work.add(Count::RowsWritten, rows as u64);
        work.add(Count::DerivedBytesWritten, (rows * size_of::<D>()) as u64);
        work.add(Count::FloorsSet, 1);
        true
    }
}

/// Marks the present rows of a page whose whole derivation unwound: each holds
/// its old value or a new one, unmarked.
struct Unwound<'c>(&'c Column, usize);

impl Drop for Unwound<'_> {
    fn drop(&mut self) {
        let Unwound(column, page) = *self;
        let mut words = [0u64; 8];
        // SAFETY: the page was prepared, so its table holds it.
        let mask = unsafe { Kind::mask(column.page(page)) };
        words.iter_mut().zip(mask).for_each(|(w, m)| *w = m.get());
        let words = &words[..column.table.kind.rows / 64];
        column.publish(page, words, column.shared.advance());
    }
}

impl Store {
    /// Sets `D` from `S` on rows of `S` marked after `since`, a page at a time: a
    /// derived column that follows a saved one. `pick` is given the store, a
    /// page's number and a word for each 64 of its rows naming those marked; it
    /// clears the rows not to set, and writes no `S`. Each row left that holds an
    /// `S` is set to `f` of it and marked once, and each page of `D` is prepared
    /// once. A column of `S` marked nowhere after `since` is not walked.
    ///
    /// # Panics
    /// When `S` and `D` are one component: a row would be read as it is written.
    #[track_caller]
    pub fn derive_marked<S: Stored, D: Stored + Copy>(
        &mut self,
        since: Revision,
        pick: impl FnMut(&Store, usize, &mut [u64]),
        f: impl FnMut(&S) -> D,
    ) {
        let never = |_: &S| -> D { unreachable!("no page is accepted") };
        self.derive_pages(since, pick, f, |_: &[S]| false, never);
    }

    /// As [`Store::derive_marked`], where a page of `D` may be set whole: when
    /// every row of a page of `S` is present and left by `pick`, and `whole`
    /// accepts the page's rows, the store sets each row of `D` to `copy` of its
    /// row and marks the page by its floor, at one revision. If `copy` unwinds,
    /// no row is made present, and each present row holds a whole `D` and is
    /// marked. Any other page is set a row at a time.
    #[track_caller]
    pub fn derive_pages<S: Stored, D: Stored + Copy>(
        &mut self,
        since: Revision,
        mut pick: impl FnMut(&Store, usize, &mut [u64]),
        mut f: impl FnMut(&S) -> D,
        mut whole: impl FnMut(&[S]) -> bool,
        mut copy: impl FnMut(&S) -> D,
    ) {
        self.shared.whole();
        let (s, d, mut words) = (self.slot::<S>(), self.slot::<D>(), [0u64; 8]);
        assert_ne!(s, d, "`{}` cannot be set from itself", type_name::<D>());
        let words = &mut words[..self.columns[s].kind().rows / 64];
        self.columns[s].close();
        let pages = self.columns[s].pages() * (self.columns[s].newest.get() > since.0) as usize;
        for page in 0..pages {
            self.work().add(Count::MarkPagesProbed, 1);
            let from = &self.columns[s];
            let Some(side) = from
                .sides
                .get(page)
                .filter(|side| side.newest.get() > since.0)
            else {
                continue;
            };
            let marked = from.marked_rows(side, since.0);
            words.copy_from_slice(&marked[..words.len()]);
            pick(self, page, words);
            let [from, to] = self.columns.get_disjoint_mut([s, d]).expect("two columns");
            let source = from.page(page);
            if !source.is_null() && to.derive_whole(page, source, words, &mut whole, &mut copy) {
                to.settle();
                continue;
            }
            for (i, word) in words.iter().enumerate().filter(|_| !source.is_null()) {
                // SAFETY: a non-null slot is a page `from`'s table holds.
                let mut rows = word & unsafe { Kind::mask(source)[i].get() };
                if rows == 0 {
                    continue;
                } else if to.prepared.get() != page {
                    to.grow(page);
                    to.prepare(page);
                }
                // SAFETY: `prepare` named this page: these are its rows, its marks
                // and its presence word.
                let ((at, marks, recent), mask) =
                    (to.hot.get(), unsafe { &Kind::mask(to.page(page))[i] });
                let insert =
                    rows & !mask.get() != 0 || to.work().fault(Fault::RewriteDerivedPresence);
                // SAFETY: `recent` is the prepared page's newest bits, a word for
                // each 64 of its rows.
                let now = unsafe { &*recent.add(i) };
                now.set(now.get() | rows);
                while rows != 0 {
                    let row = i * 64 + rows.trailing_zeros() as usize;
                    rows &= rows - 1;
                    // SAFETY: the row is present in `from`, a column of `S` that is
                    // not `to`, so no write here reaches it.
                    let value = f(unsafe { &*source.add(offset_of::<S>()).cast::<S>().add(row) });
                    #[cfg(debug_assertions)]
                    let seen = to.seen(to.index(page, row));
                    // SAFETY: the page is this store's alone and holds `D`s, which
                    // are `Copy`, so one replaced needs no drop; the presence bit is
                    // set after the row is written.
                    unsafe { at.add(offset_of::<D>()).cast::<D>().add(row).write(value) };
                    unsafe { (*marks.add(row)).set(to.shared.advance()) };
                    if insert {
                        mask.set(mask.get() | 1 << (row % 64));
                        to.work().add(Count::DerivedPresenceWrites, 1);
                    }
                    to.work().add(Count::RowsWritten, 1);
                    to.work()
                        .add(Count::DerivedBytesWritten, std::mem::size_of::<D>() as u64);
                    to.work().add(Count::RowsMarked, 1);
                    #[cfg(debug_assertions)]
                    to.did(to.index(page, row), crate::How::Inserted, seen);
                }
            }
            to.settle();
        }
    }
}
