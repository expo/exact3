//! The load spaces of a paged collection (LLP 1172.026.005, pages).
//!
//! A load writes its records, order entries, coverage and fields apart in one space. Space 0
//! is the collection's own families `C7/01` to `C7/06`; space g ≥ 1 holds the same families
//! under `C7/0A/g`. The checkpoint names the space every read sees and the space an
//! unfinished reload stages in, so a reload publishes by naming another space. A retired
//! space is deleted in bounded slices from its job `C7/0B/g`.

use crate::{storage::collection_prefix, store_refusal};
use exact_collection_api::{CollectionId, Refusal, Size, DELETE_RECORD_BYTES, LOG_RECORD_HEADER};
use exact_store_api::{
    Batch, Bound, Durability, Operation, Range, Refusal as StoreRefusal, Space, Store,
    ENTRY_HEADER_BYTES,
};
use std::{borrow::Cow, cell::Cell};

/// `C7/0A/g/family/...`: the families of space g.
const SPACES: u8 = 0x0A;
/// `C7/0B/g`: a retired space owed to reclaim, valued by the last key deleted.
const JOBS: u8 = 0x0B;
/// A load writes families 01 to 06; 07 is the collection's layout and stays put.
const FAMILIES: std::ops::Range<u8> = 1..7;
/// `C7/0A/g/07/page`: the receipt of a staged page of space g. No space stores a layout,
/// so the receipts follow its families and leave with them.
const RECEIPTS: u8 = FAMILIES.end;
/// The most keys one reclaim slice examines.
const SLICE_KEYS: usize = 1_000;

/// The page port's store. Reads see one space; commits are written as the port built them.
pub(crate) struct Spaces<S> {
    store: S,
    prefix: [u8; 6],
    space: Cell<u32>,
}

impl<S: Store> Spaces<S> {
    pub(super) fn new(store: S, collection: CollectionId) -> Self {
        Self {
            store,
            prefix: collection_prefix(collection),
            space: Cell::new(0),
        }
    }

    pub(super) fn inner(&self) -> &S {
        &self.store
    }

    pub(super) fn into_inner(self) -> S {
        self.store
    }

    /// Reads from now on see `space`.
    pub(super) fn show(&self, space: u32) {
        self.space.set(space);
    }

    /// Run `read` with reads seeing `space`, then show the space shown before.
    pub(super) fn within<T>(&self, space: u32, read: impl FnOnce(&Self) -> T) -> T {
        let shown = self.space.replace(space);
        let result = read(self);
        self.space.set(shown);
        result
    }
}

impl<S> Spaces<S> {
    /// The key a key of the collection's own families has in the shown space. A range may
    /// end at the layout key, which then ends the space.
    fn rename<'k>(&self, key: &'k [u8], end: bool) -> Option<Cow<'k, [u8]>> {
        let space = self.space.get();
        let rest = key.strip_prefix(self.prefix.as_slice())?;
        let family = *rest.first()?;
        let renamed = FAMILIES.contains(&family) || (end && *rest == [FAMILIES.end]);
        (space != 0 && renamed).then(|| Cow::Owned(named(self.prefix, space, rest)))
    }

    fn key<'k>(&self, key: &'k [u8]) -> Cow<'k, [u8]> {
        self.rename(key, false).unwrap_or(Cow::Borrowed(key))
    }

    /// Both bounds renamed, or a range that does not reach the renamed families.
    fn bounds<'k>(&self, range: Range<'k>) -> Result<Bounds<'k>, StoreRefusal> {
        let mut renamed = 0;
        let mut each = |bound: Bound<&'k [u8]>| match bound {
            Bound::Included(key) | Bound::Excluded(key) => {
                let name = self.rename(key, true).inspect(|_| renamed += 1);
                let key = name.unwrap_or(Cow::Borrowed(key));
                match bound {
                    Bound::Included(_) => Bound::Included(key),
                    _ => Bound::Excluded(key),
                }
            }
            Bound::Unbounded => Bound::Unbounded,
        };
        let bounds = [each(range.lo), each(range.hi)];
        let own =
            [FAMILIES.start, FAMILIES.end].map(|family| [&self.prefix[..], &[family]].concat());
        let reaches = |bounds: &[Bound<Cow<'k, [u8]>>; 2]| {
            let above = match &bounds[0] {
                Bound::Unbounded => true,
                Bound::Included(lo) | Bound::Excluded(lo) => **lo < *own[1],
            };
            let below = match &bounds[1] {
                Bound::Unbounded => true,
                Bound::Included(hi) | Bound::Excluded(hi) => **hi > *own[0],
            };
            above && below
        };
        match renamed {
            0 if self.space.get() != 0 && reaches(&bounds) => Err(crossing()),
            1 => Err(crossing()),
            _ => Ok((bounds, renamed == 2)),
        }
    }
}

type Bounds<'k> = ([Bound<Cow<'k, [u8]>>; 2], bool);

fn borrow<'b>(bound: &'b Bound<Cow<'_, [u8]>>) -> Bound<&'b [u8]> {
    match bound {
        Bound::Included(key) => Bound::Included(key),
        Bound::Excluded(key) => Bound::Excluded(key),
        Bound::Unbounded => Bound::Unbounded,
    }
}

fn crossing() -> StoreRefusal {
    StoreRefusal::HostFailure("a range crosses a load space".into())
}

fn named(prefix: [u8; 6], space: u32, rest: &[u8]) -> Vec<u8> {
    [&prefix[..], &[SPACES], &space.to_be_bytes(), rest].concat()
}

impl<S: Store> Store for Spaces<S> {
    fn opened_durable(&self) -> bool {
        self.store.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreRefusal> {
        self.store.get(&self.key(key))
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, StoreRefusal> {
        let keys: Vec<_> = keys.iter().map(|key| self.key(key)).collect();
        let keys: Vec<&[u8]> = keys.iter().map(|key| &**key).collect();
        self.store.get_many(&keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal> {
        let ([lo, hi], renamed) = self.bounds(range)?;
        let physical = Range {
            lo: borrow(&lo),
            hi: borrow(&hi),
            ..range
        };
        if !renamed {
            return self.store.range(physical, visit);
        }
        // The visitor sees each key as the collection's own family names it.
        let skip = self.prefix.len() + 5;
        let mut logical = self.prefix.to_vec();
        self.store.range(physical, &mut |key, value| {
            logical.truncate(self.prefix.len());
            logical.extend_from_slice(key.get(skip..).unwrap_or_default());
            visit(&logical, value)
        })
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), StoreRefusal> {
        self.store.commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, StoreRefusal> {
        self.store.maintain()
    }

    fn space(&self) -> Result<Space, StoreRefusal> {
        self.store.space()
    }
}

/// The key a collection key has in `space`: itself in space 0.
pub(super) fn physical(collection: CollectionId, space: u32, key: Vec<u8>) -> Vec<u8> {
    let prefix = collection_prefix(collection);
    let view = Spaces {
        store: (),
        prefix,
        space: Cell::new(space),
    };
    match view.rename(&key, false) {
        Some(renamed) => renamed.into_owned(),
        None => key,
    }
}

pub(super) fn job_key(collection: CollectionId, space: u32) -> Vec<u8> {
    [
        &collection_prefix(collection)[..],
        &[JOBS],
        &space.to_be_bytes(),
    ]
    .concat()
}

pub(super) fn receipt_key(collection: CollectionId, space: u32, page: u32) -> Vec<u8> {
    let rest = [&[RECEIPTS][..], &page.to_be_bytes()].concat();
    named(collection_prefix(collection), space, &rest)
}

/// The first and end keys of every family of `space`, and of its receipts.
fn extent(collection: CollectionId, space: u32) -> [Vec<u8>; 2] {
    let prefix = collection_prefix(collection);
    match space {
        0 => [FAMILIES.start, FAMILIES.end].map(|family| [&prefix[..], &[family]].concat()),
        _ => [FAMILIES.start, RECEIPTS + 1].map(|family| named(prefix, space, &[family])),
    }
}

/// One bounded reclaim slice: the next deletes of the first retired space, in key order from
/// its job's cursor, with the job's new cursor or its removal. The batch is charged at most
/// `limit` bytes. `None` when no space is owed. Beside it, where it is not one already, the
/// part to commit when the store refuses it as full: its first deletes in one delete-only
/// record, with no cursor, so the next slice resumes at the first key that remains. After a
/// refusal as full, `delete_only` stops the visit at the first key that record cannot hold.
pub(super) fn slice(
    store: &impl Store,
    collection: CollectionId,
    live: [u32; 2],
    limit: usize,
    delete_only: bool,
) -> Result<Option<(Batch, Option<Batch>)>, Refusal> {
    let [lo, hi] =
        [JOBS, JOBS + 1].map(|family| [&collection_prefix(collection)[..], &[family]].concat());
    let mut job = None;
    store
        .range(
            Range {
                lo: Bound::Included(&lo),
                hi: Bound::Excluded(&hi),
                limit: 1,
                reverse: false,
            },
            &mut |key, value| {
                job = Some((key.to_vec(), value.to_vec()));
                false
            },
        )
        .map_err(store_refusal)?;
    let Some((key, cursor)) = job else {
        return Ok(None);
    };
    let space = key
        .get(lo.len()..)
        .and_then(|space| <[u8; 4]>::try_from(space).ok())
        .map(u32::from_be_bytes)
        .ok_or(Refusal::DamagedStore)?;
    let [first, end] = extent(collection, space);
    if live.contains(&space)
        || !(cursor.is_empty() || (cursor.as_slice() >= first.as_slice() && cursor < end))
    {
        return Err(Refusal::DamagedStore);
    }
    let mut deletes = Vec::new();
    let mut charged = 0;
    let mut record = LOG_RECORD_HEADER;
    let mut complete = true;
    store
        .range(
            Range {
                lo: match cursor.is_empty() {
                    true => Bound::Included(&first),
                    false => Bound::Excluded(&cursor),
                },
                hi: Bound::Excluded(&end),
                limit: SLICE_KEYS + 1,
                reverse: false,
            },
            &mut |found, _| {
                let entry = ENTRY_HEADER_BYTES + found.len();
                // The job's cursor put is charged beside the deletes before it.
                let total = charged + entry + ENTRY_HEADER_BYTES + key.len() + found.len();
                let held = delete_only && record + entry > DELETE_RECORD_BYTES;
                if deletes.len() == SLICE_KEYS || total > limit || held {
                    complete = false;
                    return false;
                }
                charged += entry;
                record += entry;
                deletes.push(found.to_vec());
                true
            },
        )
        .map_err(store_refusal)?;
    let last = match (deletes.last(), complete) {
        (_, true) => None,
        (Some(last), false) => Some(last.clone()),
        (None, false) => {
            return Err(Refusal::OversizeBatch(Size {
                actual: (ENTRY_HEADER_BYTES * 2 + key.len() + end.len()) as u64,
                limit: limit as u64,
            }))
        }
    };
    let mut operations: Vec<_> = deletes.into_iter().map(Operation::Delete).collect();
    operations.push(match last {
        Some(last) => Operation::Put(key, last),
        None => Operation::Delete(key),
    });
    let mut record = LOG_RECORD_HEADER;
    let part: Vec<_> = operations
        .iter()
        .take_while(|operation| match operation {
            Operation::Delete(key) => {
                record += ENTRY_HEADER_BYTES + key.len();
                record <= DELETE_RECORD_BYTES
            }
            _ => false,
        })
        .cloned()
        .collect();
    let part = match part.len() {
        0 => None,
        len if len == operations.len() => None,
        _ => Some(Batch::new(part).map_err(store_refusal)?),
    };
    let batch = Batch::new(operations).map_err(store_refusal)?;
    Ok(Some((batch, part)))
}

#[cfg(test)]
#[path = "space_tests.rs"]
mod tests;
