pub(super) fn write(w: &mut String) {
    w.push_str(
        r#"
mod rows {
    pub trait Row: Copy {
        const WIDTH: usize;
        fn read(bytes: &[u8]) -> Self;
    }

    #[derive(Clone)]
    enum Storage<R> {
        Owned(alloc::vec::Vec<R>),
        Lent(&'static [u8]),
    }

    /// Fixed-width rows, owned or read from validated static plan bytes.
    #[derive(Clone)]
    pub struct Rows<R> {
        storage: Storage<R>,
    }

    impl<R> Default for Rows<R> {
        fn default() -> Self {
            Self { storage: Storage::Owned(alloc::vec::Vec::new()) }
        }
    }

    impl<R> From<alloc::vec::Vec<R>> for Rows<R> {
        fn from(rows: alloc::vec::Vec<R>) -> Self {
            Self { storage: Storage::Owned(rows) }
        }
    }

    impl<R: Row> Rows<R> {
        // Only the validating decoder may lend bytes to a table.
        pub(super) fn lent(bytes: &'static [u8]) -> Self {
            Self { storage: Storage::Lent(bytes) }
        }

        /// Number of rows.
        #[inline]
        pub fn len(&self) -> usize {
            match &self.storage {
                Storage::Owned(rows) => rows.len(),
                Storage::Lent(bytes) => bytes.len() / R::WIDTH,
            }
        }

        /// Whether the table has no rows.
        #[inline]
        pub fn is_empty(&self) -> bool {
            self.len() == 0
        }

        /// Read one row by index.
        #[inline]
        pub fn get(&self, i: usize) -> Option<R> {
            match &self.storage {
                Storage::Owned(rows) => rows.get(i).copied(),
                Storage::Lent(bytes) => {
                    let start = i.checked_mul(R::WIDTH)?;
                    bytes.get(start..start.checked_add(R::WIDTH)?).map(R::read)
                }
            }
        }

        /// Read rows in table order.
        #[inline]
        pub fn iter(&self) -> RowsIter<'_, R> {
            match &self.storage {
                Storage::Owned(rows) => RowsIter::Owned(rows.iter()),
                Storage::Lent(bytes) => RowsIter::Lent(bytes.chunks_exact(R::WIDTH)),
            }
        }

        /// Copy lent rows on first mutation and return the owned vector.
        pub fn to_mut(&mut self) -> &mut alloc::vec::Vec<R> {
            if matches!(self.storage, Storage::Lent(_)) {
                self.storage = Storage::Owned(self.iter().collect());
            }
            match &mut self.storage {
                Storage::Owned(rows) => rows,
                Storage::Lent(_) => unreachable!(),
            }
        }

        #[doc(hidden)]
        pub fn is_lent(&self) -> bool {
            matches!(self.storage, Storage::Lent(_))
        }
    }

    /// [`Rows::iter`]: rows by value, a lent table's read from its bytes in turn.
    pub enum RowsIter<'a, R> {
        Owned(core::slice::Iter<'a, R>),
        Lent(core::slice::ChunksExact<'a, u8>),
    }

    impl<R: Row> Iterator for RowsIter<'_, R> {
        type Item = R;
        #[inline]
        fn next(&mut self) -> Option<R> {
            match self {
                RowsIter::Owned(rows) => rows.next().copied(),
                RowsIter::Lent(rows) => rows.next().map(R::read),
            }
        }
        #[inline]
        fn size_hint(&self) -> (usize, Option<usize>) {
            match self {
                RowsIter::Owned(rows) => rows.size_hint(),
                RowsIter::Lent(rows) => rows.size_hint(),
            }
        }
    }

    impl<R: Row> DoubleEndedIterator for RowsIter<'_, R> {
        #[inline]
        fn next_back(&mut self) -> Option<R> {
            match self {
                RowsIter::Owned(rows) => rows.next_back().copied(),
                RowsIter::Lent(rows) => rows.next_back().map(R::read),
            }
        }
    }

    impl<R: Row> ExactSizeIterator for RowsIter<'_, R> {}

    impl<R: Row + core::fmt::Debug> core::fmt::Debug for Rows<R> {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.debug_list().entries(self.iter()).finish()
        }
    }

    impl<R: Row + PartialEq> PartialEq for Rows<R> {
        fn eq(&self, other: &Self) -> bool {
            self.len() == other.len() && self.iter().eq(other.iter())
        }
    }
}
pub use rows::{Rows, RowsIter};
"#,
    );
}
