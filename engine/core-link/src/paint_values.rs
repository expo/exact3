//! The binding bridge decides validity and the meaning of a paint literal. A paint
//! requiring an environment or a colour role has no fixed operand.
use super::super::paint::{PaintField, PaintOp};
use exact_kernel_style::{ColorValue, Dimension, RowValue, StyleId, StyleProps};
use exact_plan::{BindingsRow, Plan, Value};

/// Whether `p` declares any `box-shadow` binding whose value is not statically `"none"`.
pub fn plan_uses_box_shadow(p: &Plan) -> bool {
    let box_shadow = StyleId::BoxShadow as u16;
    p.bindings.iter().any(|b| {
        if b.kind != exact_plan::BindingKind::Style || b.id != box_shadow {
            return false;
        }
        if p.code(b.expr)
            == [
                exact_plan::Opcode::None as u8,
                exact_plan::Opcode::Return as u8,
            ]
        {
            return false;
        }
        if let Some(val) = super::super::literal_value(p, &b) {
            return val.as_str().is_some_and(|text| {
                let t = text.trim();
                !t.is_empty()
                    && !t.eq_ignore_ascii_case("none")
                    && !t.eq_ignore_ascii_case("unset")
                    && !t.eq_ignore_ascii_case("initial")
            });
        }
        true
    })
}

/// Whether `p` declares any `translate` (`Translate`, `TranslatePercent`, `TranslateZ`)
/// binding whose value is not statically `"none"`.
pub fn plan_uses_translate(p: &Plan) -> bool {
    let tx = StyleId::Translate as u16;
    let tx_pct = StyleId::TranslatePercent as u16;
    let tx_z = StyleId::TranslateZ as u16;
    p.bindings.iter().any(|b| {
        if b.kind != exact_plan::BindingKind::Style
            || (b.id != tx && b.id != tx_pct && b.id != tx_z)
        {
            return false;
        }
        if p.code(b.expr)
            == [
                exact_plan::Opcode::None as u8,
                exact_plan::Opcode::Return as u8,
            ]
        {
            return false;
        }
        if let Some(val) = super::super::literal_value(p, &b) {
            return val.as_str().is_some_and(|text| {
                let t = text.trim();
                !t.is_empty()
                    && !t.eq_ignore_ascii_case("none")
                    && !t.eq_ignore_ascii_case("unset")
                    && !t.eq_ignore_ascii_case("initial")
            });
        }
        true
    })
}

pub(super) fn parse(
    p: &Plan,
    b: &BindingsRow,
    k: StyleId,
    f: PaintField,
    v: &Value,
    allow_roles: bool,
) -> Option<PaintOp> {
    let mut patch = StyleProps::default();
    let resolved;
    let v = if let Some(s) = v
        .as_str()
        .and_then(|s| super::super::theme_fixed_literal(p, s))
    {
        resolved = Value::str(s);
        &resolved
    } else {
        v
    };
    if v.as_str().is_some_and(|s| {
        let s = s.trim().to_ascii_lowercase();
        (s.contains("-exact-")
            || s.contains("color(--")
            || exact_kernel_style::style::theme::names(&s))
            && exact_kernel_style::style::roles::role(&s).is_none()
    }) {
        return None;
    }
    super::set_binding_style(&mut patch, b, v, p).ok()?;
    if let Some((unit, n)) = patch.relative.get(k) {
        if let (PaintField::Corner(i), exact_kernel_style::style::relative::Unit::Em) = (f, unit) {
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
            None => Tint::Current,
            Some(ColorValue::Fixed(c)) => Tint::Pair([c.0; 2]),
            Some(ColorValue::LightDark(l, d)) => Tint::Pair([l.0, d.0]),
            Some(ColorValue::Role(id)) if allow_roles => Tint::Role(id + 1),
            Some(ColorValue::Role(id)) => Tint::Pair(super::resolve_role_pair(p, id)?),
            Some(ColorValue::Platform(pid)) if !allow_roles => {
                match exact_kernel_style::style::roles::platform(pid)?.fallback {
                    ColorValue::Fixed(c) => Tint::Pair([c.0; 2]),
                    ColorValue::LightDark(l, d) => Tint::Pair([l.0, d.0]),
                    _ => return None,
                }
            }
            _ => return None,
        };
        return Some(PaintOp::tint(tint));
    }
    if matches!(f, PaintField::Fill | PaintField::Stroke) {
        use super::super::paint::VectorColor;
        use exact_kernel_style::svg::Paint as SvgPaint;
        let RowValue::Paint(svg) = patch.get(k) else {
            return None;
        };
        let vc = match svg {
            SvgPaint::None => VectorColor::None,
            SvgPaint::CurrentColor => VectorColor::Current,
            SvgPaint::Color(ColorValue::Fixed(c)) => VectorColor::Pair([c.0; 2]),
            SvgPaint::Color(ColorValue::LightDark(l, d)) => VectorColor::Pair([l.0, d.0]),
            SvgPaint::Color(ColorValue::Role(id)) if allow_roles => VectorColor::Role(*id + 1),
            SvgPaint::Color(ColorValue::Role(id)) => {
                VectorColor::Pair(super::resolve_role_pair(p, *id)?)
            }
            _ => return None,
        };
        return Some(if f == PaintField::Fill {
            PaintOp::fill(vc)
        } else {
            PaintOp::stroke(vc)
        });
    }
    if f == PaintField::ColorScheme {
        return Some(PaintOp::color_scheme(patch.color_scheme as u32));
    }
    if f == PaintField::AccentColor {
        use super::super::paint::AccentColor;
        let accent = match patch.accent_color {
            None => AccentColor::Auto,
            Some(ColorValue::Role(id)) if exact_kernel_style::style::roles::is_tint_role(id) => {
                AccentColor::Inherit
            }
            Some(colour) => match colour.fallback() {
                ColorValue::Fixed(c) => AccentColor::Pair([c.0; 2]),
                ColorValue::LightDark(l, d) => AccentColor::Pair([l.0, d.0]),
                _ => return None,
            },
        };
        return Some(PaintOp::accent_color(accent));
    }
    if f == PaintField::GlassTint {
        let pair = match patch.rare.glass_tint.fallback() {
            ColorValue::Fixed(c) => [c.0; 2],
            ColorValue::LightDark(l, d) => [l.0, d.0],
            _ => return None,
        };
        return Some(PaintOp::glass_tint(pair));
    }
    if f == PaintField::Translate {
        return Some(PaintOp::translate([
            patch.translate.x.to_bits(),
            patch.translate.y.to_bits(),
        ]));
    }
    if f == PaintField::TranslatePercent {
        return Some(PaintOp::translate_percent([
            patch.translate_percent.x.to_bits(),
            patch.translate_percent.y.to_bits(),
        ]));
    }
    if f == PaintField::TranslateZ {
        return Some(PaintOp::translate_z(patch.translate_z.to_bits()));
    }
    if f == PaintField::Scale {
        return Some(PaintOp::scale(patch.scale.to_bits()));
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
        (PaintField::Border(i), RowValue::Enum("currentcolor")) => Some(PaintOp::border_current(i)),
        (field, RowValue::ColorValue(colour)) => {
            if let ColorValue::Role(role) = colour {
                if allow_roles && matches!(field, PaintField::Background | PaintField::Border(_)) {
                    return Some(PaintOp::role(field, role + 1));
                }
                if !matches!(field, PaintField::Background | PaintField::Border(_)) {
                    return None;
                }
                let pair = super::resolve_role_pair(p, role)?;
                return match field {
                    PaintField::Background => Some(PaintOp::background(pair)),
                    PaintField::Border(i) => Some(PaintOp::border(i, pair)),
                    _ => None,
                };
            }
            if let ColorValue::Platform(pid) = colour {
                if allow_roles || !matches!(field, PaintField::Background | PaintField::Border(_)) {
                    return None;
                }
                let pair = match exact_kernel_style::style::roles::platform(pid)?.fallback {
                    ColorValue::Fixed(c) => [c.0; 2],
                    ColorValue::LightDark(a, b) => [a.0, b.0],
                    _ => return None,
                };
                return match field {
                    PaintField::Background => Some(PaintOp::background(pair)),
                    PaintField::Border(i) => Some(PaintOp::border(i, pair)),
                    _ => None,
                };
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
