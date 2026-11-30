use super::sync_data::{cursor, retired_row, token, Case, RETIRED};
use crate::fixture::*;
use exact_collection::{
    storage::{collection_prefix, order_key, primary_key, PrimaryRecord},
    Engine,
};
use exact_collection_api::*;
use exact_store_api::{Bound, Range, Store};
use std::{collections::BTreeMap, ops};

pub(super) enum Archive {
    Loaded,
    Detached(usize),
    Drained,
}

pub(super) struct Ledger {
    pub head: u64,
    pub cursor: usize,
    pub edit: Option<(usize, u64, bool)>,
    pub archive: Archive,
    pub pages: BTreeMap<usize, (usize, u64)>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            head: 1,
            cursor: 0,
            edit: None,
            archive: Archive::Loaded,
            pages: BTreeMap::new(),
        }
    }
}

impl Ledger {
    pub fn accept_page(&mut self, rows: ops::Range<usize>) {
        self.accept_captured(rows, self.head);
    }

    pub fn accept_captured(&mut self, rows: ops::Range<usize>, stamp: u64) {
        self.cursor += rows.len();
        assert!(self.pages.insert(rows.start, (rows.end, stamp)).is_none());
        self.head += 1;
    }

    fn stamp(&self, index: usize) -> (bool, u64) {
        if let Some((edited, stamp, changed)) = self.edit {
            if edited == index {
                return (changed, stamp);
            }
        }
        let (_, &(end, stamp)) = self.pages.range(..=index).next_back().unwrap();
        assert!(index < end, "row did not belong to an accepted page");
        (false, stamp)
    }

    pub fn edited(&self, index: usize) -> bool {
        self.edit
            .is_some_and(|(edited, _, changed)| edited == index && changed)
    }
}

pub(super) fn resume(engine: &Engine<'_, impl Store>, ledger: &Ledger) -> Result<usize, String> {
    let found = engine.resume(CHAT).unwrap();
    let expected = (ledger.head, token(ledger.cursor));
    if (found.head, &found.tokens) != (expected.0, &expected.1) {
        return Err(format!(
            "source head/token differs from committed pages: expected {expected:?}, found {found:?}"
        ));
    }
    assert_eq!(engine.resume(OTHER).unwrap().head, 0);
    assert!(engine.resume(OTHER).unwrap().tokens.is_empty());
    Ok(cursor(&found.tokens))
}

pub(super) fn family(
    store: &impl Store,
    collection: CollectionId,
    tag: u8,
    visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
) {
    let lo = [collection_prefix(collection).as_slice(), &[tag]].concat();
    let hi = [collection_prefix(collection).as_slice(), &[tag + 1]].concat();
    store
        .range(
            Range {
                lo: Bound::Included(&lo),
                hi: Bound::Excluded(&hi),
                limit: usize::MAX,
                reverse: false,
            },
            visit,
        )
        .unwrap();
}

fn index(row: &Row) -> usize {
    let Value::Number(number) = row.fields[2] else {
        panic!("row has no history position");
    };
    let index = number as usize;
    assert_eq!(number, index as f64);
    index
}

fn verify_rows(
    store: &impl Store,
    id: CollectionId,
    range: ops::Range<usize>,
    expected: impl Fn(usize) -> (Row, Position, u64),
    position: impl Fn(usize) -> Position,
) -> usize {
    let collection = SCHEMA.collection(id).unwrap();
    let mut seen = vec![false; range.len()];
    let mut live_bytes = 0;
    family(store, id, 1, &mut |key, bytes| {
        let record = PrimaryRecord::decode(bytes, None).unwrap();
        let at = index(&record.body);
        assert!(
            range.contains(&at),
            "unexpected primary {at} in collection {id}"
        );
        assert!(!std::mem::replace(&mut seen[at - range.start], true));
        let (row, position, stamp) = expected(at);
        assert_eq!(key, primary_key(collection, &position.key).unwrap());
        assert_eq!(record.body, row, "body at {at} in collection {id}");
        assert_eq!(
            record.identity,
            Identity {
                collection: id,
                key: position.key.clone()
            }
        );
        assert_eq!(record.position, position);
        assert_eq!((record.generation, record.stamp), (0, stamp));
        live_bytes += key.len() + bytes.len();
        true
    });
    assert!(
        seen.into_iter().all(|seen| seen),
        "missing primaries in collection {id}"
    );
    let mut order = range;
    family(store, id, 2, &mut |key, bytes| {
        let at = order.next().expect("extra order record");
        assert_eq!(key, order_key(collection, &position(at), 0).unwrap());
        assert!(bytes.is_empty());
        live_bytes += key.len();
        true
    });
    assert!(order.is_empty(), "missing order records in collection {id}");
    live_bytes
}

fn verify_cuts(
    store: &impl Store,
    id: CollectionId,
    expected: impl IntoIterator<Item = (Cut, u64, Coverage, u64)>,
) -> usize {
    let collection = SCHEMA.collection(id).unwrap();
    let prefix = &all().prefix;
    let mut key = collection_prefix(id).to_vec();
    key.push(3);
    key.extend(1_u32.to_be_bytes());
    key.extend(collection.prefix_key(prefix).unwrap());
    let mut expected: BTreeMap<_, _> = expected
        .into_iter()
        .map(|(cut, version, coverage, generation)| {
            let cut = collection.cut_key(prefix, &cut).unwrap();
            let key = [key.as_slice(), &cut, &version.to_be_bytes()].concat();
            let value = [
                &[u8::from(coverage == Coverage::Loaded)][..],
                &generation.to_be_bytes(),
            ]
            .concat();
            (key, value)
        })
        .collect();
    let mut bytes = 0;
    family(store, id, 3, &mut |key, value| {
        assert_eq!(
            expected.remove(key).as_deref(),
            Some(value),
            "unexpected coverage record in collection {id}: {key:02x?}"
        );
        bytes += key.len() + value.len();
        true
    });
    assert!(
        expected.is_empty(),
        "missing coverage records in collection {id}: {expected:?}"
    );
    bytes
}

pub(super) fn verify(engine: &Engine<'_, impl Store>, case: Case, ledger: &Ledger) -> usize {
    let store = engine.store();
    let mut bytes = verify_rows(
        store,
        MESSAGES,
        case.filled(ledger.cursor),
        |index| {
            let (edited, stamp) = ledger.stamp(index);
            (case.row(index, edited), case.position(index), stamp)
        },
        |index| case.position(index),
    );
    let filled = case.filled(ledger.cursor);
    let mut points = BTreeMap::new();
    for (&start, &(end, _)) in &ledger.pages {
        points.insert(start, Coverage::Loaded);
        points.insert(
            end,
            if end == filled.end {
                Coverage::Hole
            } else {
                Coverage::Loaded
            },
        );
    }
    bytes += verify_cuts(
        store,
        MESSAGES,
        points
            .into_iter()
            .map(|(at, cover)| (case.cut(at), 0, cover, 0)),
    );
    let collection = SCHEMA.collection(ARCHIVE).unwrap();
    let (first, archive_cuts) = match ledger.archive {
        Archive::Loaded => (
            0,
            vec![
                (Cut::Low, 0, Coverage::Loaded, 0),
                (Cut::High, 0, Coverage::Hole, 0),
            ],
        ),
        Archive::Detached(first) => (
            first,
            vec![
                (Cut::Low, 0, Coverage::Loaded, 0),
                (Cut::Low, 1, Coverage::Hole, 1),
                (Cut::High, 0, Coverage::Hole, 0),
                (Cut::High, 1, Coverage::Hole, 0),
            ],
        ),
        Archive::Drained => (
            RETIRED,
            vec![
                (Cut::Low, 1, Coverage::Hole, 1),
                (Cut::High, 1, Coverage::Hole, 0),
            ],
        ),
    };
    let position = |index| collection.position(&retired_row(index)).unwrap();
    bytes += verify_rows(
        store,
        ARCHIVE,
        first..RETIRED,
        |at| (retired_row(at), position(at), 1),
        position,
    );
    bytes += verify_cuts(store, ARCHIVE, archive_cuts);
    let mut jobs = 0;
    family(store, ARCHIVE, 4, &mut |key, mut value| {
        assert_eq!(
            key,
            [
                collection_prefix(ARCHIVE).as_slice(),
                &[4],
                &1_u64.to_be_bytes()
            ]
            .concat()
        );
        bytes += key.len() + value.len();
        assert_eq!(
            Vec::<u8>::read(&mut value).unwrap(),
            collection.prefix_key(&all().prefix).unwrap()
        );
        assert_eq!(Vec::<u8>::read(&mut value).unwrap(), [0]);
        assert_eq!(Vec::<u8>::read(&mut value).unwrap(), [2]);
        assert_eq!(u64::read(&mut value).unwrap(), 0);
        if first != 0 {
            assert!(bool::read(&mut value).unwrap());
            assert_eq!(Vec::<u8>::read(&mut value).unwrap(), [0; 9]);
            assert_eq!(u64::read(&mut value).unwrap(), 0);
            assert_eq!(
                Option::<Vec<u8>>::read(&mut value).unwrap(),
                Some(collection.position_key(&position(first - 1)).unwrap()),
                "reclaim cursor must name the last retired position"
            );
            assert_eq!(
                u8::read(&mut value).unwrap(),
                3,
                "end of the replaced cut span"
            );
        }
        assert!(value.is_empty());
        jobs += 1;
        true
    });
    assert_eq!(
        jobs,
        usize::from(matches!(ledger.archive, Archive::Detached(_)))
    );
    let mut generations = 0;
    family(store, ARCHIVE, 5, &mut |key, value| {
        assert!(matches!(
            ledger.archive,
            Archive::Detached(_) | Archive::Drained
        ));
        assert_eq!(key, [collection_prefix(ARCHIVE).as_slice(), &[5]].concat());
        assert_eq!(value, 1u64.to_be_bytes());
        bytes += key.len() + value.len();
        generations += 1;
        true
    });
    assert_eq!(
        generations,
        usize::from(!matches!(ledger.archive, Archive::Loaded))
    );
    assert_eq!(
        engine
            .coverage(ARCHIVE, &all().prefix, &Cut::Low, false)
            .unwrap(),
        if matches!(ledger.archive, Archive::Loaded) {
            Coverage::Loaded
        } else {
            Coverage::Hole
        }
    );
    if matches!(ledger.archive, Archive::Detached(_)) {
        assert!(engine
            .lookup(ARCHIVE, &retired_row(RETIRED - 1).fields[..1])
            .unwrap()
            .is_none());
    }
    let (head, state) = (
        exact_collection::storage::head_key(CHAT),
        exact_collection::storage::state_key(CHAT),
    );
    bytes += head.len() + 8;
    if ledger.cursor != 0 {
        bytes += state.len() + token(ledger.cursor).len();
    }
    bytes
}
