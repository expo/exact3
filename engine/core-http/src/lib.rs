//! Descriptor-driven HTTP source ingestion. The byte iterator may cross network
//! chunk boundaries even inside UTF-8, an escape or a number.
#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
mod json;
mod matching;
use alloc::{vec, vec::Vec};
use exact_core::{
    keyed::{KeyedCollection, KeyedEdit, KeyedReceipt, Scalar},
    CoreFault,
};
use json::Json;

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Default, Debug)]
pub struct IngestionCounters {
    pub bytes: u64,
    pub fields: u64,
    pub old_rows: u64,
    pub order_steps: u64,
    pub key_operations: u64,
    pub comparisons: u64,
    pub fallback_entries: u64,
}
#[cfg(not(debug_assertions))]
#[derive(Clone, Copy, Default, Debug)]
pub struct IngestionCounters;

impl IngestionCounters {
    /// Protocol operations used by the portable structural calibration.
    pub fn operations(self) -> u64 {
        #[cfg(debug_assertions)]
        {
            self.bytes
                + self.fields
                + self.old_rows
                + self.comparisons
                + self.fallback_entries
                + self.order_steps
                + self.key_operations
        }
        #[cfg(not(debug_assertions))]
        {
            0
        }
    }
}
pub struct StreamingJsonDecoder<'a> {
    /// JSON names in descriptor order. Binary field ids remain independent of spelling.
    names: &'a [&'a str],
    fallback_budget: usize,
}
type Sink<'s> = dyn FnMut(KeyedEdit) -> Result<(), CoreFault> + 's;
impl<'a> StreamingJsonDecoder<'a> {
    /// The budget limits fallback entries and contributes to the per-token byte
    /// ceiling. The latter also allows descriptor-sized strings and ordinary integers.
    pub fn new(names: &'a [&'a str], fallback_budget: usize) -> Self {
        Self {
            names,
            fallback_budget,
        }
    }
    /// The request captures its source base at issue. Validate the capability
    /// before consuming bytes and the source version before matching any row.
    pub fn deliver(
        &self,
        session: &mut exact_core::CoreSession,
        cap: exact_core::door::CapabilityRecord,
        base: exact_core::keyed::ReceiptBase,
        body: &[u8],
    ) -> Result<IngestionCounters, exact_core::CoreVerdict> {
        use exact_core::door::{CapabilityClass, Completion};
        session.deliver(
            cap,
            Completion {
                class: CapabilityClass::Resource,
                seq: None,
            },
            |turn| {
                let old = turn
                    .collection(base.parent)
                    .filter(|c| c.base() == base)
                    .ok_or(CoreFault::StaleBase)?;
                let (receipt, counts) = self.decode(body, old)?;
                turn.apply_keyed(receipt)?;
                Ok(counts)
            },
        )
    }
    pub fn decode(
        &self,
        body: &[u8],
        old: &KeyedCollection,
    ) -> Result<(KeyedReceipt, IngestionCounters), CoreFault> {
        Self::collect(old, |sink| self.ingest_body(body, old, sink))
    }
    pub fn decode_stream(
        &self,
        bytes: impl Iterator<Item = u8>,
        old: &KeyedCollection,
    ) -> Result<(KeyedReceipt, IngestionCounters), CoreFault> {
        Self::collect(old, |sink| self.ingest(bytes, old, sink))
    }
    fn collect(
        old: &KeyedCollection,
        parse: impl FnOnce(&mut Sink<'_>) -> Result<IngestionCounters, CoreFault>,
    ) -> Result<(KeyedReceipt, IngestionCounters), CoreFault> {
        let mut edits = Vec::new();
        let counts = parse(&mut |edit| {
            edits.try_reserve(1)?;
            edits.push(edit);
            Ok(())
        })?;
        Ok((
            KeyedReceipt {
                base: old.base(),
                edits,
            },
            counts,
        ))
    }
    pub fn ingest_body(
        &self,
        body: &[u8],
        old: &KeyedCollection,
        sink: &mut Sink<'_>,
    ) -> Result<IngestionCounters, CoreFault> {
        self.ingest(body.iter().copied(), old, sink)
    }
    /// The sink receives tentative edits. Only a successful end of input seals a receipt.
    pub fn ingest(
        &self,
        bytes: impl Iterator<Item = u8>,
        old: &KeyedCollection,
        sink: impl FnMut(KeyedEdit) -> Result<(), CoreFault>,
    ) -> Result<IngestionCounters, CoreFault> {
        let (mut json, name_limit) = self.tokenizer(bytes, old)?;
        self.read_rows(&mut json, name_limit, old, sink)
    }

    fn tokenizer<I: Iterator<Item = u8>>(
        &self,
        bytes: I,
        old: &KeyedCollection,
    ) -> Result<(Json<I>, usize), CoreFault> {
        let schema = old.schema();
        if self.names.len() != schema.desc.fields.len()
            || self
                .names
                .iter()
                .enumerate()
                .any(|(i, n)| self.names[..i].contains(n))
        {
            return Err(CoreFault::InvalidPlan);
        }
        let name_limit = self.names.iter().map(|name| name.len()).max().unwrap_or(0);
        let string_limit = schema
            .desc
            .fields
            .iter()
            .filter(|field| field.wire_kind == exact_core::codec::WireKind::Utf8)
            .map(|field| field.max_len as usize)
            .max()
            .unwrap_or(0);
        // A decoded byte can take six input bytes when written as a Unicode escape.
        let token_limit = name_limit
            .max(string_limit)
            .saturating_mul(6)
            .saturating_add(2);
        let token_limit = token_limit.max(64).max(self.fallback_budget);
        Ok((Json::new(bytes, token_limit), name_limit))
    }

    fn read_rows(
        &self,
        json: &mut Json<impl Iterator<Item = u8>>,
        name_limit: usize,
        old: &KeyedCollection,
        mut sink: impl FnMut(KeyedEdit) -> Result<(), CoreFault>,
    ) -> Result<IngestionCounters, CoreFault> {
        let schema = old.schema();
        #[cfg(debug_assertions)]
        let steps = old.order().counters().tree_steps;
        #[cfg(debug_assertions)]
        let keys = old.key_operations();
        let mut m = matching::Matcher::new(old, self.fallback_budget);
        let mut inserts = Vec::new();
        let mut at = 0u32;
        json.expect(b'[')?;
        if !json.take(b']') {
            loop {
                json.expect(b'{')?;
                let mut fields = vec![None; self.names.len()];
                if !json.take(b'}') {
                    loop {
                        let field = json.name(self.names, name_limit)?;
                        json.expect(b':')?;
                        if let Some(i) = field {
                            let desc = &schema.desc.fields[i];
                            let value = json.value(desc.wire_kind, desc.max_len)?;
                            if value.with_bytes(|b| b.len() > desc.max_len as usize)
                                || fields[i].replace(value).is_some()
                            {
                                return Err(CoreFault::MalformedRecord);
                            }
                            #[cfg(debug_assertions)]
                            {
                                m.counts.fields += 1;
                            }
                        } else {
                            json.skip(0)?
                        }
                        if json.take(b'}') {
                            break;
                        }
                        json.expect(b',')?;
                    }
                }
                let fields = fields
                    .into_iter()
                    .collect::<Option<Vec<Scalar>>>()
                    .ok_or(CoreFault::MalformedRecord)?;
                if let Some(id) = m.resolve(&fields[schema.key_field], &mut sink)? {
                    let row = old.row(id).ok_or(CoreFault::StaleBase)?;
                    #[cfg(debug_assertions)]
                    {
                        m.counts.old_rows += 1;
                    }
                    let equal = row.fields().iter().zip(&fields).all(|(a, b)| {
                        #[cfg(debug_assertions)]
                        {
                            m.counts.comparisons += 1;
                        }
                        a == b
                    });
                    if !equal {
                        sink(KeyedEdit::Update { id, fields })?
                    }
                } else {
                    inserts.try_reserve(1)?;
                    inserts.push(KeyedEdit::Insert { at, fields })
                }
                at = at.checked_add(1).ok_or(CoreFault::IntegerOverflow)?;
                if json.take(b']') {
                    break;
                }
                json.expect(b',')?;
            }
        }
        json.space();
        if json.peek().is_some() {
            return Err(CoreFault::MalformedRecord);
        }
        let counts = m.finish(&mut sink)?;
        for edit in inserts {
            sink(edit)?
        }
        #[cfg(debug_assertions)]
        let counts = IngestionCounters {
            order_steps: old.order().counters().tree_steps - steps,
            key_operations: counts.key_operations + (old.key_operations() - keys),
            bytes: json.bytes,
            ..counts
        };
        Ok(counts)
    }
}

#[cfg(test)]
#[path = "../tests/token_capacity/check.rs"]
mod tests;
