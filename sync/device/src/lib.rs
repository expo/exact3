//! The Notes device port over one exclusive collection grant (LLP 1203.000 §2).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use exact_collection_api::{
    Advance, Anchor, ApplyReply, Batch, Changes, CollectionId, Coverage, Cut, Delta, DeltaEdit,
    Demand, Durability, EdgeState, Mark, Receipt, RecordEdit, Refusal, Resume, Row, SourceId,
    SourceState, Span, Value,
};
use exact_sync_api::{
    decode_head, decode_kept, decode_pending, encode_head, encode_kept, encode_pending,
    Batch as SyncBatch, Commit, Edit, Limits, Port, RecordError, RowChanges, Rows, Stored,
};
use exact_sync_client::{notes, wire::KEY_BYTES};

const HEAD: &[u8] = &[0];
const PENDING: u8 = 1;
const KEPT: u8 = 2;

#[derive(Clone, Copy, Debug)]
pub struct Table {
    pub collection: CollectionId,
    pub shape: u32,
    pub version: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Binding {
    pub source: SourceId,
    pub notes: Table,
    pub drafts: Table,
}

/// The exclusive collection grant for the source and device-local table in a binding.
pub trait CollectionPort {
    /// Checks the original opener's epoch on every resume and reopens a fenced grant
    /// under that epoch. `LostAuthority` means the opener was permanently superseded.
    fn resume(&mut self) -> Result<Resume, Refusal>;
    fn record(&self, name: &[u8]) -> Result<Option<Vec<u8>>, Refusal>;
    fn records(
        &self,
        prefix: &[u8],
        limit: usize,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal>;
    fn open_window(&mut self, demand: Demand) -> Result<Receipt, Refusal>;
    fn close_window(&mut self, lease: u64) -> Result<(), Refusal>;
    /// A busy refusal leaves the grant usable and the entire batch absent.
    fn apply_with_local(
        &mut self,
        batch: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
    ) -> ApplyReply;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    LoadRequired,
    Collection(Refusal),
    Repeated(u64),
    Position,
    RecordName,
    Record(RecordError),
    EntryLimit,
    IncompleteWindow,
    NotesRow,
    InvalidForm,
}

pub struct DevicePort<P> {
    collection: P,
    binding: Binding,
    limits: Limits,
    sequence: Option<u64>,
    superseded: bool,
    confirmed: BTreeSet<Vec<u8>>,
}

impl<P> DevicePort<P> {
    pub fn new(collection: P, binding: Binding, limits: Limits) -> Self {
        Self {
            collection,
            binding,
            limits,
            sequence: None,
            superseded: false,
            confirmed: BTreeSet::new(),
        }
    }

    pub fn into_inner(self) -> P {
        self.collection
    }
}

impl<P: CollectionPort> Port for DevicePort<P> {
    type Error = Error;

    fn load(&mut self) -> Result<(Stored, bool), Error> {
        self.sequence = None;
        if self.superseded {
            return Err(Error::Collection(Refusal::LostAuthority));
        }
        let resume = self.collection.resume().map_err(|error| {
            self.superseded = error == Refusal::LostAuthority;
            Error::Collection(error)
        })?;
        let position = match resume.tokens.as_slice() {
            [] => 0,
            bytes => {
                let position = u64::from_be_bytes(bytes.try_into().map_err(|_| Error::Position)?);
                if position == 0 {
                    return Err(Error::Position);
                }
                position
            }
        };
        let head = self
            .collection
            .record(HEAD)
            .map_err(Error::Collection)?
            .as_deref()
            .map(decode_head)
            .transpose()
            .map_err(Error::Record)?;
        let limit = usize::from(self.limits.pending);
        let pending = read_run(&self.collection, PENDING, limit, decode_pending)?;
        let kept = read_run(&self.collection, KEPT, limit, decode_kept)?;
        if pending.len() + kept.len() > limit {
            return Err(Error::EntryLimit);
        }
        let confirmed = if position == 0 {
            Rows::new()
        } else {
            read_window(
                &mut self.collection,
                self.binding.notes,
                self.limits.rows,
                resume.head,
            )?
        };
        let stored = Stored {
            head,
            pending,
            kept,
            confirmed,
            position,
        };
        stored
            .admit(&SyncBatch::default(), self.limits)
            .map_err(|_| Error::InvalidForm)?;
        self.confirmed = stored.confirmed.keys().cloned().collect();
        self.sequence = Some(resume.head);
        Ok((stored, resume.durable))
    }

    fn commit(&mut self, batch: &SyncBatch) -> Commit<Error> {
        let Some(sequence) = self.sequence else {
            return Commit::Failed(Error::LoadRequired);
        };
        let Some(seq) = sequence.checked_add(1) else {
            self.sequence = None;
            return Commit::Failed(Error::Collection(Refusal::Exhausted));
        };
        let Some(deltas) = self.confirmed_deltas(batch) else {
            return Commit::Refused;
        };
        let state = batch
            .position
            .map_or(SourceState::Keep, |(expected, next)| {
                SourceState::Advance(Advance {
                    expected: if expected == 0 {
                        vec![]
                    } else {
                        expected.to_be_bytes().to_vec()
                    },
                    next: next.to_be_bytes().to_vec(),
                })
            });
        let input = Batch {
            source: self.binding.source,
            seq,
            state,
            durability: if batch.strict {
                Durability::Strict
            } else {
                Durability::Relaxed
            },
            deltas,
        };
        let values = record_values(batch);
        let records: Vec<_> = values
            .iter()
            .map(|(name, value)| match value {
                Some(value) => RecordEdit::Put { name, value },
                None => RecordEdit::Delete { name },
            })
            .collect();
        let local: Vec<_> = batch
            .device_only
            .iter()
            .map(|Edit { key, value }| {
                let key = Value::Bytes(key.clone());
                let edit = match value {
                    Some(value) => DeltaEdit::Put(
                        self.binding
                            .drafts
                            .row(vec![key, Value::Bytes(value.clone())]),
                    ),
                    None => DeltaEdit::Remove(vec![key]),
                };
                Delta {
                    collection: self.binding.drafts.collection,
                    edit,
                }
            })
            .collect();

        let error = match self.collection.apply_with_local(&input, &records, &local) {
            ApplyReply::Accepted(ack) => {
                self.sequence = Some(ack.seq);
                match &batch.confirmed {
                    RowChanges::Edit(edits) => {
                        for Edit { key, value } in edits {
                            if value.is_some() {
                                self.confirmed.insert(key.clone());
                            } else {
                                self.confirmed.remove(key.as_slice());
                            }
                        }
                    }
                    RowChanges::Replace(rows) => self.confirmed = rows.keys().cloned().collect(),
                }
                return Commit::Applied;
            }
            ApplyReply::Refused(Refusal::OversizeBatch(_) | Refusal::WrongKey) => {
                return Commit::Refused
            }
            ApplyReply::Refused(Refusal::Busy) => return Commit::Busy,
            ApplyReply::Refused(Refusal::LostReply | Refusal::HostFailure) => {
                self.sequence = None;
                return Commit::Unknown;
            }
            ApplyReply::Repeated(head) => Error::Repeated(head),
            ApplyReply::Refused(error) => Error::Collection(error),
        };
        self.sequence = None;
        Commit::Failed(error)
    }
}

impl<P> DevicePort<P> {
    fn confirmed_deltas(&self, batch: &SyncBatch) -> Option<Vec<Delta>> {
        let table = self.binding.notes;
        let mut deltas = Vec::new();
        if batch
            .position
            .is_some_and(|(expected, next)| expected == 0 && next > 0)
        {
            deltas.push(Delta {
                collection: table.collection,
                edit: DeltaEdit::Mark(Mark {
                    coverage: Coverage::Loaded,
                    span: Span {
                        prefix: vec![],
                        lo: Cut::Low,
                        hi: Cut::High,
                    },
                }),
            });
        }
        let mut change = |key: &[u8], value: Option<&[u8]>| {
            let edit = match value {
                Some(bytes) => DeltaEdit::Put(table.note_row(key, bytes)?),
                None => DeltaEdit::Remove(vec![Value::Text(note_key(key)?.into())]),
            };
            deltas.push(Delta {
                collection: table.collection,
                edit,
            });
            Some(())
        };
        match &batch.confirmed {
            RowChanges::Edit(edits) => {
                for Edit { key, value } in edits {
                    change(key, value.as_deref())?;
                }
            }
            RowChanges::Replace(rows) => {
                for key in &self.confirmed {
                    if !rows.contains_key(key) {
                        change(key, None)?;
                    }
                }
                for (key, value) in rows {
                    change(key, Some(value))?;
                }
            }
        }
        Some(deltas)
    }
}

impl Table {
    /// Decode a Notes row in this table's stored shape.
    pub fn note_row(self, key: &[u8], bytes: &[u8]) -> Option<Row> {
        let key = note_key(key)?;
        let (title, body) = notes::row_parts(bytes)?;
        if notes::row(title, body).len() != bytes.len() {
            return None;
        }
        Some(self.row(vec![
            Value::Text(key.into()),
            Value::Text(std::str::from_utf8(title).ok()?.into()),
            Value::Text(std::str::from_utf8(body).ok()?.into()),
        ]))
    }

    fn row(self, fields: Vec<Value>) -> Row {
        Row {
            shape: self.shape,
            version: self.version,
            fields,
        }
    }
}

fn note_key(key: &[u8]) -> Option<&str> {
    (1..=KEY_BYTES).contains(&key.len()).then_some(())?;
    std::str::from_utf8(key).ok()
}

fn record_values(batch: &SyncBatch) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
    let mut records = Vec::new();
    if let Some(head) = &batch.head {
        records.push((HEAD.to_vec(), Some(encode_head(head))));
    }
    let name = |prefix, number: u64| {
        let mut name = vec![prefix];
        name.extend(number.to_be_bytes());
        name
    };
    for (&number, operation) in &batch.pending {
        records.push((
            name(PENDING, number),
            operation.as_deref().map(encode_pending),
        ));
    }
    for (&number, kept) in &batch.kept {
        records.push((name(KEPT, number), kept.as_ref().map(encode_kept)));
    }
    records
}

fn read_run<T>(
    collection: &impl CollectionPort,
    prefix: u8,
    limit: usize,
    decode: impl Fn(&[u8]) -> Result<T, RecordError>,
) -> Result<BTreeMap<u64, T>, Error> {
    let mut run = BTreeMap::new();
    let mut error = None;
    collection
        .records(&[prefix], limit + 1, &mut |name, value| {
            let item = (|| {
                if run.len() == limit {
                    return Err(Error::EntryLimit);
                }
                let number = name
                    .strip_prefix(&[prefix])
                    .and_then(|number| number.try_into().ok())
                    .map(u64::from_be_bytes)
                    .ok_or(Error::RecordName)?;
                if run
                    .insert(number, decode(value).map_err(Error::Record)?)
                    .is_some()
                {
                    return Err(Error::RecordName);
                }
                Ok(())
            })();
            error = item.err();
            error.is_none()
        })
        .map_err(Error::Collection)?;
    error.map_or(Ok(run), Err)
}

fn read_window(
    collection: &mut impl CollectionPort,
    table: Table,
    limit: u16,
    seq: u64,
) -> Result<Rows, Error> {
    let receipt = collection
        .open_window(Demand {
            collection: table.collection,
            prefix: vec![],
            anchor: Anchor::Start,
            before: 0,
            after: u32::from(limit.saturating_sub(1)),
            velocity_rows_per_second: 0.0,
        })
        .map_err(Error::Collection)?;
    collection
        .close_window(receipt.lease)
        .map_err(Error::Collection)?;
    if receipt.head != seq
        || receipt.low.state != EdgeState::End
        || receipt.high.state != EdgeState::End
    {
        return Err(Error::IncompleteWindow);
    }
    let Changes::Reset(run) = receipt.changes else {
        return Err(Error::IncompleteWindow);
    };
    if run.len() > usize::from(limit) {
        return Err(Error::IncompleteWindow);
    }
    let mut rows = Rows::new();
    for presented in run {
        let row = presented.row;
        let [Value::Text(key), Value::Text(title), Value::Text(body)] = row.fields.as_slice()
        else {
            return Err(Error::NotesRow);
        };
        if row.shape != table.shape
            || row.version != table.version
            || note_key(key.as_bytes()).is_none()
        {
            return Err(Error::NotesRow);
        }
        let encoded = notes::row(title.as_bytes(), body.as_bytes());
        let parts = notes::row_parts(&encoded);
        if parts != Some((title.as_bytes(), body.as_bytes()))
            || rows.insert(key.as_bytes().to_vec(), encoded).is_some()
        {
            return Err(Error::NotesRow);
        }
    }
    Ok(rows)
}
