//! A column's pages, read whole: for a consumer that copies runs of rows, and for
//! a loop written by hand over the pages a query would walk.

use crate::column::{Column, Reading};
use crate::component::Stored;
use crate::page::{offset_of, Kind, HEAD};
use std::cell::Cell;
use std::marker::PhantomData;
use std::mem::MaybeUninit;

/// One column held for reading, as a query's term holds it: while it lives, no row
/// of the column can be written through the store.
pub struct Pages<'w, C> {
    reading: Reading<'w>,
    fallback: Option<Reading<'w>>,
    _rows: PhantomData<&'w C>,
}

impl<'w, C: Stored> Pages<'w, C> {
    /// `reading` holds `C`, and `fallback` (when present) holds its fallback column.
    pub(crate) fn new(reading: Reading<'w>, fallback: Option<Reading<'w>>) -> Self {
        Pages {
            reading,
            fallback,
            _rows: PhantomData,
        }
    }

    fn column(&self) -> &Column {
        self.reading.column()
    }

    /// How many rows a page holds.
    pub fn rows(&self) -> usize {
        self.column().kind().rows
    }

    /// How many page slots the column has. The page of entity `i` is `i / rows()`.
    pub fn len(&self) -> usize {
        let fb = self.fallback.as_ref().map_or(0, |r| r.column().pages());
        self.column().pages().max(fb)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Changed pages, their marked row bits, and whether the floor answers every
    /// row. A floor reads no row mark; absent marked rows are removals.
    pub fn changed(
        &self,
        since: crate::Revision,
    ) -> impl Iterator<Item = (usize, [u64; 8], bool)> + '_ {
        MergeWords {
            a: self.column().marked_words(since.0).peekable(),
            b: self
                .fallback
                .as_ref()
                .map(|r| r.column().marked_words(since.0).peekable()),
        }
    }

    /// The row at an entity index, or `None` when the column has no row there.
    pub fn get(&self, index: u32) -> Option<&C> {
        let index = index as usize;
        self.page(index / self.rows())?.get(index % self.rows())
    }

    /// The page at a slot, or `None` when the column has no page there.
    pub fn page(&self, page: usize) -> Option<Page<'_, C>> {
        let primary = self.column().page(page);
        let fb = self
            .fallback
            .as_ref()
            .map_or(std::ptr::null_mut(), |r| r.column().page(page));
        let (first, second) = match (!primary.is_null(), !fb.is_null()) {
            (false, false) => return None,
            (true, false) => (primary, std::ptr::null_mut()),
            (false, true) => (fb, std::ptr::null_mut()),
            (true, true) => (primary, fb),
        };
        let rows = self.rows();
        // SAFETY: each non-null slot is a page of `rows` rows of `C` (or its
        // layout-identical fallback), held alive by this reader's holds while no
        // writer can touch either column.
        Some(unsafe {
            let slice = |ptr: *mut u8| {
                (
                    Kind::mask(ptr),
                    std::slice::from_raw_parts(ptr.add(offset_of::<C>()).cast(), rows),
                )
            };
            let (mask, rows) = slice(first);
            let fallback = (!second.is_null()).then(|| slice(second));
            Page {
                #[cfg(debug_assertions)]
                work: self.column().work(),
                #[cfg(debug_assertions)]
                skip: self.column().work().fault(crate::Fault::PageRunsSkipFirst),
                mask,
                rows,
                fallback,
            }
        })
    }
}

struct MergeWords<
    A: Iterator<Item = (usize, [u64; 8], bool)>,
    B: Iterator<Item = (usize, [u64; 8], bool)>,
> {
    a: std::iter::Peekable<A>,
    b: Option<std::iter::Peekable<B>>,
}

impl<A, B> Iterator for MergeWords<A, B>
where
    A: Iterator<Item = (usize, [u64; 8], bool)>,
    B: Iterator<Item = (usize, [u64; 8], bool)>,
{
    type Item = (usize, [u64; 8], bool);
    fn next(&mut self) -> Option<Self::Item> {
        let Some(b) = &mut self.b else {
            return self.a.next();
        };
        match (self.a.peek(), b.peek()) {
            (Some(&(pa, ..)), Some(&(pb, ..))) if pa < pb => self.a.next(),
            (Some(&(pa, ..)), Some(&(pb, ..))) if pb < pa => b.next(),
            (Some(_), Some(_)) => {
                let (page, mut wa, fa) = self.a.next().unwrap();
                let (_, wb, fb) = b.next().unwrap();
                for i in 0..8 {
                    wa[i] |= wb[i];
                }
                Some((page, wa, fa || fb))
            }
            (Some(_), None) => self.a.next(),
            (None, Some(_)) => b.next(),
            (None, None) => None,
        }
    }
}

type Mask<'p> = &'p [Cell<u64>; HEAD / 8];

/// One page of a column: its rows in index order, and which of them are present.
pub struct Page<'p, C> {
    #[cfg(debug_assertions)]
    work: &'p crate::Work,
    #[cfg(debug_assertions)]
    skip: bool,
    mask: Mask<'p>,
    rows: &'p [MaybeUninit<C>],
    fallback: Option<(Mask<'p>, &'p [MaybeUninit<C>])>,
}

impl<'p, C> Page<'p, C> {
    /// The contiguous backing rows whose initialized slots are named by [`Self::word`].
    /// A page backed by two columns refuses this borrow. Use [`Self::for_each_run`]
    /// to borrow its initialized spans.
    pub fn rows(&self) -> &'p [MaybeUninit<C>] {
        if self.fallback.is_some() {
            exact_game_data::refusal::mixed_page();
        }
        self.rows
    }

    /// The presence bits of rows `64 * word..`.
    pub fn word(&self, word: usize) -> u64 {
        let bits = self.mask[word].get();
        match self.fallback {
            Some((mask, _)) => bits | mask[word].get(),
            None => bits,
        }
    }

    /// Lends each initialized run within `range`, with its first row. Rows outside
    /// the page are refused; absent rows end a run. A slice may outlive the
    /// callback, but cannot outlive the reader holding the column:
    ///
    /// ```compile_fail
    /// use exact_game_store::{Store, Stored};
    /// fn escape<C: Stored>(store: &Store) -> &[C] {
    ///     let pages = store.pages::<C>();
    ///     let mut kept = &[][..];
    ///     pages.page(0).unwrap().for_each_run(0..pages.rows(), |_, rows| kept = rows);
    ///     kept
    /// }
    /// ```
    pub fn for_each_run(&self, range: std::ops::Range<usize>, mut run: impl FnMut(usize, &'p [C])) {
        assert!(
            range.start <= range.end && range.end <= self.rows.len(),
            "read a range within the page"
        );
        let Some((fb_mask, fb_rows)) = self.fallback else {
            let words = std::array::from_fn::<_, 8, _>(|word| self.mask[word].get());
            crate::dense::runs(&words[..self.rows.len() / 64], |start, len| {
                let (start, end) = (start.max(range.start), (start + len).min(range.end));
                #[cfg(debug_assertions)]
                let start = start + usize::from(self.skip);
                if start < end {
                    // SAFETY: invariants 1, 2 and 10 of lib.rs give initialized C rows;
                    // invariants 3 and 4 keep the reading hold and its page alive.
                    run(start, unsafe {
                        std::slice::from_raw_parts(
                            self.rows[start..end].as_ptr().cast(),
                            end - start,
                        )
                    });
                }
            });
            return;
        };
        let d_words = std::array::from_fn::<_, 8, _>(|w| self.mask[w].get());
        let s_words = std::array::from_fn::<_, 8, _>(|w| fb_mask[w].get() & !d_words[w]);
        let mut row = range.start;
        while row < range.end {
            let word = row / 64;
            let either = (d_words[word] | s_words[word]) >> (row % 64);
            if either == 0 {
                row = ((word + 1) * 64).min(range.end);
                continue;
            }
            row += either.trailing_zeros() as usize;
            if row >= range.end {
                break;
            }
            let from_d = d_words[row / 64] >> (row % 64) & 1 != 0;
            let (src_words, src_rows) = if from_d {
                (&d_words, self.rows)
            } else {
                (&s_words, fb_rows)
            };
            let start = row;
            loop {
                let ones = (!(src_words[row / 64] >> (row % 64))).trailing_zeros() as usize;
                row = (row + ones).min(range.end);
                if row >= range.end || !row.is_multiple_of(64) || src_words[row / 64] & 1 == 0 {
                    break;
                }
            }
            #[cfg(debug_assertions)]
            let start = start + usize::from(self.skip);
            if start < row {
                // SAFETY: invariants 1, 2 and 10 give initialized C rows;
                // invariants 3 and 4 keep both reading holds and pages alive.
                run(start, unsafe {
                    std::slice::from_raw_parts(src_rows[start..row].as_ptr().cast(), row - start)
                });
            }
        }
    }

    /// A row, if it is present.
    #[inline]
    pub fn get(&self, row: usize) -> Option<&'p C> {
        #[cfg(debug_assertions)]
        self.work.add(crate::Count::PresenceProbes, 1);
        if row >= self.rows.len() {
            return None;
        }
        if self.mask[row / 64].get() >> (row % 64) & 1 == 1 {
            // SAFETY: a row whose bit is set is initialized.
            return Some(unsafe { self.rows[row].assume_init_ref() });
        }
        if let Some((fb_mask, fb_rows)) = self.fallback {
            if fb_mask[row / 64].get() >> (row % 64) & 1 == 1 {
                // SAFETY: a row whose fallback bit is set is initialized and layout-identical.
                return Some(unsafe { fb_rows[row].assume_init_ref() });
            }
        }
        None
    }
}
