//! Compatibility depends on declarations, excluding prose at every depth.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write;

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

pub fn emit_digests(w: &mut String, value: Value, format_version: u32) {
    let base = base_digest(value.clone());
    let extended = extended_digest(value.clone());
    let components = components_digest(value.clone());
    let vnext = vnext_digest(value.clone());
    let vnext_components = digest(value);
    let _ = writeln!(w, "/// Compatibility digest of the base plan format.");
    let _ = writeln!(w, "pub const FORMAT_DIGEST: u64 = {base:#018x};");
    let _ = writeln!(
        w,
        "/// Compatibility digest including the optional list-maxima extension."
    );
    let _ = writeln!(
        w,
        "pub const EXTENDED_FORMAT_DIGEST: u64 = {extended:#018x};"
    );
    let _ = writeln!(
        w,
        "/// Compatibility digest including the compiled-component extension."
    );
    let _ = writeln!(
        w,
        "pub const COMPONENTS_FORMAT_DIGEST: u64 = {components:#018x};"
    );
    let _ = writeln!(
        w,
        "/// Compatibility digest including vNext opcodes/stdlib (`LLP 1217.000`)."
    );
    let _ = writeln!(w, "pub const VNEXT_FORMAT_DIGEST: u64 = {vnext:#018x};");
    let _ = writeln!(
        w,
        "/// Compatibility digest including both compiled-component and vNext extensions."
    );
    let _ = writeln!(
        w,
        "pub const VNEXT_COMPONENTS_FORMAT_DIGEST: u64 = {vnext_components:#018x};"
    );
    let _ = writeln!(w, "/// The format version the digest was computed under.");
    let _ = writeln!(w, "pub const FORMAT_VERSION: u32 = {format_version};");
    let _ = writeln!(w);
}
