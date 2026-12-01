use super::{store_reason, Origin};
use crate::storage::{family_key, order_prefix, read_primary, PrimaryRecord};
use exact_collection_api::{
    origin::*, Collection, Cut, Holding, Identity, Invalid, Key, Position, Scalar, Value, Wire,
};
use exact_store_api::{Batch, Bound, Operation, Range, Store};
use std::collections::BTreeMap;

pub(super) const CATALOG_KEY: &[u8] = b"O\x01\x01";

pub(super) fn encode_head(head: OriginHead) -> Vec<u8> {
    let mut bytes = head.seq.to_be_bytes().to_vec();
    if let Some(op) = head.last_op {
        bytes.extend(op.epoch.to_be_bytes());
        bytes.extend(op.counter.to_be_bytes());
    }
    bytes
}

pub(super) fn decode_head(bytes: Option<&[u8]>) -> Result<OriginHead, OriginRefusal> {
    use OriginRefusal::Damaged;
    let mut bytes = bytes.ok_or(Damaged)?;
    let seq = u64::read(&mut bytes).map_err(|_| Damaged)?;
    let last_op = match (seq, bytes.len()) {
        (0, 0) => None,
        (1.., 16) => Some(OperationId {
            epoch: u64::read(&mut bytes).map_err(|_| Damaged)?,
            counter: u64::read(&mut bytes).map_err(|_| Damaged)?,
        }),
        _ => return Err(Damaged),
    };
    Ok(OriginHead { seq, last_op })
}

pub(super) fn catalog(origin: &Origin<'_>) -> Result<Vec<u8>, Invalid> {
    let collection = origin.collection;
    let mut bytes = vec![1];
    origin.names.0.to_owned().write(&mut bytes)?;
    origin.names.1.to_owned().write(&mut bytes)?;
    collection.id.write(&mut bytes)?;
    collection.shape.write(&mut bytes)?;
    collection.version.write(&mut bytes)?;
    bytes.push(match collection.holding {
        Holding::Resident => 0,
        Holding::Windowed => 1,
        Holding::Scoped => 2,
    });
    // Version one orders by the single primary field, ascending, with no prefix or apart fields.
    collection.primary[0].write(&mut bytes)?;
    u32::try_from(collection.fields.len())
        .map_err(|_| Invalid::Length)?
        .write(&mut bytes)?;
    for field in collection.fields {
        field.number.write(&mut bytes)?;
        bytes.push(match field.scalar {
            Scalar::Unsigned => 0,
            Scalar::Signed => 1,
            Scalar::Number => 2,
            Scalar::Boolean => 3,
            Scalar::Text => 4,
            Scalar::Bytes => 5,
        });
        field.nullable.write(&mut bytes)?;
    }
    Ok(bytes)
}

pub(super) fn check_catalog(origin: &Origin<'_>, installed: &[u8]) -> Result<(), OriginRefusal> {
    use OriginRefusal::*;
    if installed == catalog(origin).map_err(|_| Descriptor)? {
        return Ok(());
    }
    let mut bytes = installed;
    if u8::read(&mut bytes) != Ok(1) {
        return Err(Damaged);
    }
    let app_id = String::read(&mut bytes).map_err(|_| Damaged)?;
    let name = String::read(&mut bytes).map_err(|_| Damaged)?;
    let id = u32::read(&mut bytes).map_err(|_| Damaged)?;
    if collection_id(&app_id, &name) != Ok(id) || !shape_reads_whole(bytes) {
        return Err(Damaged);
    }
    // Ownership first: two apps' ids can give one collection id.
    if app_id != origin.names.0 {
        let (app, name) = (app_id.into(), name.into());
        return Err(OtherApp { app, name });
    }
    if id == origin.collection.id && origin.names.1 != name {
        return Err(IdCollision);
    }
    Err(Descriptor)
}

/// Whether a catalog's shape record, after its names and id, reads whole: the shape,
/// version, a known holding, the primary field, then each six-byte field with a known
/// scalar, and nothing after. A count the bytes left cannot hold is refused before any
/// field is read.
fn shape_reads_whole(mut bytes: &[u8]) -> bool {
    let known = |bytes: &mut &[u8], most: u8| matches!(u8::read(bytes), Ok(b) if b <= most);
    let head = u32::read(&mut bytes).is_ok() && u32::read(&mut bytes).is_ok();
    if !head || !known(&mut bytes, 2) || u32::read(&mut bytes).is_err() {
        return false;
    }
    let Ok(count) = u32::read(&mut bytes) else {
        return false;
    };
    if usize::try_from(count).ok().and_then(|n| n.checked_mul(6)) != Some(bytes.len()) {
        return false;
    }
    (0..count).all(|_| {
        u32::read(&mut bytes).is_ok() && known(&mut bytes, 5) && bool::read(&mut bytes).is_ok()
    })
}

/// What a point does to its key's row: a put's or an add's encoded record, a set's named
/// fields, or a removal. A set's fields are boxed so the point is the size of `main`'s.
enum Change {
    Put(Vec<u8>),
    Set(Box<[(u32, Value)]>),
    Remove,
}

const _: () = assert!(std::mem::size_of::<Change>() == std::mem::size_of::<Option<Vec<u8>>>());

struct Point {
    primary: Vec<u8>,
    locator: Vec<u8>,
    change: Change,
    add: bool,
}

impl Point {
    fn new(collection: &Collection<'_>, write: Write, stamp: u64) -> Result<Self, Invalid> {
        let add = matches!(write, Write::Add(_));
        let at = |key: Key| Position {
            order: key.clone(),
            key,
        };
        let (position, row, set) = match write {
            Write::Add(row) | Write::Put(row) => (collection.position(&row)?, Some(row), None),
            Write::Set { key, fields } => {
                collection.check_set(&fields)?;
                (at(key), None, Some(fields))
            }
            Write::Remove(key) => (at(key), None, None),
        };
        let mut locator = order_prefix(collection.id, &[], 0);
        locator.extend(collection.position_key(&position)?);
        let mut primary = family_key(collection.id, 1, false);
        primary.extend(collection.key(&position.key)?);
        let change = match (row, set) {
            (Some(body), _) => Change::Put(
                PrimaryRecord {
                    body,
                    identity: Identity {
                        collection: collection.id,
                        key: position.key.clone(),
                    },
                    position,
                    generation: 0,
                    stamp,
                    apart: Vec::new(),
                }
                .encode(None)?,
            ),
            (None, Some(fields)) => Change::Set(fields.into_boxed_slice()),
            (None, None) => Change::Remove,
        };
        Ok(Self {
            primary,
            locator,
            change,
            add,
        })
    }
}

struct Staged {
    locator: Vec<u8>,
    prior: bool,
    outcome: Option<Outcome>,
}

enum Outcome {
    Put(Vec<u8>),
    Remove,
}

pub(super) fn stage(
    origin: &Origin<'_>,
    store: &impl Store,
    writes: Vec<Write>,
    next: OriginHead,
) -> Result<Batch, OriginRefusal> {
    use OriginRefusal::*;
    let points: Vec<_> = writes
        .into_iter()
        .map(|write| Point::new(origin.collection, write, next.seq))
        .collect();
    let mut staged: BTreeMap<_, _> = points
        .iter()
        .flatten()
        .map(|point| {
            (
                point.primary.clone(),
                Staged {
                    locator: point.locator.clone(),
                    prior: false,
                    outcome: None,
                },
            )
        })
        .collect();
    let keys: Vec<_> = staged
        .iter()
        .flat_map(|(key, entry)| [key.as_slice(), entry.locator.as_slice()])
        .collect();
    let values = store.get_many(&keys).map_err(store_reason)?;
    if values.len() != keys.len() {
        return Err(Damaged);
    }
    // A stored row stays decoded only for a key some point of the edit sets.
    let set = |key: &[u8]| {
        (points.iter().flatten()).any(|p| p.primary == key && matches!(p.change, Change::Set(_)))
    };
    let mut kept = BTreeMap::new();
    let mut values = values.into_iter();
    for (key, entry) in &mut staged {
        let prior = read_primary(origin.collection, key, values.next().ok_or(Damaged)?)
            .map_err(|_| Damaged)?;
        let locator = values.next().ok_or(Damaged)?;
        match (prior, locator.as_deref()) {
            (Some(prior), Some([])) => {
                check_primary(&prior, next.seq - 1)?;
                entry.prior = true;
                if set(key) {
                    kept.insert(key.clone(), prior);
                }
            }
            (None, None) => {}
            _ => return Err(Damaged),
        }
    }
    for (index, point) in points.into_iter().enumerate() {
        let point = point.map_err(|reason| InvalidWrite { index, reason })?;
        let entry = staged.get_mut(point.primary.as_slice()).ok_or(Damaged)?;
        let exists = match entry.outcome {
            Some(Outcome::Put(_)) => true,
            Some(Outcome::Remove) => false,
            None => entry.prior,
        };
        if point.add && exists {
            return Err(KeyPresent { index });
        }
        entry.outcome = Some(match point.change {
            Change::Put(row) => Outcome::Put(row),
            Change::Set(fields) if exists => {
                // The row this edit last staged for the key, decoded now, or the stored row
                // the gather kept: never read again.
                let invalid = |reason| InvalidWrite { index, reason };
                let mut record = match &entry.outcome {
                    Some(Outcome::Put(row)) => PrimaryRecord::decode(row, None).map_err(invalid)?,
                    _ => kept.remove(&point.primary).ok_or(Damaged)?,
                };
                record.stamp = next.seq;
                let fields = fields.into_vec();
                (origin.collection.merge(&mut record.body, fields)).map_err(invalid)?;
                Outcome::Put(record.encode(None).map_err(invalid)?)
            }
            Change::Set(_) => return Err(KeyMissing { index }),
            Change::Remove => Outcome::Remove,
        });
    }
    let mut operations = vec![Operation::Put(origin.head_key.clone(), encode_head(next))];
    for (key, entry) in staged {
        match entry.outcome {
            Some(Outcome::Put(row)) => {
                operations.push(Operation::Put(key, row));
                operations.push(Operation::Put(entry.locator, Vec::new()));
            }
            Some(Outcome::Remove) if entry.prior => {
                operations.push(Operation::Delete(key));
                operations.push(Operation::Delete(entry.locator));
            }
            Some(Outcome::Remove) | None => {}
        }
    }
    Batch::new(operations).map_err(store_reason)
}

fn check_primary(row: &PrimaryRecord, seq: u64) -> Result<(), OriginRefusal> {
    (row.generation == 0 && row.identity.key == row.position.key && (1..=seq).contains(&row.stamp))
        .then_some(())
        .ok_or(OriginRefusal::Damaged)
}

pub(crate) fn visit_primaries(
    store: &impl Store,
    collection: &Collection<'_>,
    seq: u64,
    from: &Cut,
    reverse: bool,
    limit: usize,
    mut visit: impl FnMut(PrimaryRecord) -> Result<(), OriginRefusal>,
) -> Result<(), OriginRefusal> {
    use OriginRefusal::Damaged;
    let start = family_key(collection.id, 1, false);
    let end = family_key(collection.id, 2, false);
    let (edge, after) = match from {
        Cut::Low => (start.clone(), false),
        Cut::High => (end.clone(), false),
        Cut::Before(position) | Cut::After(position) => {
            let encode = |key| collection.key(key).map_err(OriginRefusal::InvalidWindow);
            let order = encode(&position.order)?;
            let key = encode(&position.key)?;
            // The row at this order has the same primary key as its order projection.
            let after = order < key || order == key && matches!(from, Cut::After(_));
            ([start.as_slice(), &order].concat(), after)
        }
    };
    // A cut before its row includes it forward. A cut after it includes it in reverse.
    let at = if reverse == after {
        Bound::Included(edge.as_slice())
    } else {
        Bound::Excluded(edge.as_slice())
    };
    let (lo, hi) = if reverse {
        (Bound::Included(start.as_slice()), at)
    } else {
        (at, Bound::Excluded(end.as_slice()))
    };
    let mut checked = Ok(());
    store
        .range(
            Range {
                lo,
                hi,
                reverse,
                limit,
            },
            &mut |key, value| {
                checked = (|| {
                    let row = read_primary(collection, key, Some(value.to_vec()))
                        .map_err(|_| Damaged)?
                        .ok_or(Damaged)?;
                    check_primary(&row, seq)?;
                    visit(row)
                })();
                checked.is_ok()
            },
        )
        .map_err(store_reason)?;
    checked
}
