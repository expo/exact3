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

/// Any theme entry's default value by name (colours, lengths, numbers, font families).
pub fn any_token<'p>(p: &'p Plan, name: &str) -> Option<&'p str> {
    p.theme
        .iter()
        .find(|r| p.str(r.name) == name)
        .map(|r| p.str(r.value))
}

/// Resolve any style field whose value names a theme entry (for contextual/development hosts).
pub fn themed_full(p: &Plan, field: Field, v: Value) -> Value {
    if matches!(field, Field::Style(..) | Field::HostStyle(..)) {
        if let Some(resolved) = v.as_str().and_then(|name| any_token(p, name)) {
            return Value::str(resolved);
        }
    }
    v
}

/// Resolve every rendered row's style fields against any theme entry.
pub fn rows_full(p: &Plan, rows: &mut [exact_core::keyed::tree::Node<Value>]) {
    for row in rows {
        for (field, value) in &mut row.fields {
            if let Some(v) = value.take() {
                *value = Some(themed_full(p, *field, v));
            }
        }
        self::rows_full(p, &mut row.children);
    }
}

/// Full theme link admitting all token kinds and axes for development/origin hosts.
pub const FULL_THEME: crate::ThemeLink = crate::ThemeLink {
    colour: any_token,
    rows: rows_full,
    themed: themed_full,
    contextual: true,
};

/// Whether `links` carries the full contextual theme (origin / development hosts).
#[inline(always)]
pub(crate) fn contextual(links: crate::Links) -> bool {
    links.theme.is_some_and(|t| t.contextual)
}

/// Origin/image node and property entries selected when `IMAGES` or contextual theme is active.
pub(crate) fn image_lookup(
    key: &str,
    paint_order: bool,
    contextual: bool,
) -> Option<crate::support::Lower> {
    use crate::support::{Field, Lower};
    match key {
        "node.Image" => Some(Lower::Node(exact_core::layout_seam::LayoutKind::Image)),
        "node.Head" if contextual => {
            Some(Lower::Node(exact_core::layout_seam::LayoutKind::Metadata))
        }
        "prop.imageSource" => Some(Lower::Property(Field::String(
            exact_core::scene_delta::StringProperty::ImageSource,
        ))),
        "layout.image-paint-order" if paint_order => Some(Lower::Metadata),
        "style.mode" | "style.widows" | "style.orphans" if contextual => Some(Lower::Metadata),
        _ => None,
    }
}

/// Combined image and contextual-host lookup helper.
pub(crate) fn lookup_extra<const SELECT: u32>(
    links: crate::Links,
    key: &str,
) -> Option<crate::support::Lower> {
    let images = crate::catalog::IMAGE_NODES
        || (SELECT & crate::IMAGES != 0 && links.property_mask & crate::IMAGES != 0);
    let contextual = contextual(links);
    (images || contextual).then(|| {
        image_lookup(
            key,
            images
                && SELECT & crate::PAINT_ORDER != 0
                && links.property_mask & crate::PAINT_ORDER != 0,
            contextual,
        )
    })?
}

/// Resolve a font-family theme value (stack index, generic keyword, or bundled family name)
/// to a stack index in `plan.stacks`.
pub(crate) fn font_family_stack(plan: &Plan, text: &str) -> Option<u16> {
    let trimmed = text.trim();
    if let Ok(index) = trimmed.strip_prefix('#').unwrap_or(trimmed).parse::<u16>() {
        return (usize::from(index) < plan.stacks.len()).then_some(index);
    }
    for part in trimmed.split(',') {
        let unquoted = part.trim().trim_matches('"').trim_matches('\'').trim();
        let generic = match unquoted.to_ascii_lowercase().as_str() {
            "system-ui" => Some(0u16),
            "ui-sans-serif" => Some(1),
            "sans-serif" => Some(2),
            "ui-serif" => Some(3),
            "serif" => Some(4),
            "ui-monospace" => Some(5),
            "monospace" => Some(6),
            "ui-rounded" => Some(7),
            _ => None,
        };
        if let Some(index) = generic {
            return (usize::from(index) < plan.stacks.len()).then_some(index);
        }
        if let Some(family_idx) = plan
            .families
            .iter()
            .position(|f| plan.str(f.name).eq_ignore_ascii_case(unquoted))
        {
            if let Some(stack_idx) = plan.stacks.iter().enumerate().find_map(|(i, stack)| {
                stack
                    .members
                    .iter()
                    .any(|m| {
                        plan.stack_member(m).family
                            == Some(exact_plan::FamiliesId(family_idx as u32))
                    })
                    .then_some(i as u16)
            }) {
                return Some(stack_idx);
            }
        }
    }
    None
}

/// Carried string column for dynamic `prop.type` on text inputs.
pub(crate) fn dynamic_control_field(
    p: &Plan,
    b: &exact_plan::BindingsRow,
) -> Option<exact_core::scene_delta::Field> {
    crate::code::Scan::default()
        .literal(p.code(b.expr))
        .is_err()
        .then_some(exact_core::scene_delta::Field::Column(
            crate::vocab::PropId::Type as u16,
            exact_core::scene_delta::columns::Kind::Str,
        ))
}

/// Whether `b` is a non-literal `prop.type` binding attached to a `NodeType::TextInput`
/// (excluding `textarea`) whose values stay inside text-field keyboard/password kinds (`LLP 1246.000` D1).
pub(crate) fn dynamic_text_input_type(p: &Plan, b: &exact_plan::BindingsRow) -> bool {
    b.kind == exact_plan::BindingKind::Prop
        && b.id == crate::vocab::PropId::Type as u16
        && crate::code::Scan::default()
            .literal(p.code(b.expr))
            .is_err()
        && p.nodes.iter().any(|n| {
            n.node_type == crate::vocab::NodeType::TextInput as u8
                && n.bindings.iter().any(|id| {
                    let row = p.binding(id);
                    row.kind == b.kind && row.id == b.id && row.expr == b.expr
                })
        })
}

pub(crate) fn skips_table(links: crate::Links, key: &str) -> bool {
    contextual(links)
        && matches!(
            key,
            "table.faces"
                | "table.families"
                | "table.axes"
                | "table.theme_slices"
                | "table.sequences"
                | "table.surfaces"
                | "table.surface_args"
        )
}
