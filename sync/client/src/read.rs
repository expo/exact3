use std::borrow::Cow;
use std::collections::{BTreeMap, btree_map::Entry};
use std::convert::Infallible;
use std::ops::Bound::{self, Excluded, Included, Unbounded};

use exact_sync_api::{Limits, Rows, Start, ViewRow};

use crate::notes::{self, FoldRows};

/// A confirmed key and its encoded row, borrowed from memory or owned by the read.
pub type ConfirmedRow<'a> = (Cow<'a, [u8]>, Cow<'a, [u8]>);

/// The confirmed rows of one image, as a read of the view asks for them.
/// A holding answers from memory or from a store, and the error is the holding's.
/// The caller must supply a holding that answers every question in a [`read`]
/// from the same image, the one its pending actions were saved against.
pub trait Confirmed {
    type Error;

    /// The confirmed row under `key`.
    fn get(&self, key: &[u8]) -> Result<Option<Cow<'_, [u8]>>, Self::Error>;

    /// The first `limit` confirmed rows in key order from `start`, or all remaining rows if fewer.
    fn rows(&self, start: Start<'_>, limit: usize) -> Result<Vec<ConfirmedRow<'_>>, Self::Error>;

    /// How many confirmed rows there are.
    fn count(&self) -> Result<usize, Self::Error>;
}

impl Confirmed for Rows {
    type Error = Infallible;

    fn get(&self, key: &[u8]) -> Result<Option<Cow<'_, [u8]>>, Self::Error> {
        Ok(self.get(key).map(|row| Cow::Borrowed(row.as_slice())))
    }

    fn rows(&self, start: Start<'_>, limit: usize) -> Result<Vec<ConfirmedRow<'_>>, Self::Error> {
        Ok(self
            .range::<[u8], _>((lower_bound(start), Unbounded))
            .take(limit)
            .map(|(key, row)| (Cow::Borrowed(key.as_slice()), Cow::Borrowed(row.as_slice())))
            .collect())
    }

    fn count(&self) -> Result<usize, Self::Error> {
        Ok(self.len())
    }
}

fn lower_bound(start: Start<'_>) -> Bound<&[u8]> {
    match start {
        Start::Low => Unbounded,
        Start::At(key) => Included(key),
        Start::After(key) => Excluded(key),
    }
}

/// The view from `start`, at most `limit` rows: the confirmed rows folded with the
/// pending actions in number order.
///
/// The caller must supply the confirmed image the pending actions were saved
/// against. Every `get`, `rows`, and `count` must see that same image so the result
/// describes a single view.
///
/// A zero limit makes no calls. Otherwise, let `k` be the number of distinct keys
/// in decoded operations, excluding adds and replaces with overlong titles and
/// appends with empty text. The read makes at most one `get` per such key and at
/// most one `count`, only if an add with a title within the bound finds its key
/// absent in the fold. It makes at most one `rows` call asking for
/// `limit.saturating_add(k)` rows. In version 1, `k` is at most 64, so a read asks
/// at most 66 questions.
pub fn read<S: Confirmed>(
    confirmed: &S,
    pending: &BTreeMap<u64, Vec<u8>>,
    start: Start<'_>,
    limit: usize,
    limits: Limits,
) -> Result<Vec<ViewRow>, S::Error> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut fold = Overlay {
        confirmed,
        touched: BTreeMap::new(),
        count: None,
        change_in_count: 0,
    };
    for operation in pending.values() {
        notes::lay(&mut fold, operation, limits.rows)?;
    }

    // At most one confirmed row per touched key can be hidden by the fold.
    let touched = fold.touched.len();
    let base = confirmed.rows(start, limit.saturating_add(touched))?;
    let mut view = Vec::with_capacity(limit.min(base.len().saturating_add(touched)));
    let mut base = base.into_iter().peekable();
    let mut overlay = fold
        .touched
        .into_iter()
        .skip_while(|(key, _)| match start {
            Start::Low => false,
            Start::At(first) => *key < first,
            Start::After(first) => *key <= first,
        })
        .peekable();
    while view.len() < limit {
        if let Some((key, touched)) =
            overlay.next_if(|(key, _)| base.peek().is_none_or(|(base, _)| *key <= base.as_ref()))
        {
            base.next_if(|(base, _)| base.as_ref() == key);
            if let Some(row) = touched.into_view(key) {
                view.push(row);
            }
        } else if let Some((key, row)) = base.next() {
            view.push(ViewRow {
                key: key.into_owned(),
                row: row.into_owned(),
                pending: false,
            });
        } else {
            break;
        }
    }
    Ok(view)
}

enum Change {
    Unchanged,
    Put(Vec<u8>),
    Remove,
}

struct Touched<'a> {
    original: Option<Cow<'a, [u8]>>,
    change: Change,
}

impl Touched<'_> {
    fn current(&self) -> Option<&[u8]> {
        match &self.change {
            Change::Unchanged => self.original.as_deref(),
            Change::Put(row) => Some(row),
            Change::Remove => None,
        }
    }

    fn into_view(self, key: &[u8]) -> Option<ViewRow> {
        let (row, pending) = match self.change {
            Change::Unchanged => (self.original?.into_owned(), false),
            Change::Put(row) => {
                let pending = self.original.as_deref() != Some(row.as_slice());
                (row, pending)
            }
            Change::Remove => return None,
        };
        Some(ViewRow {
            key: key.to_vec(),
            row,
            pending,
        })
    }
}

struct Overlay<'confirmed, 'operation, S> {
    confirmed: &'confirmed S,
    touched: BTreeMap<&'operation [u8], Touched<'confirmed>>,
    count: Option<usize>,
    change_in_count: isize,
}

impl<'operation, S: Confirmed> FoldRows<'operation> for Overlay<'_, 'operation, S> {
    type Error = S::Error;

    fn get(&mut self, key: &'operation [u8]) -> Result<Option<&[u8]>, Self::Error> {
        let touched = match self.touched.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(Touched {
                original: self.confirmed.get(key)?,
                change: Change::Unchanged,
            }),
        };
        Ok(touched.current())
    }

    fn put(&mut self, key: &'operation [u8], row: Vec<u8>) {
        let touched = self.touched.get_mut(key).expect("lay read this key");
        if touched.current().is_none() {
            self.change_in_count += 1;
        }
        touched.change = Change::Put(row);
    }

    fn remove(&mut self, key: &'operation [u8]) {
        let touched = self.touched.get_mut(key).expect("lay read this key");
        self.change_in_count -= 1;
        touched.change = Change::Remove;
    }

    fn count(&mut self) -> Result<usize, Self::Error> {
        let original = match self.count {
            Some(count) => count,
            None => {
                let count = self.confirmed.count()?;
                self.count = Some(count);
                count
            }
        };
        Ok(original.saturating_add_signed(self.change_in_count))
    }
}
