//! A theme's fixed colour entries, read where a text colour names one. Selected as a link,
//! so a product whose plan has no theme links none of it.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use exact_core::{scene_delta::Field, style_ir::StylePropId};
use exact_plan::{Plan, Value};

fn is_hex(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A colour entry's fixed value: the theme row of that name, when its value is a hex
/// literal or a `light-dark(#hex, #hex)` pair, as the current engine's row setter reads
/// the name with the plan's theme bound.
pub fn colour<'p>(p: &'p Plan, name: &str) -> Option<&'p str> {
    let row = p.theme.iter().find(|r| p.str(r.name) == name)?;
    let value = p.str(row.value);
    let literal = is_hex(value)
        || value
            .strip_prefix("light-dark(")
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.split_once(','))
            .is_some_and(|(light, dark)| is_hex(light.trim()) && is_hex(dark.trim()));
    (row.kind == 0 && literal).then_some(value)
}

/// A text colour naming a fixed entry, as the entry's value.
pub fn themed(p: &Plan, field: Field, v: Value) -> Value {
    match (field, v.as_str().and_then(|name| colour(p, name))) {
        (Field::Style(StylePropId::COLOR, _), Some(value)) => Value::str(value),
        _ => v,
    }
}

/// Every rendered row's text colour, resolved as [`themed`] resolves one binding.
pub fn rows(p: &Plan, rows: &mut [exact_core::keyed::tree::Node<Value>]) {
    for row in rows {
        for (field, value) in &mut row.fields {
            if let Some(v) = value.take() {
                *value = Some(themed(p, *field, v));
            }
        }
        self::rows(p, &mut row.children);
    }
}
