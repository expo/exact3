//! A theme's fixed single-tuple entries (`Color`, `Length`, `Number`, `BoxShadow`, `Type`,
//! `Family`), read where a style row names one (`LLP 1217.003` S3). Selected as a link, so a
//! product whose plan has no theme links none of it.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use exact_core::{scene_delta::Field, style_ir::StylePropId};
use exact_plan::{Plan, ThemeRow, Value};

fn is_hex(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_contextual_text(s: &str) -> bool {
    let lower = s.trim();
    lower.is_empty()
        || lower.contains("-exact-")
        || lower.contains("color(--")
        || lower.contains("COLOR(--")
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

/// Any single-tuple fixed theme entry of `kind` (`0`=Color, `1`=Length, `2`=Number,
/// `3`=BoxShadow, `5`=Type, `6`=Family). `4` (TextShadow) remains outside core admission.
pub fn value<'p>(p: &'p Plan, name: &str, kind: u8) -> Option<&'p str> {
    if kind == 0 {
        return colour(p, name);
    }
    let row = p.theme.iter().find(|r| p.str(r.name) == name)?;
    if row.kind != kind || row.slices.len != 0 || !p.str(row.role).is_empty() {
        return None;
    }
    let val = p.str(row.value);
    let ok = match kind {
        1 | 3 | 5 | 6 => !is_contextual_text(val),
        2 => val.trim().parse::<f64>().is_ok_and(f64::is_finite),
        _ => false,
    };
    ok.then_some(val)
}

/// Whether `row` is a fixed single-tuple entry admitted by `engine/core` (`LLP 1217.003` S3).
pub fn admits_row(p: &Plan, r: &ThemeRow) -> bool {
    r.slices.len == 0 && p.str(r.role).is_empty() && value(p, p.str(r.name), r.kind).is_some()
}

/// Resolve a fixed single-tuple theme token for a core `StylePropId`.
pub fn for_prop<'p>(p: &'p Plan, prop: StylePropId, name: &str) -> Option<&'p str> {
    use StylePropId as P;
    let kind = match prop {
        P::COLOR => 0,
        P::FONT_FAMILY => 6,
        P::SHRINK | P::FLEX_GROW | P::OPACITY | P::WEIGHT => 2,
        P::LINE_HEIGHT => {
            return value(p, name, 2).or_else(|| value(p, name, 1));
        }
        p if p.font_relative_length()
            || p.border_width_side().is_some()
            || p == P::FONT_SIZE
            || p == P::PADDING
            || p == P::GAP
            || p == P::BORDER =>
        {
            1
        }
        _ => return None,
    };
    value(p, name, kind)
}

/// A style binding naming a fixed entry, as the entry's value.
pub fn themed(p: &Plan, field: Field, v: Value) -> Value {
    match (
        field,
        v.as_str().and_then(|name| match field {
            Field::Style(prop, _) => for_prop(p, prop, name),
            _ => None,
        }),
    ) {
        (Field::Style(..), Some(resolved)) => Value::str(resolved),
        _ => v,
    }
}

/// Every rendered row's themed style bindings, resolved as [`themed`] resolves one binding.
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
