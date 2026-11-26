//! Compatibility depends on declarations, excluding prose at every depth.

use miniserde::json::Value;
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
    let canonical = miniserde::json::to_string(&value);
    let mut h = Sha256::new();
    h.update(b"EXACT.PLAN.FORMAT.SHA256.V1\0");
    h.update(canonical.as_bytes());
    let out = h.finalize();
    u64::from_le_bytes(out[..8].try_into().unwrap())
}

pub fn base_digest(mut value: Value) -> u64 {
    let Value::Object(root) = &mut value else {
        panic!("format root is an object")
    };
    let Some(Value::Array(tables)) = root.get_mut("tables") else {
        panic!("format declares tables")
    };
    tables.retain(|table| !matches!(table, Value::Object(row) if matches!(row.get("format_extension"), Some(Value::Bool(true)))));
    digest(value)
}
