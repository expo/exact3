//! Bit-exact canonical state encoding for [`crate::Runner`] (LLP 1196 D1a).
//!
//! Linked only when called by the verifier; unused apps link none of it (LLP 1172 P9).
use exact_plan::Value;
use std::collections::BTreeMap;

/// Options controlling [`crate::Runner::canonical`] and W1 seeded-fault mutations.
#[derive(Clone, Copy, Debug, Default)]
pub struct CanonicalRunnerOptions {
    /// W1 seed: omit the first non-router slot to prove the falsification backstop fires.
    pub omit_first_slot_seed: bool,
    /// W1 seed: omit cached resource answers to verify hidden-cache detection.
    pub omit_cached_resources_seed: bool,
    /// W1 seed: include raw monotonic `Kernel.epoch` so toggle cycles fail to merge.
    pub include_raw_epoch_seed: bool,
    /// W1 seed: simulate a quadratic rescan over slots/nodes for W10 work-law checks.
    pub quadratic_rescan_seed: bool,
    /// W1 seed: mark an opaque surface reached so the verifier downgrades to `Tested`.
    pub force_opaque_seed: bool,
}

/// Bit-exact structural projection of [`crate::Runner`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalRunner {
    /// Canonical byte payload encoding every included runner & kernel field.
    pub bytes: Vec<u8>,
    /// Unprojected dynamic or foreign surfaces reached by this runner.
    pub opaque: Vec<&'static str>,
    /// Merge-boundary invariants violated by this runner.
    pub boundary_violations: Vec<&'static str>,
    /// Order-preserving visit-id renaming applied to router entries and `NavigationKey`.
    pub visit_map: BTreeMap<u64, u64>,
    /// Order-preserving ticket renaming applied across pending/retired request structures.
    pub ticket_map: BTreeMap<u64, u64>,
    /// Counted state items visited (for W10 work laws).
    pub work_items: usize,
    /// Counted payload bytes written (for W10 work laws).
    pub work_bytes: usize,
}

/// Deterministic, length-prefixed, bit-exact binary encoder matching [`crate::compare::equivalent`].
#[derive(Default)]
pub(crate) struct CanonicalEncoder {
    buf: Vec<u8>,
    pub(crate) items: usize,
}

impl CanonicalEncoder {
    pub(crate) fn new() -> Self {
        Self {
            buf: Vec::with_capacity(512),
            items: 0,
        }
    }

    pub(crate) fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub(crate) fn bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    pub(crate) fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn f64_bits(&mut self, v: f64) {
        self.u64(v.to_bits());
    }

    #[allow(dead_code)]
    pub(crate) fn f32_bits(&mut self, v: f32) {
        self.u32(v.to_bits());
    }

    pub(crate) fn bytes(&mut self, b: &[u8]) {
        self.u64(b.len() as u64);
        self.buf.extend_from_slice(b);
    }

    pub(crate) fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    pub(crate) fn tag(&mut self, name: &[u8]) {
        self.buf.extend_from_slice(name);
    }
}

impl exact_data_seam::store::StoreCanonicalSink for CanonicalEncoder {
    fn tag(&mut self, tag: &[u8]) {
        self.tag(tag);
    }
    fn count_item(&mut self) {
        self.items += 1;
    }
    fn u8(&mut self, value: u8) {
        self.u8(value);
    }
    fn u64(&mut self, value: u64) {
        self.u64(value);
    }
    fn bool(&mut self, value: bool) {
        self.bool(value);
    }
    fn str(&mut self, value: &str) {
        self.str(value);
    }
    fn bytes(&mut self, value: &[u8]) {
        self.bytes(value);
    }
}

impl CanonicalEncoder {
    /// Encode a [`Value`] using exact IEEE 754 bits for numbers (`+0.0` != `-0.0`,
    /// matching [`crate::compare::equivalent`]).
    pub(crate) fn value(&mut self, v: &Value) {
        self.items += 1;
        match v {
            Value::Number(n) => {
                self.u8(0);
                self.f64_bits(*n);
            }
            Value::Bool(b) => {
                self.u8(1);
                self.bool(*b);
            }
            Value::Unit => self.u8(2),
            Value::Option(None) => self.u8(3),
            Value::Option(Some(inner)) => {
                self.u8(4);
                self.value(inner);
            }
            exact_plan::str_value!() => {
                self.u8(5);
                self.str(v.as_str().unwrap_or_default());
            }
            Value::List(items) => {
                self.u8(6);
                self.u64(items.len() as u64);
                for item in items.iter() {
                    self.value(item);
                }
            }
            Value::Record(fields) => {
                self.u8(7);
                self.u64(fields.len() as u64);
                for field in fields.iter() {
                    self.value(field);
                }
            }
        }
    }

    pub(crate) fn opt_value(&mut self, v: Option<&Value>) {
        match v {
            None => self.u8(0),
            Some(v) => {
                self.u8(1);
                self.value(v);
            }
        }
    }

    pub(crate) fn into_bytes(self) -> (Vec<u8>, usize) {
        (self.buf, self.items)
    }
}
