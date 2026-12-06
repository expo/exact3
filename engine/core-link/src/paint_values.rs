//! The binding bridge decides validity and the meaning of a paint literal. A paint
//! requiring an environment or a colour role has no fixed operand.
use super::super::paint::{PaintField, PaintOp};
use exact_kernel::{ColorValue, Dimension, RowValue, StyleId, StyleProps};
use exact_plan::{BindingsRow, Plan, Value};

pub(super) fn parse(
    p: &Plan,
    b: &BindingsRow,
    k: StyleId,
    f: PaintField,
    v: &Value,
) -> Option<PaintOp> {
    let mut patch = StyleProps::default();
    let resolved;
    let kind = match f {
        PaintField::Background | PaintField::Border(_) | PaintField::Tint => Some(0),
        PaintField::Corner(_) => Some(1),
        PaintField::Opacity | PaintField::ZIndex => Some(2),
        _ => None,
    };
    let v = if let Some(s) = kind.and_then(|k| {
        v.as_str()
            .and_then(|name| (super::super::THEME.value)(p, name, k))
    }) {
        resolved = Value::str(s);
        &resolved
    } else {
        v
    };
    if v.as_str().is_some_and(|s| {
        let s = s.trim().to_ascii_lowercase();
        (s.contains("-exact-") || s.contains("color(--") || exact_kernel::style::theme::names(&s))
            && exact_kernel::style::roles::role(&s).is_none()
    }) {
        return None;
    }
    exact_runner::bridge::set_binding_style(&mut patch, b, v, p).ok()?;
    if let Some((unit, n)) = patch.relative.get(k) {
        if let (PaintField::Corner(i), exact_kernel::style::relative::Unit::Em) = (f, unit) {
            return (n.is_finite() && n >= 0.).then(|| PaintOp::em(i, n.to_bits()));
        }
        return None;
    }
    if !patch.mask.has(k) {
        return None;
    }
    if f == PaintField::Tint {
        use super::super::paint::Tint;
        let tint = match patch.tint_color {
            None if cfg!(not(target_os = "ios")) => Tint::Current,
            Some(ColorValue::Fixed(c)) => Tint::Pair([c.0; 2]),
            Some(ColorValue::LightDark(l, d)) => Tint::Pair([l.0, d.0]),
            Some(ColorValue::Role(id)) if cfg!(not(target_os = "ios")) => Tint::Role(id + 1),
            _ => return None,
        };
        return Some(PaintOp::tint(tint));
    }
    match (f, patch.get(k)) {
        (PaintField::ZIndex, _) => Some(PaintOp::z_index(patch.z_index)),
        (PaintField::Opacity, _) => Some(PaintOp::opacity(patch.opacity.clamp(0., 1.).to_bits())),
        (PaintField::ObjectFit, RowValue::Enum(_)) => {
            Some(PaintOp::fit(patch.object_fit as u32 + 1))
        }
        (PaintField::Corner(i), RowValue::Dimension(Dimension::Points(n)))
            if n.is_finite() && n >= 0. =>
        {
            Some(PaintOp::points(i, n.to_bits()))
        }
        (PaintField::Corner(i), RowValue::Dimension(Dimension::Percent(n)))
            if n.is_finite() && n >= 0. =>
        {
            Some(PaintOp::percent(i, n.to_bits()))
        }
        (field, RowValue::ColorValue(colour)) => {
            if let ColorValue::Role(role) = colour {
                return (cfg!(not(target_os = "ios"))
                    && matches!(field, PaintField::Background | PaintField::Border(_)))
                .then(|| PaintOp::role(field, role + 1));
            }
            let pair = match colour {
                ColorValue::Fixed(c) => [c.0; 2],
                ColorValue::LightDark(a, b) => [a.0, b.0],
                _ => return None,
            };
            match field {
                PaintField::Background => Some(PaintOp::background(pair)),
                PaintField::Border(i) => Some(PaintOp::border(i, pair)),
                _ => None,
            }
        }
        _ => None,
    }
}
