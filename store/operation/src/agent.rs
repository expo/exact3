//! Static footprints, streaming dry-run receipts, affordance probing, and delegation gating
//! over closed declared operations (LLP 1213.000).

use crate::form::{Form, Instruction, MAX_READS, MAX_SETS};
use crate::sha256::Sha256;
use crate::{evaluate_observed, Evaluation, Held, Reads, Value, Verdict};

const FORM_DOMAIN: &[u8] = b"exact3.op.form.v1\0";
const RECEIPT_DOMAIN: &[u8] = b"exact3.op.receipt.v1\0";
const RECEIPT_NONCE_DOMAIN: &[u8] = b"exact3.op.receipt.nonce.v1\0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectClass {
    ReadOnly,
    Mutating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Footprint {
    pub effect: EffectClass,
    pub form_digest: [u8; 32],
    pub params: u8,
    pub codes: u8,
    pub key_reads: u8,
    pub set_count: u8,
    pub total_set_fields: u8,
    read_collections: [u16; MAX_READS],
    read_collection_count: usize,
    write_collections: [u16; MAX_SETS],
    write_collection_count: usize,
}

impl Footprint {
    pub fn read_collections(&self) -> &[u16] {
        &self.read_collections[..self.read_collection_count]
    }

    pub fn write_collections(&self) -> &[u16] {
        &self.write_collections[..self.write_collection_count]
    }
}

fn insert_sorted<const N: usize>(buf: &mut [u16; N], len: &mut usize, value: u16) {
    let mut pos = 0;
    while pos < *len {
        if buf[pos] == value {
            return;
        }
        if buf[pos] > value {
            break;
        }
        pos += 1;
    }
    if *len >= N {
        return;
    }
    let mut i = *len;
    while i > pos {
        buf[i] = buf[i - 1];
        i -= 1;
    }
    buf[pos] = value;
    *len += 1;
}

impl Form<'_> {
    /// Static effect classification, deduplicated collections, and canonical digest (LLP 1213.000 D1).
    pub fn footprint(&self) -> Footprint {
        let mut read_collections = [0u16; MAX_READS];
        let mut read_collection_count = 0;
        let mut write_collections = [0u16; MAX_SETS];
        let mut write_collection_count = 0;
        let mut key_reads = 0u8;
        let mut set_count = 0u8;
        let mut total_set_fields = 0u8;

        for instruction in self.instructions() {
            match instruction {
                Instruction::Key { collection, .. } => {
                    key_reads = key_reads.saturating_add(1);
                    insert_sorted(
                        &mut read_collections,
                        &mut read_collection_count,
                        collection,
                    );
                }
                Instruction::Set {
                    collection, fields, ..
                } => {
                    set_count = set_count.saturating_add(1);
                    total_set_fields = total_set_fields.saturating_add(fields.len() as u8);
                    insert_sorted(
                        &mut write_collections,
                        &mut write_collection_count,
                        collection,
                    );
                }
                _ => {}
            }
        }

        let mut hasher = Sha256::new();
        hasher.update(FORM_DOMAIN);
        hasher.update_bytes(self.bytes());

        Footprint {
            effect: if set_count == 0 {
                EffectClass::ReadOnly
            } else {
                EffectClass::Mutating
            },
            form_digest: hasher.finalize(),
            params: self.params().count() as u8,
            codes: self.codes(),
            key_reads,
            set_count,
            total_set_fields,
            read_collections,
            read_collection_count,
            write_collections,
            write_collection_count,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommitReceipt(pub [u8; 32]);

impl CommitReceipt {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> [u8; 64] {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = [0u8; 64];
        for (i, &byte) in self.0.iter().enumerate() {
            out[i * 2] = HEX[(byte >> 4) as usize];
            out[i * 2 + 1] = HEX[(byte & 0x0f) as usize];
        }
        out
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let bytes = hex.as_bytes();
        if bytes.len() != 64 {
            return None;
        }
        let nibble = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        };
        let mut out = [0u8; 32];
        for (i, dst) in out.iter_mut().enumerate() {
            let hi = nibble(bytes[i * 2])?;
            let lo = nibble(bytes[i * 2 + 1])?;
            *dst = (hi << 4) | lo;
        }
        Some(Self(out))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DryRun {
    pub verdict: Verdict,
    pub effect: EffectClass,
    pub changed_rows: usize,
    pub changed_fields: usize,
    pub receipt: CommitReceipt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptCheck {
    Valid(DryRun),
    Drifted {
        actual_verdict: Verdict,
        actual_changed_rows: usize,
        actual_changed_fields: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectCeiling {
    /// Only operations with `EffectClass::ReadOnly` may proceed.
    ReadOnlyOnly,
    /// `ReadOnly` operations proceed freely; `Mutating` operations require a verified `CommitReceipt`.
    RequireReceiptForWrites,
    /// `Mutating` operations may proceed without a prior receipt, subject to collection and budget caps.
    AllowBoundedWrites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DelegationPolicy<'a> {
    pub ceiling: EffectCeiling,
    /// When `Some`, every collection read or written by the operation must appear in this slice.
    pub allowed_collections: Option<&'a [u16]>,
    pub max_changed_rows: usize,
    pub max_changed_fields: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationDenial {
    WriteNotPermitted,
    ReceiptRequired,
    ReceiptDrifted {
        actual_verdict: Verdict,
        actual_changed_rows: usize,
        actual_changed_fields: usize,
    },
    CollectionNotAllowed {
        collection: u16,
    },
    RowBudgetExceeded {
        changed_rows: usize,
        limit: usize,
    },
    FieldBudgetExceeded {
        changed_fields: usize,
        limit: usize,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub id: u32,
    pub form: &'a Form<'a>,
    pub arguments: &'a [Value<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affordance {
    Ready {
        effect: EffectClass,
        changes: bool,
        changed_rows: usize,
        changed_fields: usize,
        receipt: CommitReceipt,
    },
    Denied(DelegationDenial),
    Refused {
        code: u8,
    },
    NotHeld,
    InvalidArguments,
    StoredMismatch {
        slot: u8,
        field: u32,
    },
    Fault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeEntry {
    pub id: u32,
    pub affordance: Affordance,
}

pub(crate) fn hash_value(hasher: &mut Sha256, value: Value<'_>) {
    match value {
        Value::Text(text) => {
            hasher.update_u8(1);
            hasher.update_bytes(text.as_bytes());
        }
        Value::Int(int) => {
            hasher.update_u8(2);
            hasher.update_i64(int);
        }
        Value::Bool(flag) => {
            hasher.update_u8(3);
            hasher.update_u8(u8::from(flag));
        }
    }
}

pub(crate) fn hash_key_read<Row>(
    hasher: &mut Sha256,
    collection: u16,
    key: &[Value<'_>],
    found: Held<Option<Row>>,
) {
    hasher.update_u8(0x01);
    hasher.update_u16(collection);
    hasher.update_u8(key.len() as u8);
    for &term in key {
        hash_value(hasher, term);
    }
    let presence = match found {
        Held::NotHeld => 0,
        Held::Yes(None) => 1,
        Held::Yes(Some(_)) => 2,
    };
    hasher.update_u8(presence);
}

pub(crate) fn hash_field_read(hasher: &mut Sha256, slot: u8, field: u32, value: Option<Value<'_>>) {
    hasher.update_u8(0x02);
    hasher.update_u8(slot);
    hasher.update_u32(field);
    match value {
        None => hasher.update_u8(0),
        Some(v) => hash_value(hasher, v),
    }
}

pub(crate) fn hash_set_precheck(
    hasher: &mut Sha256,
    collection: u16,
    slot: u8,
    field: u32,
    old: Option<Value<'_>>,
) {
    hasher.update_u8(0x03);
    hasher.update_u16(collection);
    hasher.update_u8(slot);
    hasher.update_u32(field);
    match old {
        None => hasher.update_u8(0),
        Some(v) => hash_value(hasher, v),
    }
}

fn hash_verdict(hasher: &mut Sha256, verdict: Verdict) {
    hasher.update_u8(0x04);
    match verdict {
        Verdict::Changed => hasher.update_u8(0),
        Verdict::Unchanged => hasher.update_u8(1),
        Verdict::Refused(code) => {
            hasher.update_u8(2);
            hasher.update_u8(code);
        }
        Verdict::NotHeld => hasher.update_u8(3),
        Verdict::Arguments => hasher.update_u8(4),
        Verdict::Stored { slot, field } => {
            hasher.update_u8(5);
            hasher.update_u8(slot);
            hasher.update_u32(field);
        }
        Verdict::Fault => hasher.update_u8(6),
    }
}

fn check_allowed_collections(
    footprint: &Footprint,
    policy: &DelegationPolicy<'_>,
) -> Result<(), DelegationDenial> {
    let Some(allowed) = policy.allowed_collections else {
        return Ok(());
    };
    for &collection in footprint
        .read_collections()
        .iter()
        .chain(footprint.write_collections().iter())
    {
        if !allowed.contains(&collection) {
            return Err(DelegationDenial::CollectionNotAllowed { collection });
        }
    }
    Ok(())
}

/// Evaluate an operation without mutating storage and compute its streaming SHA-256 `CommitReceipt`
/// (LLP 1213.000 D2).
pub fn dry_run<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<DryRun, R::Error> {
    dry_run_with_nonce(form, arguments, reads, None, out)
}

/// Evaluate an operation without mutating storage and compute a streaming SHA-256 `CommitReceipt`,
/// optionally binding a 64-bit monotonic snapshot nonce for O(1) unbounded A-B-A replay protection
/// (LLP 1216.000 D1).
pub fn dry_run_with_nonce<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    snapshot_nonce: Option<u64>,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<DryRun, R::Error> {
    let effect = form.footprint().effect;
    let mut hasher = Sha256::new();
    match snapshot_nonce {
        None => hasher.update(RECEIPT_DOMAIN),
        Some(nonce) => {
            hasher.update(RECEIPT_NONCE_DOMAIN);
            hasher.update(&nonce.to_le_bytes());
        }
    }
    hasher.update_bytes(form.bytes());
    hasher.update_u32(arguments.len() as u32);
    for &arg in arguments {
        hash_value(&mut hasher, arg);
    }

    let verdict = evaluate_observed(form, arguments, reads, out, Some(&mut hasher))?;
    hash_verdict(&mut hasher, verdict);

    let mut changed_rows = 0usize;
    let mut changed_fields = 0usize;
    for change in out.changes() {
        changed_rows += 1;
        changed_fields += change.fields().count();
    }

    hasher.update_u8(0x05);
    hasher.update_u32(changed_rows as u32);
    for change in out.changes() {
        hasher.update_u16(change.collection);
        hasher.update_u8(change.key.len() as u8);
        for &term in change.key {
            hash_value(&mut hasher, term);
        }
        let field_count = change.fields().count() as u32;
        hasher.update_u32(field_count);
        for (field, value) in change.fields() {
            hasher.update_u32(field);
            hash_value(&mut hasher, value);
        }
    }

    Ok(DryRun {
        verdict,
        effect,
        changed_rows,
        changed_fields,
        receipt: CommitReceipt(hasher.finalize()),
    })
}

/// Enforce `policy.allowed_collections` statically before running `dry_run` (LLP 1213.000 D4).
pub fn dry_run_authorized<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    policy: &DelegationPolicy<'_>,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<Result<DryRun, DelegationDenial>, R::Error> {
    dry_run_authorized_with_nonce(form, arguments, reads, policy, None, out)
}

/// Enforce `policy.allowed_collections` statically before running `dry_run_with_nonce`
/// (LLP 1216.000 D1).
pub fn dry_run_authorized_with_nonce<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    policy: &DelegationPolicy<'_>,
    snapshot_nonce: Option<u64>,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<Result<DryRun, DelegationDenial>, R::Error> {
    let footprint = form.footprint();
    if let Err(denial) = check_allowed_collections(&footprint, policy) {
        out.reset();
        return Ok(Err(denial));
    }
    dry_run_with_nonce(form, arguments, reads, snapshot_nonce, out).map(Ok)
}

/// Re-evaluate against the live snapshot and fail closed on any TOCTOU receipt drift
/// (LLP 1213.000 D2).
pub fn verify_receipt<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    expected: CommitReceipt,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<ReceiptCheck, R::Error> {
    verify_receipt_with_nonce(form, arguments, reads, expected, None, out)
}

/// Re-evaluate against the live snapshot and optional monotonic nonce, failing closed and clearing
/// proposed changes on any drift or nonce mismatch (LLP 1216.000 D1).
pub fn verify_receipt_with_nonce<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    expected: CommitReceipt,
    snapshot_nonce: Option<u64>,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<ReceiptCheck, R::Error> {
    let actual = dry_run_with_nonce(form, arguments, reads, snapshot_nonce, out)?;
    if actual.receipt == expected {
        Ok(ReceiptCheck::Valid(actual))
    } else {
        out.clear_changes();
        Ok(ReceiptCheck::Drifted {
            actual_verdict: actual.verdict,
            actual_changed_rows: actual.changed_rows,
            actual_changed_fields: actual.changed_fields,
        })
    }
}

/// Probe a catalog of candidate operations against an immutable snapshot without mutating storage
/// (LLP 1213.000 D3).
pub fn probe_affordances<'a, R: Reads<'a>>(
    candidates: &[Candidate<'a>],
    reads: &R,
    policy: Option<&DelegationPolicy<'_>>,
    eval: &mut Evaluation<'a, R::Row>,
    out: &mut [ProbeEntry],
) -> Result<usize, R::Error> {
    probe_affordances_with_nonce(candidates, reads, policy, None, eval, out)
}

/// Probe a catalog of candidate operations with an optional snapshot nonce bound into each ready
/// receipt (LLP 1216.000 D1).
pub fn probe_affordances_with_nonce<'a, R: Reads<'a>>(
    candidates: &[Candidate<'a>],
    reads: &R,
    policy: Option<&DelegationPolicy<'_>>,
    snapshot_nonce: Option<u64>,
    eval: &mut Evaluation<'a, R::Row>,
    out: &mut [ProbeEntry],
) -> Result<usize, R::Error> {
    let count = candidates.len().min(out.len());
    for i in 0..count {
        let candidate = candidates[i];
        let footprint = candidate.form.footprint();
        if let Some(policy) = policy {
            if let Err(denial) = check_allowed_collections(&footprint, policy) {
                eval.reset();
                out[i] = ProbeEntry {
                    id: candidate.id,
                    affordance: Affordance::Denied(denial),
                };
                continue;
            }
        }
        let dry = dry_run_with_nonce(
            candidate.form,
            candidate.arguments,
            reads,
            snapshot_nonce,
            eval,
        )?;
        let affordance = match dry.verdict {
            Verdict::Changed => Affordance::Ready {
                effect: dry.effect,
                changes: true,
                changed_rows: dry.changed_rows,
                changed_fields: dry.changed_fields,
                receipt: dry.receipt,
            },
            Verdict::Unchanged => Affordance::Ready {
                effect: dry.effect,
                changes: false,
                changed_rows: 0,
                changed_fields: 0,
                receipt: dry.receipt,
            },
            Verdict::Refused(code) => Affordance::Refused { code },
            Verdict::NotHeld => Affordance::NotHeld,
            Verdict::Arguments => Affordance::InvalidArguments,
            Verdict::Stored { slot, field } => Affordance::StoredMismatch { slot, field },
            Verdict::Fault => Affordance::Fault,
        };
        out[i] = ProbeEntry {
            id: candidate.id,
            affordance,
        };
    }
    Ok(count)
}

/// Enforce `DelegationPolicy` and optional `CommitReceipt` verification fail-closed before commit
/// (LLP 1213.000 D4).
pub fn authorize_and_evaluate<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    policy: &DelegationPolicy<'_>,
    approval_receipt: Option<CommitReceipt>,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<Result<DryRun, DelegationDenial>, R::Error> {
    authorize_and_evaluate_with_nonce(form, arguments, reads, policy, approval_receipt, None, out)
}

/// Enforce `DelegationPolicy` and optional nonce-bound `CommitReceipt` verification fail-closed
/// before commit (LLP 1216.000 D1).
pub fn authorize_and_evaluate_with_nonce<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    policy: &DelegationPolicy<'_>,
    approval_receipt: Option<CommitReceipt>,
    snapshot_nonce: Option<u64>,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<Result<DryRun, DelegationDenial>, R::Error> {
    let footprint = form.footprint();
    if let Err(denial) = check_allowed_collections(&footprint, policy) {
        out.reset();
        return Ok(Err(denial));
    }
    if footprint.effect == EffectClass::Mutating {
        match policy.ceiling {
            EffectCeiling::ReadOnlyOnly => {
                out.reset();
                return Ok(Err(DelegationDenial::WriteNotPermitted));
            }
            EffectCeiling::RequireReceiptForWrites if approval_receipt.is_none() => {
                out.reset();
                return Ok(Err(DelegationDenial::ReceiptRequired));
            }
            EffectCeiling::RequireReceiptForWrites | EffectCeiling::AllowBoundedWrites => {}
        }
    }

    let dry = dry_run_with_nonce(form, arguments, reads, snapshot_nonce, out)?;
    if let Some(expected) = approval_receipt {
        if dry.receipt != expected {
            out.clear_changes();
            return Ok(Err(DelegationDenial::ReceiptDrifted {
                actual_verdict: dry.verdict,
                actual_changed_rows: dry.changed_rows,
                actual_changed_fields: dry.changed_fields,
            }));
        }
    }
    if dry.changed_rows > policy.max_changed_rows {
        out.clear_changes();
        return Ok(Err(DelegationDenial::RowBudgetExceeded {
            changed_rows: dry.changed_rows,
            limit: policy.max_changed_rows,
        }));
    }
    if dry.changed_fields > policy.max_changed_fields {
        out.clear_changes();
        return Ok(Err(DelegationDenial::FieldBudgetExceeded {
            changed_fields: dry.changed_fields,
            limit: policy.max_changed_fields,
        }));
    }
    Ok(Ok(dry))
}
