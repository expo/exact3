//! What the CLI's tests share: a temporary directory per case, and a check
//! of a JSON value against the subset of JSON Schema the table's schemas use.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

/// A record of one document, which governs `src/`, with one property that
/// holds and one that fails.
pub const GOVERNED_DOC: &str = "# LLP 1177: exact3\n\n**Type:** RFC\n**Status:** Draft\n\
    **Governs:** `src/`\n\n## Properties\n\n| Id | Statement | Check | Status |\n|---|---|---|---|\n\
    | `1177/library` | The library is documented. | `cargo test -p exact-cli` | holds |\n\
    | `1177/tools` | The tools are documented. | `cargo test -p exact-cli` | fails |\n\n## Summary\n";

/// A fresh directory under the target directory, removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(files: &[(&str, &[u8])]) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "exact-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, bytes) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Checks `value` against `schema`, whose `$ref`s point into `root`.
/// Supports type, enum, const, properties, required, additionalProperties,
/// items, anyOf, oneOf, minimum, maximum and local `$ref`; any other keyword is a
/// failure, so a schema cannot claim what this does not check.
pub fn check(root: &Value, schema: &Value, value: &Value, at: &str, errors: &mut Vec<String>) {
    let Some(schema) = schema.as_object() else {
        errors.push(format!("{at}: the schema is not an object"));
        return;
    };
    for (key, rule) in schema {
        match key.as_str() {
            "$schema" | "title" | "description" | "$defs" => {}
            "$ref" => {
                let pointer = rule.as_str().unwrap_or("").trim_start_matches('#');
                match root.pointer(pointer) {
                    Some(target) => check(root, target, value, at, errors),
                    None => errors.push(format!("{at}: $ref {rule} resolves to nothing")),
                }
            }
            "type" => {
                let types: Vec<&str> = match rule {
                    Value::String(t) => vec![t],
                    Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
                    _ => vec![],
                };
                if !types.iter().any(|t| is_type(value, t)) {
                    errors.push(format!("{at}: {value} is not {}", types.join(" or ")));
                }
            }
            "enum" => {
                if !rule
                    .as_array()
                    .is_some_and(|options| options.contains(value))
                {
                    errors.push(format!("{at}: {value} is not one of {rule}"));
                }
            }
            "const" => {
                if rule != value {
                    errors.push(format!("{at}: {value} is not {rule}"));
                }
            }
            "minimum" => {
                if value
                    .as_f64()
                    .zip(rule.as_f64())
                    .is_some_and(|(v, m)| v < m)
                {
                    errors.push(format!("{at}: {value} is below {rule}"));
                }
            }
            "maximum" => {
                let over = value.as_f64().zip(rule.as_f64());
                if over.is_some_and(|(v, m)| v > m) {
                    errors.push(format!("{at}: {value} is above {rule}"));
                }
            }
            "required" => {
                for name in rule
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if value.as_object().is_some_and(|o| !o.contains_key(name)) {
                        errors.push(format!("{at}: `{name}` is missing"));
                    }
                }
            }
            "properties" => {
                if let (Some(object), Some(props)) = (value.as_object(), rule.as_object()) {
                    for (name, sub) in props {
                        if let Some(v) = object.get(name) {
                            check(root, sub, v, &format!("{at}.{name}"), errors);
                        }
                    }
                }
            }
            "additionalProperties" => {
                let declared = schema.get("properties").and_then(Value::as_object);
                for (name, v) in value.as_object().into_iter().flatten() {
                    if declared.is_some_and(|d| d.contains_key(name)) {
                        continue;
                    }
                    match rule {
                        Value::Bool(false) => {
                            errors.push(format!("{at}: `{name}` is not in the schema"))
                        }
                        Value::Bool(true) => {}
                        sub => check(root, sub, v, &format!("{at}.{name}"), errors),
                    }
                }
            }
            "items" => {
                for (i, v) in value.as_array().into_iter().flatten().enumerate() {
                    check(root, rule, v, &format!("{at}[{i}]"), errors);
                }
            }
            "anyOf" | "oneOf" => {
                let passing = rule
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|sub| {
                        let mut e = Vec::new();
                        check(root, sub, value, at, &mut e);
                        e.is_empty()
                    })
                    .count();
                let ok = if key == "oneOf" {
                    passing == 1
                } else {
                    passing >= 1
                };
                if !ok {
                    errors.push(format!("{at}: {passing} branches of {key} match {value}"));
                }
            }
            other => errors.push(format!(
                "{at}: the checker does not know the keyword `{other}`"
            )),
        }
    }
}

fn is_type(value: &Value, t: &str) -> bool {
    match t {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

/// Every way `value` breaks `schema`.
pub fn validate(schema: &Value, value: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    check(schema, schema, value, "$", &mut errors);
    errors
}

/// Writes `text` to `path` under `EXACT_BLESS=1`; otherwise fails unless the
/// file already holds it.
pub fn generated(path: &Path, text: &str, how: &str) {
    if std::env::var_os("EXACT_BLESS").is_some() {
        std::fs::write(path, text).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        committed == text,
        "{} is not what its table generates; regenerate it with `EXACT_BLESS=1 {how}`",
        path.display()
    );
}
