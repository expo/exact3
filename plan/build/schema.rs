//! Apply missing-field defaults before the typed decode. Explicit nulls and
//! wrong types still fail, and the digest uses the original declarations.
use super::Schema;
use miniserde::json::{self, Array, Object, Value};

fn object(value: &mut Value) -> &mut Object {
    let Value::Object(fields) = value else {
        panic!("format declaration must be an object")
    };
    fields
}

pub(super) fn read(mut value: Value) -> Schema {
    let root = object(&mut value);
    root.entry("header".into())
        .or_insert_with(|| Value::Array(Array::new()));
    for table in ["tables", "stdlib"] {
        let Some(Value::Array(rows)) = root.get_mut(table) else {
            panic!("format requires {table} rows")
        };
        for row in rows.iter_mut() {
            let fields = object(row);
            if table == "tables" {
                fields
                    .entry("omit_empty_tail".into())
                    .or_insert(Value::Bool(false));
                fields
                    .entry("format_extension".into())
                    .or_insert(Value::Bool(false));
            } else {
                fields
                    .entry("optional".into())
                    .or_insert_with(|| Value::Array(Array::new()));
                fields.entry("locale".into()).or_insert(Value::Bool(false));
            }
        }
    }
    json::from_str(&json::to_string(&value)).expect("format.json shape")
}
