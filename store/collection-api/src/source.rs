//! Convert a selector's ordered records to one collection's rows.

mod number;

use crate::descriptor::{escape, ORDER_BODY_BYTES};
use crate::{Collection, Row, Scalar, Value};
use std::collections::{hash_map::Entry, HashMap};
use std::hash::{BuildHasher, Hash, Hasher};

/// A borrowed view of the selector's five value cases.
///
/// A selected number is text carrying its JSON lexeme. Nullable fields are
/// options, with both missing and explicit null represented by an empty option.
pub trait View<'a>: Copy {
    /// Items in reply order.
    fn list(self) -> Option<impl Iterator<Item = Self>>;
    /// Fields in descriptor order.
    fn record(self) -> Option<impl Iterator<Item = Self>>;
    /// The outer option identifies the case. The inner option is its payload.
    fn option(self) -> Option<Option<Self>>;
    fn text(self) -> Option<&'a str>;
    fn boolean(self) -> Option<bool>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanRefusal {
    Bytes(u32),
    EmptyPrimary,
    MissingProjection(u32),
    NullableProjection(u32),
    InvalidPrefix,
    /// The named projection puts the minimum position width over its limit.
    ProjectionTooWide(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Case,
    /// Malformed JSON number text or a value outside the scalar's exactness rule.
    InexactNumber,
    RepeatedKey,
    ProjectionTooWide,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refusal {
    /// Zero-based row index, absent for a wrong top-level case.
    pub row: Option<usize>,
    /// Descriptor field number, absent for a wrong list, record case or arity.
    pub field: Option<u32>,
    pub kind: Kind,
}

/// Owns the field layout, primary slots and text budget for a collection.
pub struct Plan {
    shape: u32,
    version: u32,
    fields: Vec<FieldPlan>,
    primary: Vec<usize>,
    text_room: usize,
}

struct FieldPlan {
    number: u32,
    scalar: Scalar,
    nullable: bool,
    text_uses: usize,
}

impl Plan {
    /// Prepare a collection from a validated descriptor. The descriptor
    /// validator checks duplicate field numbers. The plan refuses a nullable
    /// key or order field.
    #[inline]
    pub fn new(collection: &Collection<'_>) -> Result<Self, PlanRefusal> {
        let mut fields = Vec::with_capacity(collection.fields.len());
        for field in collection.fields {
            if field.scalar == Scalar::Bytes {
                return Err(PlanRefusal::Bytes(field.number));
            }
            fields.push(FieldPlan {
                number: field.number,
                scalar: field.scalar,
                nullable: field.nullable,
                text_uses: 0,
            });
        }
        if collection.primary.is_empty() {
            return Err(PlanRefusal::EmptyPrimary);
        }
        if collection.prefix_len > collection.order.len() {
            return Err(PlanRefusal::InvalidPrefix);
        }
        let order = collection.order.iter().map(|p| (p.field, false));
        let key = collection.primary.iter().map(|&field| (field, true));
        let mut primary = Vec::with_capacity(collection.primary.len());
        // A position has two discriminator bytes in addition to its components.
        let mut room = ORDER_BODY_BYTES - 2;
        for (number, is_primary) in order.chain(key) {
            let slot = collection
                .slot(number)
                .map_err(|_| PlanRefusal::MissingProjection(number))?;
            let field = &mut fields[slot];
            if field.nullable {
                return Err(PlanRefusal::NullableProjection(number));
            }
            let bytes = match field.scalar {
                Scalar::Text => {
                    field.text_uses += 1;
                    0
                }
                Scalar::Boolean => 1,
                _ => 8,
            };
            room = room
                .checked_sub(bytes)
                .ok_or(PlanRefusal::ProjectionTooWide(number))?;
            if is_primary {
                primary.push(slot);
            }
        }
        // Reserve each text terminator so a width refusal at conversion names
        // a payload the caller can shorten.
        for field in &fields {
            room = field
                .text_uses
                .checked_mul(2)
                .and_then(|bytes| room.checked_sub(bytes))
                .ok_or(PlanRefusal::ProjectionTooWide(field.number))?;
        }
        Ok(Self {
            shape: collection.shape,
            version: collection.version,
            fields,
            primary,
            text_room: room,
        })
    }

    /// Convert in reply order, stopping at the first refused row. A refused
    /// reply may have copied earlier rows and the refused row's earlier fields.
    /// The call drops everything it staged on refusal.
    ///
    /// A width refusal names the first projected text field in descriptor order
    /// whose escaped payload, counted once per projection, exceeds the
    /// remaining position budget.
    ///
    /// Numeric text must be one JSON number. Integers must fit their declared
    /// scalar exactly. A fractional decimal in a Number field rounds to the
    /// nearest binary64, with ties to even.
    ///
    /// The rows carry no ticket. A whole-collection page uses an empty prefix
    /// and `Low` and `High` cuts. The caller supplies the prefix and cuts of a
    /// scoped page. Rows of distinct prefixes can convert together. The page
    /// port refuses rows outside the ticket's span.
    pub fn convert<'value>(&self, reply: impl View<'value>) -> Result<Vec<Row>, Refusal> {
        let records = reply.list().ok_or(Refusal {
            row: None,
            field: None,
            kind: Kind::Case,
        })?;
        let reserve = records.size_hint().0.min(32);
        let mut rows: Vec<Row> = Vec::with_capacity(reserve);
        let mut keys = HashMap::new();
        for (index, record) in records.enumerate() {
            let fields = self.convert_record(record, index)?;
            if let [first] = rows.as_slice() {
                // A single row needs no key table.
                keys.reserve(reserve.max(2));
                remember_key(&mut keys, &[], self.key(&first.fields));
            }
            if index != 0 && !remember_key(&mut keys, &rows, self.key(&fields)) {
                return Err(Refusal {
                    row: Some(index),
                    field: Some(self.fields[self.primary[0]].number),
                    kind: Kind::RepeatedKey,
                });
            }
            rows.push(Row {
                shape: self.shape,
                version: self.version,
                fields,
            });
        }
        Ok(rows)
    }

    fn convert_record<'a>(
        &self,
        record: impl View<'a>,
        index: usize,
    ) -> Result<Vec<Value>, Refusal> {
        let case = Refusal {
            row: Some(index),
            field: None,
            kind: Kind::Case,
        };
        let mut input = record.record().ok_or(case)?;
        let mut fields = Vec::with_capacity(self.fields.len());
        let mut room = self.text_room;
        let mut failure = None;
        for field in &self.fields {
            let value = input.next().ok_or(case)?;
            // Finish checking the record's arity after a field refusal.
            if failure.is_none() {
                match convert_field(field, value, &mut room) {
                    Ok(value) => fields.push(value),
                    Err(kind) => {
                        failure = Some(Refusal {
                            row: Some(index),
                            field: Some(field.number),
                            kind,
                        });
                    }
                }
            }
        }
        if input.next().is_some() {
            return Err(case);
        }
        failure.map_or(Ok(fields), Err)
    }

    #[inline]
    fn key<'a>(&'a self, fields: &'a [Value]) -> Key<'a> {
        Key {
            slots: &self.primary,
            fields,
        }
    }
}

fn convert_field<'a>(
    field: &FieldPlan,
    input: impl View<'a>,
    text_room: &mut usize,
) -> Result<Value, Kind> {
    let value = if field.nullable {
        match input.option().ok_or(Kind::Case)? {
            Some(value) => value,
            None => return Ok(Value::Null),
        }
    } else {
        input
    };
    match field.scalar {
        Scalar::Text => {
            let text = value.text().ok_or(Kind::Case)?;
            if field.text_uses != 0 {
                spend_text(text, field.text_uses, text_room).ok_or(Kind::ProjectionTooWide)?;
            }
            Ok(Value::Text(text.to_owned()))
        }
        Scalar::Boolean => value.boolean().map(Value::Boolean).ok_or(Kind::Case),
        Scalar::Unsigned | Scalar::Signed | Scalar::Number => {
            number::convert(value.text().ok_or(Kind::Case)?, field.scalar)
                .ok_or(Kind::InexactNumber)
        }
        Scalar::Bytes => Err(Kind::Case),
    }
}

#[inline]
fn spend_text(text: &str, uses: usize, room: &mut usize) -> Option<()> {
    let payload = *room / uses;
    if text.len() > payload {
        return None;
    }
    let mut left = payload + 2;
    escape(text.as_bytes(), |_| {
        left = left.checked_sub(1)?;
        Some(())
    })?;
    *room -= (payload - left) * uses;
    Some(())
}

struct KeyRows {
    first: usize,
    collisions: Vec<usize>,
}

fn remember_key<S: BuildHasher>(
    keys: &mut HashMap<u64, KeyRows, S>,
    rows: &[Row],
    key: Key<'_>,
) -> bool {
    let hash = keys.hasher().hash_one(&key);
    match keys.entry(hash) {
        Entry::Vacant(entry) => {
            entry.insert(KeyRows {
                first: rows.len(),
                collisions: Vec::new(),
            });
        }
        Entry::Occupied(mut entry) => {
            let indices = entry.get_mut();
            let matches = |index: usize| {
                key.fields()
                    .eq(key.slots.iter().map(|&slot| &rows[index].fields[slot]))
            };
            if matches(indices.first) || indices.collisions.iter().copied().any(matches) {
                return false;
            }
            indices.collisions.push(rows.len());
        }
    }
    true
}

struct Key<'a> {
    slots: &'a [usize],
    fields: &'a [Value],
}

impl Key<'_> {
    #[inline]
    fn fields(&self) -> impl Iterator<Item = &Value> {
        self.slots.iter().map(|&slot| &self.fields[slot])
    }
}

impl Hash for Key<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for value in self.fields() {
            match value {
                Value::Text(value) => value.hash(state),
                Value::Boolean(value) => value.hash(state),
                Value::Unsigned(value) => value.hash(state),
                Value::Signed(value) => value.hash(state),
                Value::Number(value) => value.to_bits().hash(state),
                Value::Bytes(value) => value.hash(state),
                Value::Null => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::BuildHasherDefault;

    #[test]
    fn shared_hash_checks_every_primary_field_and_keeps_distinct_keys() {
        #[derive(Default)]
        struct SameHash;

        impl Hasher for SameHash {
            fn finish(&self) -> u64 {
                0
            }

            fn write(&mut self, _: &[u8]) {}
        }

        let rows = [false, true].map(|second| Row {
            shape: 1,
            version: 1,
            fields: vec![Value::Signed(1), Value::Boolean(second)],
        });
        let key = |index: usize| Key {
            slots: &[0, 1],
            fields: &rows[index].fields,
        };
        let mut keys = HashMap::with_hasher(BuildHasherDefault::<SameHash>::default());
        assert!(remember_key(&mut keys, &[], key(0)));
        assert!(remember_key(&mut keys, &rows[..1], key(1)));
        assert!(!remember_key(&mut keys, &rows, key(1)));
    }
}
