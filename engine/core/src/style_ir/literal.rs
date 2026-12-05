//! Compiles a literal operand to the exact fixed-point representation of its style row.
#[derive(Clone, Copy)]
pub enum Literal<'a> {
    Bool(bool),
    Number(f64),
    Str(&'a str),
}
use super::{Align, Direction, Display, FlexDirection, StylePropId as P, StyleValue as V};

/// The selected product's additional typed constants, shared by its mounted rows.
pub trait Baked {
    fn get(&self, property: P, written: bool, value: Literal<'_>) -> Option<V>;
}

fn fixed(n: f64, scale: f64) -> Option<i32> {
    let v = n * scale;
    (v == f64::from(v as i32) && v >= 0. && v <= i32::MAX as f64).then_some(v as i32)
}

pub fn basis_points(s: &str) -> Option<i32> {
    let negative = s.starts_with('-');
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (mantissa, exponent) = match s.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().ok()?),
        None => (s, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = || whole.bytes().chain(fraction.bytes());
    if (whole.is_empty() && fraction.is_empty()) || !digits().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let tail = digits().rev().take_while(|&b| b == b'0').count();
    let significant = whole.len() + fraction.len() - tail;
    if significant == 0 {
        return Some(0);
    }
    if negative {
        return None;
    }
    let shift = exponent
        .checked_add(2)?
        .checked_sub(i64::try_from(fraction.len()).ok()?)?
        .checked_add(i64::try_from(tail).ok()?)?;
    let scale = 10i32.checked_pow(u32::try_from(shift).ok()?)?;
    let base = digits().take(significant).try_fold(0i32, |n, b| {
        n.checked_mul(10)?.checked_add(i32::from(b - b'0'))
    })?;
    base.checked_mul(scale)
}

/// A literal's value where every link is held: what reads a plan to generate a
/// product's links, and no product, asks this.
pub fn value(property: P, value: Literal<'_>) -> Option<V> {
    value_in(property, value, Some(super::named::NAMED_STYLES))
}

/// A literal's value in a session: `names` is the named styles' link the session's
/// product holds, and a literal that names a text style has no value without it.
pub fn value_in(
    property: P,
    value: Literal<'_>,
    names: Option<super::named::NamedStyles>,
) -> Option<V> {
    if property.border_style_side().is_some() {
        let Literal::Str(s) = value else {
            return None;
        };
        return ["none", "hidden", "solid", "inset", "dotted", "dashed"]
            .iter()
            .position(|&v| v == s)
            .map(|n| V::Keyword(n as u16));
    }
    if property.border_width_side().is_some() {
        let n = match value {
            Literal::Number(n) => n,
            Literal::Str(s) => s.strip_suffix("px")?.parse().ok()?,
            _ => return None,
        };
        return (n >= 0. && (n as f32).is_finite()).then_some(V::Factor((n as f32).to_bits()));
    }
    if matches!(
        property,
        P::LEFT
            | P::RIGHT
            | P::TOP
            | P::BOTTOM
            | P::MARGIN_TOP
            | P::MARGIN_RIGHT
            | P::MARGIN_BOTTOM
            | P::MARGIN_LEFT
    ) {
        let n = match value {
            Literal::Number(n) => n,
            Literal::Str("auto") => return Some(V::Auto),
            Literal::Str(s) if s.ends_with('%') => {
                return basis_points(s.strip_suffix('%')?).map(V::Percent);
            }
            Literal::Str(s) => {
                if let Some(sa) = super::grid::parse_safe_area_length(s) {
                    return Some(sa);
                }
                s.strip_suffix("px")?.parse().ok()?
            }
            Literal::Bool(_) => return None,
        };
        let magnitude = fixed(n.abs(), 64.)?;
        return Some(V::Length(if n < 0. { -magnitude } else { magnitude }));
    }
    match (property, value) {
        (P::SHORTHAND, Literal::Bool(value)) => Some(V::Keyword(u16::from(value))),
        (P::WEIGHT, Literal::Str("-exact-heading-title-weight")) => Some(V::HeadingWeight),
        (P::APPEARANCE, Literal::Str("auto")) => Some(V::Keyword(1)),
        (P::APPEARANCE, Literal::Str("none")) => Some(V::Keyword(2)),
        (P::TEXT_ALIGN, Literal::Str(s)) => ["left", "center", "right", "justify", "start", "end"]
            .iter()
            .position(|&v| v == s)
            .map(|i| V::Keyword(i as u16 + 1)),
        (P::WEIGHT, Literal::Str("normal")) => Some(V::Keyword(400)),
        (P::WEIGHT, Literal::Str("bold")) => Some(V::Keyword(700)),
        (P::WEIGHT, Literal::Str(s)) => s
            .parse::<u16>()
            .ok()
            .filter(|n| (1..=1000).contains(n))
            .map(V::Keyword),
        (P::WEIGHT, Literal::Number(n))
            if (1. ..=1000.).contains(&n) && n == f64::from(n as u16) =>
        {
            Some(V::Keyword(n as u16))
        }
        (P::FONT_SIZE, Literal::Str(s)) if s.trim_start().starts_with('-') => {
            names?.id(s).map(V::NamedFont)
        }
        (P::FONT_SIZE, Literal::Str(s)) if s.ends_with("em") => {
            let factor = s.strip_suffix("em")?.parse::<f32>().ok()?;
            (factor >= 0. && factor.is_finite()).then(|| V::Factor(factor.to_bits()))
        }
        (P::BOX_SIZING, Literal::Str("content-box")) | (P::POSITION, Literal::Str("static")) => {
            Some(V::Keyword(0))
        }
        (P::BOX_SIZING, Literal::Str("border-box")) | (P::POSITION, Literal::Str("relative")) => {
            Some(V::Keyword(1))
        }
        (P::POSITION, Literal::Str("absolute")) => Some(V::Keyword(2)),
        (P::SHRINK | P::FLEX_GROW, Literal::Number(n))
            if n == 0. || (1. / 1048576. ..=1048576.).contains(&n) =>
        {
            Some(V::Factor((n as f32).to_bits()))
        }
        (
            P::WIDTH
            | P::HEIGHT
            | P::MIN_WIDTH
            | P::MIN_HEIGHT
            | P::MAX_WIDTH
            | P::MAX_HEIGHT
            | P::FLEX_BASIS
            | P::FONT_SIZE
            | P::PADDING
            | P::PAD_TOP
            | P::PAD_RIGHT
            | P::PAD_BOTTOM
            | P::PAD_LEFT
            | P::ROW_GAP
            | P::COLUMN_GAP
            | P::GAP
            | P::BORDER,
            Literal::Number(n),
        ) => fixed(n, 64.).map(V::Length),
        (
            P::WIDTH
            | P::HEIGHT
            | P::MIN_WIDTH
            | P::MIN_HEIGHT
            | P::MAX_WIDTH
            | P::MAX_HEIGHT
            | P::FLEX_BASIS,
            Literal::Str("auto"),
        ) => Some(V::Auto),
        (
            P::WIDTH
            | P::HEIGHT
            | P::MIN_WIDTH
            | P::MIN_HEIGHT
            | P::MAX_WIDTH
            | P::MAX_HEIGHT
            | P::FLEX_BASIS
            | P::PADDING
            | P::PAD_TOP
            | P::PAD_RIGHT
            | P::PAD_BOTTOM
            | P::PAD_LEFT,
            Literal::Str(s),
        ) if s.ends_with('%') => basis_points(s.strip_suffix('%')?).map(V::Percent),
        (
            P::WIDTH
            | P::HEIGHT
            | P::MIN_WIDTH
            | P::MIN_HEIGHT
            | P::MAX_WIDTH
            | P::MAX_HEIGHT
            | P::FLEX_BASIS
            | P::FONT_SIZE
            | P::PADDING
            | P::PAD_TOP
            | P::PAD_RIGHT
            | P::PAD_BOTTOM
            | P::PAD_LEFT
            | P::ROW_GAP
            | P::COLUMN_GAP
            | P::GAP
            | P::BORDER,
            Literal::Str(s),
        ) => {
            if let Some(sa) = super::grid::parse_safe_area_length(s) {
                return Some(sa);
            }
            fixed(s.strip_suffix("px")?.parse().ok()?, 64.).map(V::Length)
        }
        (P::COLOR, Literal::Str(s)) => {
            let hex = s.strip_prefix('#')?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let n = u32::from_str_radix(hex, 16).ok()?;
            match hex.len() {
                6 => Some(V::Color(n << 8 | 255)),
                8 => Some(V::Color(n)),
                _ => None,
            }
        }
        (P::DISPLAY, Literal::Str(s)) => Some(V::Display(match s {
            "block" => Display::Block,
            "flex" => Display::Flex,
            "none" => Display::None,
            "grid" => Display::Grid,
            _ => return None,
        })),
        (P::FLEX_DIRECTION, Literal::Str(s)) => Some(V::FlexDirection(match s {
            "row" => FlexDirection::Row,
            "column" => FlexDirection::Column,
            _ => return None,
        })),
        (P::DIRECTION, Literal::Str(s)) => Some(V::Direction(match s {
            "ltr" => Direction::Ltr,
            "rtl" => Direction::Rtl,
            _ => return None,
        })),
        (P::JUSTIFY | P::ALIGN_CONTENT, Literal::Str(s)) => [
            "normal",
            "start",
            "end",
            "center",
            "flex-start",
            "flex-end",
            "space-between",
            "space-around",
            "space-evenly",
            "stretch",
        ]
        .iter()
        .position(|&word| word == s)
        .map(|i| V::Keyword(i as u16)),
        (P::ALIGN_SELF, Literal::Str(s)) => [
            "auto",
            "normal",
            "start",
            "end",
            "center",
            "flex-start",
            "flex-end",
            "stretch",
            "baseline",
        ]
        .iter()
        .position(|&v| v == s)
        .map(|v| V::Keyword(v as u16)),
        (P::OVERFLOW_X | P::OVERFLOW_Y, Literal::Str(s)) => {
            ["visible", "hidden", "scroll", "auto", "clip"]
                .iter()
                .position(|&v| v == s)
                .map(|v| V::Keyword(v as u16))
        }
        (P::WRAP, Literal::Str(s)) => ["nowrap", "wrap", "wrap-reverse"]
            .iter()
            .position(|&word| word == s)
            .map(|i| V::Keyword(i as u16)),
        (P::ALIGN, Literal::Str(s)) => Some(V::Align(match s {
            "start" => Align::Start,
            "flex-start" => Align::FlexStart,
            "end" => Align::End,
            "flex-end" => Align::FlexEnd,
            "center" => Align::Center,
            "normal" | "stretch" => Align::Stretch,
            "baseline" => Align::Baseline,
            _ => return None,
        })),
        (P::ASPECT_RATIO, Literal::Number(n)) if n.is_finite() && n > 0. => {
            Some(V::Ratio([(n as f32).to_bits(), 1.0f32.to_bits()]))
        }
        (P::ASPECT_RATIO, Literal::Str(s)) => super::grid::parse_aspect_ratio(s),
        (P::GRID_TEMPLATE_COLUMNS, Literal::Str(s)) => super::grid::parse_grid_template(s),
        (P::LETTER_SPACING, Literal::Str("normal")) => Some(V::Auto),
        (P::LETTER_SPACING, Literal::Number(n)) if (n as f32).is_finite() => {
            Some(V::Points((n as f32).to_bits()))
        }
        (P::LETTER_SPACING, Literal::Str(s)) => {
            let n: f32 = s
                .trim()
                .strip_suffix("px")
                .unwrap_or(s.trim())
                .parse()
                .ok()?;
            n.is_finite().then(|| V::Points(n.to_bits()))
        }
        (P::LINE_CLAMP, Literal::Str("none")) => Some(V::Keyword(0)),
        (P::LINE_CLAMP, Literal::Number(n))
            if (0.0..=255.0).contains(&n) && n == f64::from(n as u16) =>
        {
            Some(V::Keyword(n as u16))
        }
        (P::LINE_CLAMP, Literal::Str(s)) => s
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&n| n <= 255)
            .map(V::Keyword),
        (P::TEXT_OVERFLOW, Literal::Str("clip")) => Some(V::Keyword(0)),
        (P::TEXT_OVERFLOW, Literal::Str("ellipsis")) => Some(V::Keyword(1)),
        (P::WHITE_SPACE, Literal::Str(s)) => ["normal", "nowrap", "pre", "pre-wrap", "pre-line"]
            .iter()
            .position(|&w| w == s)
            .map(|i| V::Keyword(i as u16)),
        (P::TEXT_DECORATION_LINE, Literal::Str(s)) => {
            let s = s.trim();
            if s == "none" {
                return Some(V::Keyword(0));
            }
            let mut mask = 0u16;
            for tok in s.split_ascii_whitespace() {
                match tok {
                    "underline" => mask |= 1,
                    "overline" => mask |= 2,
                    "line-through" => mask |= 4,
                    _ => return None,
                }
            }
            (mask != 0).then_some(V::Keyword(mask))
        }
        (P::OPACITY, Literal::Number(n)) if (0.0..=1.0).contains(&n) => {
            Some(V::Factor((n as f32).to_bits()))
        }
        (P::OPACITY, Literal::Str(s)) => {
            let n: f32 = s.trim().parse().ok()?;
            (n.is_finite() && (0.0..=1.0).contains(&n)).then(|| V::Factor(n.to_bits()))
        }
        (P::POINTER_EVENTS, Literal::Str("auto")) => Some(V::Keyword(0)),
        (P::POINTER_EVENTS, Literal::Str("none")) => Some(V::Keyword(1)),
        (P::SCROLL_SNAP_TYPE, Literal::Str(s)) => {
            let norm: &[&str] = &[
                "none",
                "x",
                "y",
                "both",
                "x mandatory",
                "y mandatory",
                "both mandatory",
                "x proximity",
                "y proximity",
                "both proximity",
            ];
            let s = s.trim();
            norm.iter()
                .position(|&w| w == s)
                .map(|i| V::Keyword(i as u16))
        }
        (P::SCROLL_SNAP_ALIGN, Literal::Str(s)) => ["none", "start", "end", "center"]
            .iter()
            .position(|&w| w == s.trim())
            .map(|i| V::Keyword(i as u16)),
        (P::SVG_CX | P::SVG_CY | P::SVG_R | P::SVG_STROKE_WIDTH, Literal::Number(n))
            if (n as f32).is_finite() =>
        {
            Some(V::Factor((n as f32).to_bits()))
        }
        (P::SVG_CX | P::SVG_CY | P::SVG_R | P::SVG_STROKE_WIDTH, Literal::Str(s)) => {
            let s = s.trim();
            if s == "auto" {
                return Some(V::Auto);
            }
            if let Some(p) = s.strip_suffix('%') {
                return basis_points(p).map(V::Percent);
            }
            let n: f32 = s.strip_suffix("px").unwrap_or(s).parse().ok()?;
            n.is_finite().then(|| V::Factor(n.to_bits()))
        }
        (P::SVG_FILL | P::SVG_STROKE, Literal::Str(s)) => {
            let s = s.trim();
            if s.eq_ignore_ascii_case("none") {
                return Some(V::Keyword(0));
            }
            if s.eq_ignore_ascii_case("currentColor") {
                return Some(V::Keyword(1));
            }
            let hex = s.strip_prefix('#')?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let n = u32::from_str_radix(hex, 16).ok()?;
            match hex.len() {
                6 => Some(V::Color(n << 8 | 255)),
                8 => Some(V::Color(n)),
                _ => None,
            }
        }
        (P::SVG_STROKE_LINECAP, Literal::Str(s)) => ["butt", "round", "square"]
            .iter()
            .position(|&w| w == s.trim())
            .map(|i| V::Keyword(i as u16)),
        (P::SVG_STROKE_LINEJOIN, Literal::Str(s)) => ["miter", "round", "bevel"]
            .iter()
            .position(|&w| w == s.trim())
            .map(|i| V::Keyword(i as u16)),
        _ => None,
    }
}
