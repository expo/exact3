//! Compatibility depends on declarations, excluding prose at every depth (`LLP 1229.003` D1.1).

use serde_json::Value;
use sha2::{Digest, Sha256};

fn strip_prose(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|key, _| !key.starts_with('_'));
            for value in fields.values_mut() {
                strip_prose(value);
            }
        }
        Value::Array(values) => values.iter_mut().for_each(strip_prose),
        _ => {}
    }
}

/// Full schema digest over all declared entries (excluding `_`-prefixed prose).
pub fn digest(mut value: Value) -> u64 {
    strip_prose(&mut value);
    let canonical = serde_json::to_vec(&value).expect("format declarations serialize");
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.FORMAT.SHA256.V1\0");
    h.update(canonical);
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}

/// Immutable core Format-7 ABI digest (`LLP 1229.003` D1.1): hashes framing,
/// header, enums, and strictly `"abi": "core"` tables/opcodes/stdlib so
/// additive `"abi": "optional"` tables/opcodes/stdlib never break core readers.
#[allow(dead_code)]
pub fn core_abi_digest(mut value: Value) -> u64 {
    strip_prose(&mut value);
    if let Value::Object(ref mut root) = value {
        for section in ["tables", "opcodes", "stdlib"] {
            if let Some(Value::Array(items)) = root.get_mut(section) {
                items.retain(|item| {
                    item.as_object()
                        .and_then(|o| o.get("abi"))
                        .and_then(Value::as_str)
                        != Some("optional")
                });
            }
        }
    }
    let canonical = serde_json::to_vec(&value).expect("core ABI declarations serialize");
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.FORMAT.CORE_ABI.SHA256.V1\0");
    h.update(canonical);
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}

/// Provisional pre-freeze Format-7 digest derived from [`core_abi_digest`] (`LLP 1229.003` D1.1).
#[allow(dead_code)]
pub fn provisional_v7_digest(core_abi: u64) -> u64 {
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.FORMAT.PROVISIONAL_V7.SHA256.V1\0");
    h.update(core_abi.to_le_bytes());
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}

/// Per-table schema digest for optional-table negotiation in `EXT_FEATURES` (`LLP 1229.003` D1.1).
#[allow(dead_code)]
pub fn table_digest(mut table_value: Value) -> u64 {
    strip_prose(&mut table_value);
    let canonical = serde_json::to_vec(&table_value).expect("table schema serializes");
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.TABLE.SHA256.V1\0");
    h.update(canonical);
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}
