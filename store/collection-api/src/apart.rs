//! A field stored apart: everything the engine does only for such a field is reached through
//! the functions `APART` carries, so a module whose descriptors mark nothing links none of it.

use crate::wire::Wire;
use crate::{
    store_refusal, Collection, CollectionId, Descriptor, DescriptorError, Invalid, Position,
    Refusal, Row, Scalar, Value,
};
use exact_store_api::{Batch, Bound, Operation, Range, Refusal as StoreRefusal, Store};

const SUMMARY_TAG: u8 = 7;
/// The store keeps room for a delete-only log record of this many bytes (LLP 1172.026.005 §6).
pub const DELETE_RECORD_BYTES: usize = 4_096;
pub const LOG_RECORD_HEADER: usize = 32;
/// One order key, one record key and one field key fit a delete-only record.
pub const MAX_APART: usize = 1;

/// A field stored apart, as its record holds it: slot, length and 128-bit hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub slot: u32,
    pub length: u32,
    pub hash: [u8; 16],
}

/// A record's body with each field apart replaced by its summary, and for each field apart the
/// write it needs: its bytes when its length or hash changed, a delete when it became null.
pub struct Stored {
    pub body: Row,
    pub summaries: Vec<Summary>,
    pub writes: Vec<(Vec<u8>, Option<Vec<u8>>)>,
}

/// A field apart lives beside its record (`C7/06/key/field`): family 06 in place of 01, then the
/// field number.
pub fn field_key(record: &[u8], number: u32) -> Vec<u8> {
    let mut key = record.to_vec();
    key[6] = 6;
    key.extend(number.to_be_bytes());
    key
}

/// The values a whole-row read returns for one row: its record's, then each field key's.
pub type Values = std::vec::IntoIter<Option<Vec<u8>>>;

/// A field stored apart is compared by its length and a 128-bit hash.
///
/// Only `APART` constructs one, so a descriptor that marks nothing apart links none of this.
#[derive(Clone, Copy)]
pub struct Apart {
    /// Writes the body of a version-2 record: shape, version, count, then each field or its
    /// summary (tag 7, length, hash).
    pub encode: fn(&Row, &[Summary], &mut Vec<u8>) -> Result<(), Invalid>,
    pub decode: fn(&mut &[u8]) -> Result<(Row, Vec<Summary>), Invalid>,
    /// The old record's summaries decide which fields an edit puts, under the record's key.
    pub stored: fn(&Collection<'_>, &[u8], &Row, &[Summary]) -> Result<Stored, Invalid>,
    /// The record's field keys, in descriptor order: what a whole-row read asks for after the
    /// record, and what a remove or reclaim deletes with it.
    pub keys: fn(&Collection<'_>, &[u8], &mut Vec<Vec<u8>>),
    /// The order and key of a record whose body holds null in each summarized slot.
    pub position: fn(&Collection<'_>, &Row, &[Summary]) -> Result<Position, Invalid>,
    /// Fills a record's fields apart from a whole-row read; false is damage.
    pub fill_row: fn(&Collection<'_>, Option<(&mut Row, &[Summary])>, &mut Values) -> bool,
    /// Fills a committed record from the commit's field puts or a held row whose summary is
    /// equal: `Some(false)` when a field must be read, `None` on damage.
    pub complete: fn(
        &Collection<'_>,
        &mut Row,
        &[Summary],
        &[Option<Vec<u8>>],
        Option<(&Row, &[Summary])>,
    ) -> Option<bool>,
    /// An old summary equals the new bytes' summary; an old inline value equals the new value.
    pub same: fn(&Row, &[Summary], &Row, &[Summary]) -> bool,
    /// A field's stored bytes as its value, or `None` when they differ from the summary.
    pub fill: fn(Scalar, &Summary, Vec<u8>) -> Option<Value>,
    /// Refuses a mark on a field that cannot be apart, and more than one mark per collection.
    pub validate: fn(&Descriptor<'_>) -> Result<(), DescriptorError>,
    /// Compares each collection's fields apart with the set its layout key (`C7/07`) holds,
    /// before any write.
    pub open: fn(
        &Descriptor<'_>,
        fn(CollectionId) -> Vec<u8>,
        &dyn Access,
        bool,
        &mut Vec<Operation>,
    ) -> Result<Option<CollectionId>, DescriptorError>,
    /// Whole rows in one `get_many`: each record's value, then its field keys' values.
    pub rows: fn(&Collection<'_>, &[&[u8]], &dyn Access) -> Result<Vec<Option<Vec<u8>>>, Refusal>,
    /// Indexes a collection's field puts from a commit, returning them in descriptor order
    /// for each record key.
    pub puts: for<'b> fn(&Collection<'_>, &[u8; 6], &'b Batch) -> Box<Puts<'b>>,
}

/// What the mark's routines use of a store, under names no `Store` method shares: a whole
/// `Store` object would link maintenance and space inspection into a module that never calls
/// them.
pub trait Access {
    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, StoreRefusal>;
    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal>;
}

impl<S: Store> Access for S {
    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, StoreRefusal> {
        Store::get_many(self, keys)
    }
    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal> {
        Store::range(self, range, visit)
    }
}

/// The field puts one commit made for one record key.
pub type Puts<'b> = dyn Fn(&[u8]) -> Vec<Option<Vec<u8>>> + 'b;

pub const APART: Option<Apart> = Some(Apart {
    encode,
    decode,
    stored,
    keys,
    position,
    fill_row,
    complete,
    same,
    fill,
    validate,
    open,
    rows,
    puts,
});

fn validate(schema: &Descriptor<'_>) -> Result<(), DescriptorError> {
    for collection in schema.collections {
        let id = collection.id;
        let mut count = 0;
        for field in apart(collection).map(|(_, field)| field) {
            let projected = collection.primary.contains(&field.number)
                || collection.order.iter().any(|p| p.field == field.number);
            if projected || !matches!(field.scalar, Scalar::Text | Scalar::Bytes) {
                return Err(DescriptorError::ApartField(id, field.number));
            }
            count += 1;
        }
        if count > MAX_APART {
            return Err(DescriptorError::ApartCount(id));
        }
    }
    Ok(())
}

/// A local collection's marker follows the four-byte field numbers in its layout.
#[doc(hidden)]
pub struct Layout<'a> {
    fields: &'a [u8],
    local_collection: bool,
    adopt: bool,
}

impl<'a> Layout<'a> {
    /// A paged layout ends in a source ID and a fixed-size checkpoint.
    pub fn is_paged(bytes: &[u8]) -> bool {
        bytes.len() >= 54 && bytes.len() % 4 == 2
    }

    pub fn read(
        schema: &Descriptor<'_>,
        collection: &Collection<'_>,
        stored: Option<&'a [u8]>,
        allow_local: bool,
    ) -> Result<Self, DescriptorError> {
        let id = collection.id;
        let bytes = stored.unwrap_or_default();
        let (fields, suffix) = bytes.split_at(bytes.len() / 4 * 4);
        let local = allow_local
            && !schema
                .sources
                .iter()
                .any(|source| source.collections.contains(&id));
        let adopt = match suffix {
            [] if local && stored.is_some() => return Err(DescriptorError::OwnershipChanged(id)),
            [] => local,
            [0] if local => false,
            [0] => return Err(DescriptorError::OwnershipChanged(id)),
            _ => return Err(DescriptorError::OpenStore(id, Refusal::DamagedStore)),
        };
        Ok(Self {
            fields,
            local_collection: local,
            adopt,
        })
    }

    /// An unmarked schema requires an empty stored field set.
    pub fn require_unmarked(&self, id: CollectionId) -> Result<(), DescriptorError> {
        if self.fields.is_empty() {
            Ok(())
        } else {
            Err(DescriptorError::OpenStore(id, Refusal::SchemaChanged))
        }
    }

    /// A schema without fields apart passes `None` and requires an empty stored field set.
    pub fn edit(
        self,
        id: CollectionId,
        key: Vec<u8>,
        wanted: Option<Vec<u8>>,
        store: &dyn Access,
    ) -> Result<Option<Operation>, DescriptorError> {
        let opened = |error| DescriptorError::OpenStore(id, store_refusal(error));
        let changed = self.fields != wanted.as_deref().unwrap_or_default();
        if self.adopt {
            let prefix = &key[..6];
            let mut end: [u8; 6] = prefix.try_into().unwrap();
            let last = end.iter().rposition(|&byte| byte != u8::MAX).unwrap();
            end[last] += 1;
            if has_entry(store, prefix, &end[..=last]).map_err(opened)? {
                return Err(DescriptorError::OwnershipChanged(id));
            }
        } else if wanted.is_none() {
            self.require_unmarked(id)?;
            return Ok(None);
        } else if changed {
            // Records and fields apart must be gone before changing their layout.
            let holds = |family| {
                let (mut lo, mut hi) = (key.clone(), key.clone());
                (lo[6], hi[6]) = (family, family + 1);
                has_entry(store, &lo, &hi).map_err(opened)
            };
            if holds(1)? || holds(6)? {
                return Err(DescriptorError::OpenStore(id, Refusal::SchemaChanged));
            }
        } else {
            return Ok(None);
        }
        let mut fields = wanted.unwrap_or_default();
        if self.local_collection {
            fields.push(0);
        }
        Ok(Some(if fields.is_empty() {
            Operation::Delete(key)
        } else {
            Operation::Put(key, fields)
        }))
    }
}

fn has_entry(store: &dyn Access, lo: &[u8], hi: &[u8]) -> Result<bool, StoreRefusal> {
    let mut found = false;
    let range = Range {
        lo: Bound::Included(lo),
        hi: Bound::Excluded(hi),
        limit: 1,
        reverse: false,
    };
    store.visit(range, &mut |_, _| {
        found = true;
        false
    })?;
    Ok(found)
}

/// A different field set requires an empty collection. Stage all changes after comparison.
fn open(
    schema: &Descriptor<'_>,
    layout_key: fn(CollectionId) -> Vec<u8>,
    store: &dyn Access,
    allow_local: bool,
    writes: &mut Vec<Operation>,
) -> Result<Option<CollectionId>, DescriptorError> {
    let opened = |id, error| DescriptorError::OpenStore(id, store_refusal(error));
    let layouts: Vec<_> = schema
        .collections
        .iter()
        .map(|c| layout_key(c.id))
        .collect();
    let refs: Vec<&[u8]> = layouts.iter().map(Vec::as_slice).collect();
    let stored = store.read_many(&refs).map_err(|e| opened(0, e))?;
    if stored.len() != layouts.len() {
        return Err(DescriptorError::OpenStore(0, Refusal::DamagedStore));
    }
    let mut first_change = None;
    for ((collection, key), stored) in schema.collections.iter().zip(layouts).zip(stored) {
        let id = collection.id;
        let wanted: Vec<u8> = apart(collection)
            .flat_map(|(_, field)| field.number.to_be_bytes())
            .collect();
        if stored.as_deref().is_some_and(Layout::is_paged) {
            return Err(DescriptorError::PagedOwnershipChanged(id));
        }
        let layout = Layout::read(schema, collection, stored.as_deref(), allow_local)?;
        if let Some(operation) = layout.edit(id, key, Some(wanted), store)? {
            first_change.get_or_insert(id);
            writes.push(operation);
        }
    }
    Ok(first_change)
}

fn rows(
    collection: &Collection<'_>,
    records: &[&[u8]],
    store: &dyn Access,
) -> Result<Vec<Option<Vec<u8>>>, Refusal> {
    let mut owned = Vec::new();
    for record in records {
        owned.push(record.to_vec());
        keys(collection, record, &mut owned);
    }
    let asked: Vec<&[u8]> = owned.iter().map(Vec::as_slice).collect();
    let values = store.read_many(&asked).map_err(store_refusal)?;
    if values.len() != asked.len() {
        return Err(Refusal::DamagedStore);
    }
    Ok(values)
}

fn puts<'b>(collection: &Collection<'_>, prefix: &[u8; 6], batch: &'b Batch) -> Box<Puts<'b>> {
    let numbers: Vec<u32> = apart(collection).map(|(_, field)| field.number).collect();
    let fields = field_puts(batch, prefix);
    Box::new(move |record| {
        let found = |number| {
            let field = field_key(record, number);
            let at = fields.binary_search_by(|(key, _)| (*key).cmp(field.as_slice()));
            at.ok().map(|at| fields[at].1.to_vec())
        };
        numbers.iter().map(|&number| found(number)).collect()
    })
}

fn field_puts<'b>(batch: &'b Batch, collection_prefix: &[u8]) -> Vec<(&'b [u8], &'b [u8])> {
    // The batch is in key order, so its field puts are too.
    batch
        .entries()
        .filter(|(key, _)| key.starts_with(collection_prefix) && key.get(6) == Some(&6))
        .filter_map(|(key, value)| Some((key, value?)))
        .collect()
}

#[cfg(test)]
#[path = "../tests/support/apart_index.rs"]
mod tests;

fn apart<'a>(collection: &'a Collection<'_>) -> impl Iterator<Item = (usize, &'a crate::Field)> {
    let fields = collection.fields.iter().enumerate();
    fields.filter(|(_, field)| field.apart.is_some())
}

fn keys(collection: &Collection<'_>, record: &[u8], keys: &mut Vec<Vec<u8>>) {
    keys.extend(apart(collection).map(|(_, field)| field_key(record, field.number)));
}

fn position(
    collection: &Collection<'_>,
    row: &Row,
    apart: &[Summary],
) -> Result<Position, Invalid> {
    let mut row = row.clone();
    for summary in apart {
        let slot = summary.slot as usize;
        let field = collection.fields.get(slot).ok_or(Invalid::Shape)?;
        let held = row.fields.get_mut(slot).ok_or(Invalid::Shape)?;
        if field.apart.is_none() || *held != Value::Null {
            return Err(Invalid::Shape);
        }
        // A key and order never hold a field apart, so any value of its type stands in.
        *held = match field.scalar {
            Scalar::Text => Value::Text(String::new()),
            _ => Value::Bytes(Vec::new()),
        };
    }
    collection.position(&row)
}

fn fill_row(
    collection: &Collection<'_>,
    record: Option<(&mut Row, &[Summary])>,
    values: &mut Values,
) -> bool {
    let (mut body, summaries) = match record {
        Some((body, summaries)) => (Some(body), summaries),
        None => (None, &[][..]),
    };
    let mut summaries = summaries.iter().peekable();
    for (slot, field) in apart(collection) {
        let Some(stored) = values.next() else {
            return false;
        };
        match (
            summaries.next_if(|summary| summary.slot as usize == slot),
            stored,
            &mut body,
        ) {
            (None, None, _) => {}
            (Some(summary), Some(bytes), Some(body)) => match fill(field.scalar, summary, bytes) {
                Some(value) => body.fields[slot] = value,
                None => return false,
            },
            _ => return false,
        }
    }
    summaries.next().is_none()
}

fn complete(
    collection: &Collection<'_>,
    body: &mut Row,
    summaries: &[Summary],
    puts: &[Option<Vec<u8>>],
    held: Option<(&Row, &[Summary])>,
) -> Option<bool> {
    for ((slot, field), put) in apart(collection).zip(puts) {
        let Some(summary) = summaries.iter().find(|s| s.slot as usize == slot) else {
            continue;
        };
        body.fields[slot] = match (put, held) {
            (Some(bytes), _) => value(field.scalar, bytes.clone())?,
            (None, Some((row, apart))) if apart.contains(summary) => row.fields[slot].clone(),
            (None, _) => return Some(false),
        };
    }
    Some(true)
}

fn value(scalar: Scalar, bytes: Vec<u8>) -> Option<Value> {
    match scalar {
        Scalar::Text => String::from_utf8(bytes).ok().map(Value::Text),
        Scalar::Bytes => Some(Value::Bytes(bytes)),
        _ => None,
    }
}

/// The first 16 bytes of SHA-256: no key to keep, and a crafted collision costs about 2^64.
fn sha256_128(bytes: &[u8]) -> [u8; 16] {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    let mut hash = [0; 16];
    hash.copy_from_slice(&digest[..16]);
    hash
}

fn encode(body: &Row, apart: &[Summary], bytes: &mut Vec<u8>) -> Result<(), Invalid> {
    body.shape.write(bytes)?;
    body.version.write(bytes)?;
    u32::try_from(body.fields.len())
        .map_err(|_| Invalid::Length)?
        .write(bytes)?;
    let mut summaries = apart.iter().peekable();
    for (slot, value) in body.fields.iter().enumerate() {
        match summaries.next_if(|summary| summary.slot as usize == slot) {
            Some(summary) => {
                bytes.push(SUMMARY_TAG);
                summary.length.write(bytes)?;
                bytes.extend(summary.hash);
            }
            None => value.write(bytes)?,
        }
    }
    match summaries.next() {
        Some(_) => Err(Invalid::Projection),
        None => Ok(()),
    }
}

fn decode(bytes: &mut &[u8]) -> Result<(Row, Vec<Summary>), Invalid> {
    let (shape, version) = (u32::read(bytes)?, u32::read(bytes)?);
    let count = u32::read(bytes)?;
    let mut apart = Vec::new();
    let mut fields = Vec::new();
    for slot in 0..count {
        if bytes.first() == Some(&SUMMARY_TAG) {
            *bytes = &bytes[1..];
            let length = u32::read(bytes)?;
            let [a, b] = [u64::read(bytes)?, u64::read(bytes)?];
            let mut hash = [0; 16];
            hash[..8].copy_from_slice(&a.to_be_bytes());
            hash[8..].copy_from_slice(&b.to_be_bytes());
            apart.push(Summary { slot, length, hash });
            fields.push(Value::Null);
        } else {
            fields.push(Value::read(bytes)?);
        }
    }
    if apart.is_empty() {
        return Err(Invalid::Projection);
    }
    let row = Row {
        shape,
        version,
        fields,
    };
    Ok((row, apart))
}

fn stored(
    collection: &Collection<'_>,
    key: &[u8],
    body: &Row,
    old: &[Summary],
) -> Result<Stored, Invalid> {
    let mut summaries = Vec::new();
    let mut writes = Vec::new();
    for (slot, field) in collection.fields.iter().enumerate() {
        if field.apart.is_none() {
            continue;
        }
        let held = old.iter().find(|summary| summary.slot as usize == slot);
        let bytes = match body.fields.get(slot).ok_or(Invalid::Projection)? {
            Value::Null => {
                if held.is_some() {
                    writes.push((field_key(key, field.number), None));
                }
                continue;
            }
            Value::Text(text) => text.as_bytes(),
            Value::Bytes(bytes) => bytes.as_slice(),
            _ => return Err(Invalid::Projection),
        };
        let summary = Summary {
            slot: slot as u32,
            length: u32::try_from(bytes.len()).map_err(|_| Invalid::Length)?,
            hash: sha256_128(bytes),
        };
        if held != Some(&summary) {
            writes.push((field_key(key, field.number), Some(bytes.to_vec())));
        }
        summaries.push(summary);
    }
    let mut apart = summaries.iter().peekable();
    let fields = body.fields.iter().enumerate().map(|(slot, value)| {
        match apart.next_if(|summary| summary.slot as usize == slot) {
            Some(_) => Value::Null,
            None => value.clone(),
        }
    });
    let body = Row {
        shape: body.shape,
        version: body.version,
        fields: fields.collect(),
    };
    Ok(Stored {
        body,
        summaries,
        writes,
    })
}

fn same(old: &Row, old_apart: &[Summary], body: &Row, summaries: &[Summary]) -> bool {
    (old.shape, old.version) == (body.shape, body.version)
        && old.fields.len() == body.fields.len()
        && body.fields.iter().enumerate().all(|(slot, value)| {
            let find = |list: &[Summary]| list.iter().find(|s| s.slot as usize == slot).copied();
            match (find(old_apart), find(summaries)) {
                (Some(old), new) => Some(old) == new,
                (None, _) => &old.fields[slot] == value,
            }
        })
}

fn fill(scalar: Scalar, summary: &Summary, bytes: Vec<u8>) -> Option<Value> {
    if bytes.len() != summary.length as usize || sha256_128(&bytes) != summary.hash {
        return None;
    }
    value(scalar, bytes)
}
