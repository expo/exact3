//! Paint literal and binding parser using `exact-style-api/css` directly. A paint
//! requiring an environment or a colour role has no fixed operand on iOS.
use super::super::paint::{PaintField, PaintOp};
use exact_plan::{BindingsRow, Plan, Value};
use exact_style_api::css::{
    color_parse::{parse_css_number, parse_pixel_length},
    relative::{self, Unit},
    roles, theme, ColorValue,
};
use exact_style_api::{Color, ObjectFit, StyleId};

pub(super) fn parse(
    p: &Plan,
    b: &BindingsRow,
    k: StyleId,
    f: PaintField,
    v: &Value,
) -> Option<PaintOp> {
    let resolved;
    let v = if let Some(s) = v.as_str().and_then(|s| (super::super::THEME.colour)(p, s)) {
        resolved = Value::str(s);
        &resolved
    } else {
        v
    };
    if let PaintField::Border(i) = f {
        if v.as_str()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("currentcolor"))
        {
            return Some(PaintOp::border_current(i));
        }
    }
    if v.as_str().is_some_and(|s| {
        let s = s.trim().to_ascii_lowercase();
        (s.contains("-exact-") || s.contains("color(--") || theme::names(&s))
            && roles::role(&s).is_none()
    }) {
        return None;
    }
    if b.written
        && v.as_str()
            .is_some_and(|text| exact_style_api::css::metrics::named(text).is_some())
    {
        return None;
    }
    let _theme = (!p.theme.is_empty() && v.is_str()).then(|| {
        theme::declarations(
            p.theme
                .iter()
                .filter(|r| r.kind == 0 && r.slices.len == 0)
                .map(|r| (p.str(r.name), p.str(r.value), false)),
        )
    });
    match f {
        PaintField::Tint => {
            use super::super::paint::Tint;
            if v.as_str()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("currentcolor"))
            {
                return cfg!(not(target_os = "ios")).then_some(PaintOp::tint(Tint::Current));
            }
            let colour = parse_color_value(v)?;
            let tint = match colour {
                ColorValue::Fixed(c) => Tint::Pair([c.0; 2]),
                ColorValue::LightDark(l, d) => Tint::Pair([l.0, d.0]),
                ColorValue::Role(id) if cfg!(not(target_os = "ios")) => Tint::Role(id + 1),
                _ => return None,
            };
            Some(PaintOp::tint(tint))
        }
        PaintField::ObjectFit => {
            let s = v.as_str()?.trim();
            let fit = ObjectFit::from_name(&s.to_ascii_lowercase())?;
            Some(PaintOp::fit(fit as u32 + 1))
        }
        PaintField::Corner(i) => {
            if let Some(s) = v.as_str() {
                let s = s.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
                if let Some((unit, n)) = relative::parse(s) {
                    return (unit == Unit::Em && n.is_finite() && n >= 0.)
                        .then(|| PaintOp::em(i, n.to_bits()));
                }
                if let Some(pct_str) = s.strip_suffix('%') {
                    let pct = parse_css_number(pct_str)? as f32;
                    return (pct.is_finite() && pct >= 0.)
                        .then(|| PaintOp::percent(i, pct.to_bits()));
                }
                let px = parse_pixel_length(s)?;
                return (px.is_finite() && px >= 0.).then(|| PaintOp::points(i, px.to_bits()));
            }
            if let Value::Number(n) = v {
                let n = *n as f32;
                return (n.is_finite() && n >= 0.).then(|| PaintOp::points(i, n.to_bits()));
            }
            let _ = k;
            None
        }
        field @ (PaintField::Background | PaintField::Border(_)) => {
            let colour = parse_color_value(v)?;
            if let ColorValue::Role(role) = colour {
                return cfg!(not(target_os = "ios")).then(|| PaintOp::role(field, role + 1));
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
        PaintField::Shadows => None,
    }
}

pub(super) fn parse_color_value(v: &Value) -> Option<ColorValue> {
    match v {
        Value::Number(n)
            if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= u32::MAX as f64 =>
        {
            Some(ColorValue::Fixed(Color(*n as u32)))
        }
        v if v.is_str() => {
            let s = v.as_str()?;
            ColorValue::parse_light_dark(s).or_else(|| Color::parse(s).map(ColorValue::Fixed))
        }
        _ => None,
    }
}
