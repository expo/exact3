//! Contract-shaped `IBSL` v1 `TypedSlab` viewport bridge for `store/collection-host` (`LLP 1208` D6).
//!
//! Projects flat collection viewport rows (with wire identity + monotonic row revision) into the
//! canonical `IBSL` v1 `TypedSlab` wire format shared across native `ibex-seam`, Rust WebAssembly
//! (`exact-js-value::slab`), and Web JS (`host/web-js/typed-slab.js`).

use exact_js_value::slab::{
    decode_rows, encode_rows_into_with_meta, RowMeta, SlabLayout, SlabView, StringOffsetUnit,
};
use exact_plan::Value;

/// Deterministic FNV-1a 64-bit hash over a collection row's wire identity bytes.
///
/// Matches `identityKeyHash` in `store/collection-host/view-slab.mjs` so the 24-byte `IBSL` v1
/// row directory carries identical `(key_hash, row_rev, flags)` across Rust and Web JS.
pub fn identity_key_hash(identity: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in identity {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Extract the leading big-endian `u64` row revision from a collection view receipt's wire row body.
///
/// Matches the 8-byte revision prefix parsed by `store/collection-host/view-frame.mjs`.
pub fn body_row_rev(body: &[u8]) -> Result<u64, String> {
    if body.len() < 8 {
        return Err("collection row body is shorter than 8-byte revision prefix".into());
    }
    Ok(u64::from_be_bytes(body[..8].try_into().unwrap()))
}

/// One projected collection viewport row ready to pack into a unified `IBSL` v1 `TypedSlab`.
#[derive(Debug, Clone)]
pub struct ViewportRow<'a> {
    /// Wire identity bytes from the collection receipt.
    pub identity: &'a [u8],
    /// Monotonic per-row revision carried in the `IBSL` v1 directory for O(changed) skip.
    pub row_rev: u64,
    /// Per-row directory flags (`0` when unused).
    pub flags: u32,
    /// Projected flat `Value::Record` matching the compiled `SlabLayout`.
    pub record: Value,
}

/// Decoded collection viewport slab preserving both directory metadata and row records.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedViewportSlab {
    pub slab_id: u64,
    pub metas: Vec<RowMeta>,
    pub rows: Vec<Value>,
}

/// Encode projected collection viewport rows into a canonical `IBSL` v1 `TypedSlab` buffer.
///
/// Use `StringOffsetUnit::Utf16CodeUnits` when targeting Web JS (`TextDecoder` single-call fast
/// path over a Transferable `ArrayBuffer` with zero `COOP`/`COEP`), and
/// `StringOffsetUnit::Utf8Bytes` when targeting native `ibex-seam`.
pub fn encode_viewport_slab(
    layout: &SlabLayout,
    slab_id: u64,
    rows: &[ViewportRow<'_>],
    unit: StringOffsetUnit,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    encode_viewport_slab_into(layout, slab_id, rows, unit, &mut out)?;
    Ok(out)
}

/// Encode projected collection viewport rows into a caller-owned reusable `Vec<u8>` buffer.
pub fn encode_viewport_slab_into(
    layout: &SlabLayout,
    slab_id: u64,
    rows: &[ViewportRow<'_>],
    unit: StringOffsetUnit,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let mut values = Vec::with_capacity(rows.len());
    let mut metas = Vec::with_capacity(rows.len());
    for row in rows {
        values.push(row.record.clone());
        metas.push(RowMeta {
            key_hash: identity_key_hash(row.identity),
            row_rev: row.row_rev,
            flags: row.flags,
        });
    }
    encode_rows_into_with_meta(&values, Some(&metas), slab_id, layout, unit, out)
}

/// Validate and decode a canonical `IBSL` v1 collection viewport slab.
pub fn decode_viewport_slab(
    layout: &SlabLayout,
    bytes: &[u8],
) -> Result<DecodedViewportSlab, String> {
    let view = SlabView::open(bytes, layout)?;
    let slab_id = view.slab_id();
    let mut metas = Vec::with_capacity(view.len());
    for i in 0..view.len() {
        metas.push(view.row_meta(i)?);
    }
    let rows = decode_rows(bytes, layout)?;
    Ok(DecodedViewportSlab {
        slab_id,
        metas,
        rows,
    })
}
