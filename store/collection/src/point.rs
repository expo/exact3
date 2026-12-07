use crate::{
    coverage,
    reclaim::Jobs,
    storage::{marker, named_record_key, order_key, primary_key, read_primary, PrimaryRecord},
    store_refusal,
};
use exact_collection_api::ordered::Map;
use exact_collection_api::{
    Collection, Counts, Delta, DeltaEdit, Descriptor, Holding, Identity, Invalid, Position,
    RecordEdit, Refusal, Row, Size, SourceId, Value,
};
use exact_store_api::{
    Batch as StoreBatch, Bound, Operation, Store, ENTRY_HEADER_BYTES, MAX_BATCH_BYTES,
};

pub(crate) struct Writes {
    entries: Map<Vec<u8>, Option<Vec<u8>>>,
    submitted: usize,
    packet: usize,
    probe: Option<Probe>,
}

struct Probe {
    limit: usize,
    remaining: usize,
}

impl Writes {
    pub(crate) fn new(limit: Option<usize>) -> Self {
        Self {
            entries: Map::new(),
            submitted: 0,
            packet: 4,
            probe: limit.map(|limit| Probe {
                limit,
                remaining: limit / 8,
            }),
        }
    }

    // Some inputs (for example, absent removes) need validation without adding a write.
    pub(crate) fn visit(&mut self) -> Result<(), Refusal> {
        if let Some(probe) = &mut self.probe {
            probe.remaining = probe
                .remaining
                .checked_sub(1)
                .ok_or_else(|| oversize(probe.limit.saturating_add(1), probe.limit))?;
        }
        Ok(())
    }

    pub(crate) fn payload(&self, bytes: usize) -> Result<(), Refusal> {
        if let Some(probe) = &self.probe {
            if bytes > probe.limit {
                return Err(oversize(bytes, probe.limit));
            }
        }
        Ok(())
    }

    pub(crate) fn row_payload(&self, row: &Row) -> Result<(), Refusal> {
        self.payload(
            row.fields
                .iter()
                .map(|field| match field {
                    Value::Bytes(bytes) => bytes.len(),
                    Value::Text(text) => text.len(),
                    _ => 0,
                })
                .sum(),
        )
    }

    pub(crate) fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<(), Refusal> {
        self.write(key, Some(value), false)
    }

    pub(crate) fn delete(&mut self, key: Vec<u8>) -> Result<(), Refusal> {
        self.write(key, None, false)
    }

    pub(crate) fn mark(&mut self, key: Vec<u8>, value: Option<Vec<u8>>) -> Result<(), Refusal> {
        self.write(key, value, true)
    }

    pub(crate) fn forget_mark(&mut self, key: &[u8]) {
        if let Some(old) = self.entries.remove(key) {
            let bytes = key.len() + old.as_ref().map_or(0, Vec::len);
            self.packet -= 8 + bytes;
            self.submitted -= ENTRY_HEADER_BYTES + bytes;
        }
    }

    fn write(
        &mut self,
        key: Vec<u8>,
        value: Option<Vec<u8>>,
        collapse: bool,
    ) -> Result<(), Refusal> {
        exact_store_api::validate_key(&key).map_err(store_refusal)?;
        let bytes = key.len() + value.as_ref().map_or(0, Vec::len);
        self.packet += 8 + bytes;
        self.submitted += ENTRY_HEADER_BYTES + bytes;
        let key_len = key.len();
        if let Some(old) = self.entries.insert(key, value) {
            let bytes = key_len + old.as_ref().map_or(0, Vec::len);
            self.packet -= 8 + bytes;
            if collapse {
                self.submitted -= ENTRY_HEADER_BYTES + bytes;
            }
        }
        if let Some(probe) = &self.probe {
            if self.packet > probe.limit {
                return Err(oversize(self.packet, probe.limit));
            }
        }
        if self.submitted > MAX_BATCH_BYTES {
            return Err(oversize(self.submitted, MAX_BATCH_BYTES));
        }
        Ok(())
    }

    // LLP 1172.026.005 §4. Charge the final namespaced keys to the same write set.
    pub(crate) fn source_records(
        &mut self,
        source: SourceId,
        records: &[RecordEdit<'_>],
    ) -> Result<(), Refusal> {
        for &edit in records {
            self.visit()?;
            match edit {
                RecordEdit::Put { name, value } => {
                    let key = named_record_key(source, name)?;
                    if value.len() > MAX_BATCH_BYTES {
                        return Err(oversize(value.len(), MAX_BATCH_BYTES));
                    }
                    self.payload(value.len())?;
                    self.put(key, value.to_vec())?;
                }
                RecordEdit::Delete { name } => self.delete(named_record_key(source, name)?)?,
            }
        }
        Ok(())
    }

    pub(crate) fn local_points(
        &mut self,
        schema: &Descriptor<'_>,
        store: &impl Store,
        jobs: &Jobs,
        local: &[Delta],
    ) -> Result<(), Refusal> {
        let mut rows = Rows::new();
        let mut ignored = Counts::default();
        for delta in local {
            self.visit()?;
            let collection = schema
                .collection(delta.collection)
                .map_err(|_| Refusal::WrongCollection)?;
            if collection.holding != Holding::Resident
                || schema
                    .sources
                    .iter()
                    .any(|source| source.collections.contains(&collection.id))
            {
                return Err(Refusal::WrongCollection);
            }
            let point = match &delta.edit {
                DeltaEdit::Put(row) => {
                    self.row_payload(row)?;
                    Point::put(collection, row)?
                }
                DeltaEdit::Remove(key) => Point::remove(collection, key)?,
                DeltaEdit::Replace(_) | DeltaEdit::Mark(_) => return Err(Refusal::WrongShape),
            };
            point.apply(store, jobs, 0, &mut rows, self, &mut ignored)?;
        }
        Ok(())
    }

    pub(crate) fn orders(&self, bounds: (Bound<&[u8]>, Bound<&[u8]>)) -> Vec<Vec<u8>> {
        self.entries
            .range::<[u8]>(bounds)
            .filter(|(_, value)| value.is_some())
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// The same writes under other keys; entries an earlier write replaced stay charged.
    pub(crate) fn rekey(self, rename: impl Fn(Vec<u8>) -> Vec<u8>) -> Result<Self, Refusal> {
        let kept: usize = self
            .entries
            .iter()
            .map(|(key, value)| ENTRY_HEADER_BYTES + key.len() + value.as_ref().map_or(0, Vec::len))
            .sum();
        let mut renamed = Self::new(None);
        for (key, value) in self.entries {
            renamed.write(rename(key), value, false)?;
        }
        renamed.submitted += self.submitted.saturating_sub(kept);
        Ok(renamed)
    }

    pub(crate) fn limit_submitted(&self, limit: usize) -> Result<(), Refusal> {
        if self.submitted > limit {
            return Err(oversize(self.submitted, limit));
        }
        Ok(())
    }

    pub(crate) fn finish(self, light: bool) -> Result<StoreBatch, Refusal> {
        if light && self.packet > 4096 {
            return Err(oversize(self.packet, 4096));
        }
        StoreBatch::new(self.entries.into_iter().map(|(key, value)| match value {
            Some(value) => Operation::Put(key, value),
            None => Operation::Delete(key),
        }))
        .map_err(store_refusal)
    }
}

fn oversize(actual: usize, limit: usize) -> Refusal {
    Refusal::OversizeBatch(Size {
        actual: actual as u64,
        limit: limit as u64,
    })
}

pub(crate) struct Point<'schema, 'row> {
    pub(crate) collection: &'schema Collection<'schema>,
    pub(crate) key: Vec<u8>,
    pub(crate) put: Option<(&'row Row, Position)>,
}

pub(crate) enum PutEffect {
    Inserted,
    Edited,
    Moved,
    Identical,
}

impl PutEffect {
    pub(crate) fn add(self, counts: &mut Counts) {
        match self {
            Self::Inserted => counts.inserted += 1,
            Self::Edited => counts.edited += 1,
            Self::Moved => counts.moved += 1,
            Self::Identical => counts.identical += 1,
        }
    }
}

impl<'schema, 'row> Point<'schema, 'row> {
    pub(crate) fn remove(
        collection: &'schema Collection<'schema>,
        key: &[Value],
    ) -> Result<Self, Refusal> {
        Ok(Self {
            collection,
            key: primary_key(collection, key)?,
            put: None,
        })
    }

    pub(crate) fn put(
        collection: &'schema Collection<'schema>,
        row: &'row Row,
    ) -> Result<Self, Refusal> {
        let position = collection.position(row).map_err(position_error)?;
        Ok(Self {
            collection,
            key: primary_key(collection, &position.key)?,
            put: Some((row, position)),
        })
    }

    pub(crate) fn apply(
        self,
        store: &impl Store,
        jobs: &Jobs,
        seq: u64,
        rows: &mut Rows,
        writes: &mut Writes,
        counts: &mut Counts,
    ) -> Result<Option<(Position, PutEffect)>, Refusal> {
        let Self {
            collection,
            key,
            put,
        } = self;
        let previous = gather(store, rows, collection, &key)?;
        let old = previous.take();
        let old_order = old
            .as_ref()
            .map(|record| {
                order_key(collection, &record.position, record.generation)
                    .map_err(|_| Refusal::DamagedStore)
            })
            .transpose()?;
        let old_generation = old
            .as_ref()
            .map(|record| coverage::at_row(store, jobs, collection, &record.position))
            .transpose()?;
        let visible = old
            .as_ref()
            .filter(|record| Some(record.generation) == old_generation);
        let Some((body, position)) = put else {
            counts.absent += u32::from(visible.is_none());
            counts.removed += u32::from(visible.is_some());
            if let Some(mark) = marker(collection) {
                let mut fields = Vec::new();
                (mark.keys)(collection, &key, &mut fields);
                for field in fields {
                    writes.delete(field)?;
                }
            }
            if let Some(order) = old_order {
                writes.delete(order)?;
                writes.delete(key)?;
            }
            return Ok(None);
        };
        let generation = match &old {
            Some(record) if record.position == position => {
                old_generation.unwrap_or_else(|| crate::invariant("queried previous position"))
            }
            _ => coverage::at_row(store, jobs, collection, &position)?,
        };
        let order = order_key(collection, &position, generation)?;
        let mark = marker(collection);
        let (stored, summaries) = match mark {
            None => (body.clone(), Vec::new()),
            Some(mark) => {
                let held = old.as_ref().map_or(&[][..], |old| &old.apart[..]);
                let split = (mark.stored)(collection, &key, body, held).map_err(row_error)?;
                for (field, bytes) in split.writes {
                    match bytes {
                        Some(bytes) => writes.put(field, bytes)?,
                        None => writes.delete(field)?,
                    }
                }
                (split.body, split.summaries)
            }
        };
        let same = |record: &PrimaryRecord| match mark {
            None => &record.body == body,
            Some(mark) => (mark.same)(&record.body, &record.apart, body, &summaries),
        };
        let effect = match visible {
            None => PutEffect::Inserted,
            Some(record) if record.position != position => PutEffect::Moved,
            Some(record) if !same(record) => PutEffect::Edited,
            Some(_) => PutEffect::Identical,
        };
        if old_order.as_ref() != Some(&order) {
            if let Some(old) = old_order {
                writes.delete(old)?;
            }
            writes.put(order, Vec::new())?;
        }
        let identity = old
            .map(|record| record.identity)
            .unwrap_or_else(|| Identity {
                collection: collection.id,
                key: position.key.clone(),
            });
        let record = PrimaryRecord {
            body: stored,
            identity,
            position: position.clone(),
            generation,
            stamp: seq,
            apart: summaries,
        };
        writes.put(key, record.encode(mark).map_err(row_error)?)?;
        *previous = Some(record);
        Ok(Some((position, effect)))
    }
}

/// A row whose position cannot be stored: a key too long for the store is the wrong key.
pub(crate) fn position_error(error: Invalid) -> Refusal {
    match error {
        Invalid::Length => Refusal::WrongKey,
        _ => row_error(error),
    }
}

fn row_error(error: Invalid) -> Refusal {
    match error {
        Invalid::Number => Refusal::WrongNumber,
        _ => Refusal::WrongShape,
    }
}

pub(crate) type Rows = Map<Vec<u8>, Option<PrimaryRecord>>;

pub(crate) fn gather<'a>(
    store: &impl Store,
    rows: &'a mut Rows,
    collection: &Collection<'_>,
    key: &[u8],
) -> Result<&'a mut Option<PrimaryRecord>, Refusal> {
    rows.get_or_try_insert(key, || {
        let values = store.get_many(&[key]).map_err(store_refusal)?;
        let [value] = values.try_into().map_err(|_| Refusal::DamagedStore)?;
        Ok((key.to_vec(), read_primary(collection, key, value)?))
    })
}
