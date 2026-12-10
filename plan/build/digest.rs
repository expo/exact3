//! Compatibility depends on declarations, excluding prose at every depth (`LLP 1248` D4).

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
#[allow(dead_code)]
pub fn digest(mut value: Value) -> u64 {
    strip_prose(&mut value);
    let canonical = serde_json::to_vec(&value).expect("format declarations serialize");
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.FORMAT.SHA256.V1\0");
    h.update(canonical);
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}

/// Single Format-7 core ABI digest (`LLP 1248` D4): hashes format version, header,
/// enums, opcodes, stdlib, and strictly core tables (`format_extension != true`) so
/// additive optional tables negotiate independently via `EXT_FEATURES`.
#[allow(dead_code)]
pub fn core_abi_digest(mut value: Value) -> u64 {
    strip_prose(&mut value);
    if let Some(tables) = value["tables"].as_array_mut() {
        tables.retain(|table| table["format_extension"] != true);
    }
    let canonical = serde_json::to_vec(&value).expect("core ABI declarations serialize");
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.FORMAT.CORE_ABI.SHA256.V1\0");
    h.update(canonical);
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}

/// Per-table schema digest for optional-table negotiation in `EXT_FEATURES` (`LLP 1248` D4).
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
