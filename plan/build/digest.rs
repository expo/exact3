//! Compatibility depends on declarations, excluding prose at every depth.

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

pub fn digest(mut value: Value) -> u64 {
    strip_prose(&mut value);
    let canonical = serde_json::to_vec(&value).expect("format declarations serialize");
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.FORMAT.SHA256.V1\0");
    h.update(canonical);
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}

fn strip_vnext(value: &mut Value) {
    for section in ["opcodes", "stdlib", "tables"] {
        if let Some(arr) = value.get_mut(section).and_then(Value::as_array_mut) {
            arr.retain(|item| item.get("vnext_extension").and_then(Value::as_bool) != Some(true));
        }
    }
    if let Some(tables) = value.get_mut("tables").and_then(Value::as_array_mut) {
        for table in tables {
            if let Some(fields) = table.get_mut("fields").and_then(Value::as_array_mut) {
                fields.retain(|f| f.get("vnext_extension").and_then(Value::as_bool) != Some(true));
            }
        }
    }
}

pub fn base_digest(mut value: Value) -> u64 {
    strip_vnext(&mut value);
    value["tables"]
        .as_array_mut()
        .expect("format declares tables")
        .retain(|table| table["format_extension"] != true);
    digest(value)
}

pub fn extended_digest(mut value: Value) -> u64 {
    strip_vnext(&mut value);
    value["tables"]
        .as_array_mut()
        .expect("format declares tables")
        .retain(|table| table["component_extension"] != true);
    digest(value)
}

pub fn components_digest(mut value: Value) -> u64 {
    strip_vnext(&mut value);
    digest(value)
}

pub fn vnext_digest(mut value: Value) -> u64 {
    value["tables"]
        .as_array_mut()
        .expect("format declares tables")
        .retain(|table| table["component_extension"] != true);
    digest(value)
}
