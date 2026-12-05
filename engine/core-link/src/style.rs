//! Pure style parser for one declaration, built on `exact-style-api/css`. A generated
//! product never links it: the generator bakes its answers into the product's style
//! link, and only the dynamic loader calls it at run time.
//!
//! No answer here reads the process's metric column switch (`metrics::column`).
//! [`parse`] refuses a value a column decides; [`metric`], and the parser of a session's
//! links, first write it as a named column has it ([`in_column`]), and the parser then
//! reads a value no column decides.
use super::{Declaration, Direction, StyleValue};
use exact_plan::{BindingsRow, Plan, Value};
use exact_style_api::css::{
    color_parse::parse_pixel_length,
    metrics::{self, Column},
    relative::{self, Unit},
    roles, scale, theme, BoxShadows, ColorValue, StyleValue as CssStyleValue,
};
use exact_style_api::{
    Direction as StyleDirection, FontStyle, FontVariantNumeric, StyleId, TextAlign,
};

#[path = "box_values.rs"]
mod box_values;
#[path = "paint_values.rs"]
mod paint_values;

fn unsets(id: u16, value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        StyleId::from_bit(u32::from(id)).is_some_and(|style| {
            CssStyleValue::text_unsets(text, style)
                || (style == StyleId::FontFamily
                    && ["revert", "revert-layer"]
                        .iter()
                        .any(|keyword| text.trim().eq_ignore_ascii_case(keyword)))
        })
    })
}

fn untyped_json(v: &Value, out: &mut String) {
    use std::fmt::Write as _;
    match v {
        Value::Number(n) => {
            if !n.is_finite() {
                out.push_str("null");
            } else if *n == n.trunc() && n.abs() < 1e15 {
                let _ = write!(out, "{}", *n as i64);
            } else {
                let _ = write!(out, "{n}");
            }
        }
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        v @ exact_plan::str_value!() => {
            let s = v.text();
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => {
                        let _ = write!(out, "\\u{:04x}", c as u32);
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Value::Unit | Value::Option(None) => out.push_str("null"),
        Value::Option(Some(inner)) => untyped_json(inner, out),
        Value::List(items) | Value::Record(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                untyped_json(item, out);
            }
            out.push(']');
        }
    }
}

fn invalid_note(id: StyleId, value: &Value) -> Declaration {
    let mut shown = String::new();
    untyped_json(value, &mut shown);
    Declaration::Invalid(format!(
        "invalid {} value {shown}; unset",
        id.name().replace('_', "-")
    ))
}

/// Parse represented fields. A valid row with additional context or precision stays
/// outside the admission domain, and so does a value a metric column decides: no column
/// is given here.
pub fn parse(plan: &Plan, binding: &BindingsRow, value: &Value) -> Option<Declaration> {
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        if metrics::named(trimmed).is_some()
            || StyleId::from_bit(u32::from(binding.id)).is_some_and(|id| {
                theme::admits(theme::Kind::Length, id)
                    && (scale::is_base(trimmed)
                        || theme::math_with(trimmed, |w| scale::is_base(w).then(|| "0px".into()))
                            .is_some())
            })
        {
            return None;
        }
    }
    let (declaration, read) = theme::recorded(|| set(plan, binding, value));
    if read.iter().any(|name| scale::is_base(name)) {
        return None;
    }
    declaration
}

/// `value` as `column` has it, where a column decides it: a metric the compiler names on
/// a row it implied, or the base lengths a row that takes a length names, whole or inside
/// a math function. `None` where no column decides the value or `column` gives it none.
pub(super) fn in_column(
    plan: &Plan,
    b: &BindingsRow,
    value: &Value,
    column: Column,
) -> Option<Value> {
    let id = StyleId::from_bit(u32::from(b.id))?;
    let text = value.as_str()?;
    if let Some(row) = metrics::named(text) {
        if b.written || super::paint::field(id.name()).is_some() {
            return None;
        }
        return Some(
            match metrics::as_written(id, metrics::value(row, column))? {
                CssStyleValue::Number(n) => Value::Number(n),
                CssStyleValue::Text(s) => Value::str(&s),
                CssStyleValue::Auto => Value::str("auto"),
                CssStyleValue::Percent(n) => Value::str(&format!("{n}%")),
                _ => return None,
            },
        );
    }
    if !theme::admits(theme::Kind::Length, id) {
        return None;
    }
    let base = |word: &str| {
        let own = plan.theme.iter().any(|row| plan.str(row.name) == word);
        (!own)
            .then(|| scale::of(word, column))
            .flatten()
            .map(scale::css)
    };
    let text = text.trim();
    base(text)
        .or_else(|| theme::math_with(text, base))
        .map(|text| Value::str(&text))
}

fn set(plan: &Plan, binding: &BindingsRow, value: &Value) -> Option<Declaration> {
    use StyleId as K;
    let id = K::from_bit(u32::from(binding.id))?;
    if id == K::BoxShadow {
        use super::paint::{ShadowColour, ShadowLayer, ShadowList};
        if binding.written
            && value
                .as_str()
                .is_some_and(|text| metrics::named(text).is_some())
        {
            return None;
        }
        let text = value.as_str()?;
        let parsed = BoxShadows::parse(text)?;
        let layers = parsed.shadows();
        if layers.is_empty() {
            return Some(Declaration::EmptyShadow);
        }
        let layers = layers
            .iter()
            .map(|s| {
                Some(ShadowLayer {
                    colour: match s.color {
                        ColorValue::Fixed(c) => ShadowColour::Fixed(c.0),
                        ColorValue::LightDark(l, d) => ShadowColour::Pair([l.0, d.0]),
                        _ => return None,
                    },
                    geometry: [s.offset.x, s.offset.y, s.blur, s.spread].map(f32::to_bits),
                    inset: s.inset,
                })
            })
            .collect::<Option<Box<[_]>>>()?;
        return Some(Declaration::Shadows(ShadowList::new(layers)));
    }
    if let Some(field) = super::paint::field(id.name()) {
        return paint_values::parse(plan, binding, id, field, value).map(Declaration::Paint);
    }
    let operand = super::style_operand(id);
    if let Some(prop) = operand.filter(|p| p.0 >= exact_core::style_ir::StylePropId::ASPECT_RATIO.0)
    {
        if unsets(binding.id, value) {
            return Some(Declaration::Clear);
        }
        let lit = match value {
            Value::Bool(b) => exact_core::style_ir::literal::Literal::Bool(*b),
            Value::Number(n) => exact_core::style_ir::literal::Literal::Number(*n),
            v => exact_core::style_ir::literal::Literal::Str(v.as_str()?),
        };
        return exact_core::style_ir::literal::value(prop, lit).map(Declaration::Set);
    }
    let box_property = operand.filter(|&p| box_values::supports(p));
    if box_property.is_none()
        && !matches!(
            id,
            K::TextColor
                | K::FontSize
                | K::LineHeight
                | K::FontStyle
                | K::FontFamily
                | K::FontVariantNumeric
                | K::FontWeight
                | K::TextAlign
                | K::Direction
                | K::PlaceholderColor
        )
    {
        return None;
    }
    // A bound `display` chooses between a flex box shown and a box hidden, by those two
    // words alone.
    if id == K::Display && !matches!(value.as_str(), Some("flex" | "none")) {
        return None;
    }
    let resolved;
    let value = if id == K::TextColor {
        if let Some(ink) = value
            .as_str()
            .and_then(|name| (super::THEME.colour)(plan, name))
        {
            resolved = Value::str(ink);
            &resolved
        } else {
            value
        }
    } else {
        value
    };
    if let Some(text) = value.as_str() {
        // Contextual lookups require a selected theme or a host colour receipt.
        if text.to_ascii_lowercase().contains("color(--")
            || text.contains("-exact-platform-color(")
            || box_property.is_some() && text.to_ascii_lowercase().contains("-exact-")
            || (theme::names(text.trim()) && roles::role(text).is_none())
        {
            return None;
        }
    }
    if unsets(binding.id, value) {
        return (id != K::PlaceholderColor).then_some(Declaration::Clear);
    }
    if binding.written
        && value
            .as_str()
            .is_some_and(|text| metrics::named(text).is_some())
    {
        return (id != K::PlaceholderColor).then(|| invalid_note(id, value));
    }
    if id == K::PlaceholderColor {
        return match paint_values::parse_color_value(value)? {
            ColorValue::Fixed(c) => Some(Declaration::PlaceholderColour([c.0, c.0])),
            ColorValue::LightDark(l, d) => Some(Declaration::PlaceholderColour([l.0, d.0])),
            _ => None,
        };
    }
    if let Some(p) = box_property {
        return match box_values::parse(p, id, value) {
            Ok(Some(v)) => Some(Declaration::Set(v)),
            Ok(None) => None,
            Err(()) => Some(invalid_note(id, value)),
        };
    }
    match parse_text_style(plan, id, value) {
        Ok(Some(typed)) => Some(Declaration::Set(typed)),
        Ok(None) => None,
        Err(()) => Some(invalid_note(id, value)),
    }
}

fn parse_text_style(plan: &Plan, id: StyleId, value: &Value) -> Result<Option<StyleValue>, ()> {
    use StyleId as K;
    let typed = match id {
        K::TextColor => match paint_values::parse_color_value(value).ok_or(())? {
            ColorValue::Fixed(c) => StyleValue::Color(c.0),
            ColorValue::LightDark(l, d) => StyleValue::ColorPair([l.0, d.0]),
            ColorValue::Role(id) if cfg!(not(target_os = "ios")) => StyleValue::ColorRole(id + 1),
            _ => return Ok(None),
        },
        K::FontStyle => {
            let s = value.as_str().ok_or(())?.trim().to_ascii_lowercase();
            let style = FontStyle::from_name(&s).ok_or(())?;
            StyleValue::Keyword(style as u16)
        }
        K::FontFamily => {
            if value
                .as_str()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("initial"))
            {
                StyleValue::Keyword(0)
            } else if let Value::Number(n) = value {
                if !n.is_finite() || n.fract() != 0.0 || *n < 0.0 || *n > f64::from(u16::MAX) {
                    return Err(());
                }
                let idx = *n as usize;
                if idx >= plan.stacks.len() {
                    return Err(());
                }
                StyleValue::Keyword(idx as u16)
            } else {
                return Err(());
            }
        }
        K::FontVariantNumeric => {
            let s = value.as_str().ok_or(())?;
            let bits = FontVariantNumeric::bits(s).ok_or(())?;
            StyleValue::Keyword(u16::from(bits))
        }
        K::LineHeight => {
            if let Some(text) = value.as_str() {
                let t = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
                if let Some((unit, n)) = relative::parse(t) {
                    if matches!(
                        unit,
                        Unit::TextStyle(_)
                            | Unit::TextStyleAtMost(_)
                            | Unit::Hairline
                            | Unit::Ramp(_)
                    ) || n < 0.0
                    {
                        return Err(());
                    }
                    return Ok(None);
                }
                if t.eq_ignore_ascii_case("normal") {
                    StyleValue::Auto
                } else if let Some(px_str) = t.strip_suffix("px") {
                    let n = exact_style_api::css::color_parse::parse_css_number(px_str).ok_or(())?;
                    let f = n as f32;
                    if !f.is_finite() || n < 0.0 {
                        return Err(());
                    }
                    let units = f64::from(f) * 64.;
                    if units != f64::from(units as i32) || units < 0. {
                        return Ok(None);
                    }
                    StyleValue::Length(units as i32)
                } else {
                    return Err(());
                }
            } else if let Value::Number(n) = value {
                let f = *n as f32;
                if !f.is_finite() || *n < 0.0 {
                    return Err(());
                }
                StyleValue::Factor(f.to_bits())
            } else {
                return Err(());
            }
        }
        K::FontSize => {
            if let Some(text) = value.as_str() {
                let t = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
                if let Some((unit, n)) = relative::parse(t) {
                    if matches!(unit, Unit::Hairline | Unit::Ramp(_)) || n < 0.0 {
                        return Err(());
                    }
                    return Ok(match (unit, n) {
                        (Unit::Em, n) if n >= 0. && n.is_finite() => {
                            Some(StyleValue::Factor(n.to_bits()))
                        }
                        (Unit::TextStyle(i), 1.) => Some(StyleValue::NamedFont(u16::from(i))),
                        _ => None,
                    });
                }
                let has_px = t.len() > 2
                    && t.get(t.len() - 2..)
                        .is_some_and(|u| u.eq_ignore_ascii_case("px"));
                let n = if has_px {
                    parse_pixel_length(t).ok_or(())?
                } else if t == "0" || t == "+0" || t == "-0" || parse_pixel_length(t) == Some(0.0) {
                    0.0
                } else {
                    return Err(());
                };
                if !n.is_finite() || n < 0.0 {
                    return Err(());
                }
                let units = f64::from(n) * 64.;
                if units != f64::from(units as i32) || units < 0. {
                    return Ok(None);
                }
                StyleValue::Length(units as i32)
            } else if let Value::Number(n) = value {
                let f = *n as f32;
                if !f.is_finite() || *n < 0.0 {
                    return Err(());
                }
                let units = f64::from(f) * 64.;
                if units != f64::from(units as i32) || units < 0. {
                    return Ok(None);
                }
                StyleValue::Length(units as i32)
            } else {
                return Err(());
            }
        }
        K::FontWeight => {
            let Value::Number(n) = value else {
                return Err(());
            };
            if !n.is_finite() || n.fract() != 0.0 || *n < 0.0 || *n > f64::from(u16::MAX) {
                return Err(());
            }
            let w = *n as u16;
            if !(1..=1000).contains(&w) {
                return Ok(None);
            }
            StyleValue::Keyword(w)
        }
        K::TextAlign => {
            let s = value.as_str().ok_or(())?.trim().to_ascii_lowercase();
            let align = TextAlign::from_name(&s).ok_or(())?;
            StyleValue::Keyword(align as u16 + 1)
        }
        K::Direction => {
            let s = value.as_str().ok_or(())?.trim().to_ascii_lowercase();
            let dir = StyleDirection::from_name(&s).ok_or(())?;
            StyleValue::Direction(match dir {
                StyleDirection::Ltr => Direction::Ltr,
                StyleDirection::Rtl => Direction::Rtl,
            })
        }
        _ => return Ok(None),
    };
    Ok(Some(typed))
}

/// What a column decides, for a session in `column`: a metric the compiler names or a
/// base length an author names, as that column has it. A product embeds only the
/// representable answers for its own literals, one for each column that has one.
pub fn metric(plan: &Plan, b: &BindingsRow, value: &Value, column: Column) -> Option<StyleValue> {
    super::style_operand(StyleId::from_bit(u32::from(b.id))?)?;
    let written = in_column(plan, b, value, column)?;
    // Enum variants have compound Rust constructors. The metric product table
    // contains only the scalar operands.
    match parse(plan, b, &written)? {
        Declaration::Set(
            v @ (StyleValue::Length(_)
            | StyleValue::Percent(_)
            | StyleValue::Auto
            | StyleValue::Keyword(_)
            | StyleValue::Factor(_)
            | StyleValue::NamedFont(_)
            | StyleValue::Color(_)
            | StyleValue::ColorPair(_)
            | StyleValue::ColorRole(_)),
        ) => Some(v),
        _ => None,
    }
}
