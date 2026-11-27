//! Compiles a literal operand to the exact fixed-point representation of its style row.
pub enum Literal<'a> {
    Bool(bool),
    Number(f64),
    Str(&'a str),
}
use super::{Align, Direction, Display, FlexDirection, StylePropId as P, StyleValue as V};

fn fixed(n: f64, scale: f64) -> Option<i32> {
    let v = n * scale;
    (v == f64::from(v as i32) && v >= 0. && v <= i32::MAX as f64).then_some(v as i32)
}

fn basis_points(s: &str) -> Option<i32> {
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

pub fn value(property: P, value: Literal<'_>) -> Option<V> {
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
            super::named::id(s).map(V::NamedFont)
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
        (P::SHRINK, Literal::Number(n)) if n == 0. || (1. / 1048576. ..=1048576.).contains(&n) => {
            Some(V::Factor((n as f32).to_bits()))
        }
        (
            P::WIDTH | P::HEIGHT | P::FONT_SIZE | P::PADDING | P::GAP | P::BORDER,
            Literal::Number(n),
        ) => fixed(n, 64.).map(V::Length),
        (P::WIDTH | P::HEIGHT, Literal::Str("auto")) => Some(V::Auto),
        (P::WIDTH | P::HEIGHT, Literal::Str(s)) if s.ends_with('%') => {
            basis_points(s.strip_suffix('%')?).map(V::Percent)
        }
        (
            P::WIDTH | P::HEIGHT | P::FONT_SIZE | P::PADDING | P::GAP | P::BORDER,
            Literal::Str(s),
        ) => fixed(s.strip_suffix("px")?.parse().ok()?, 64.).map(V::Length),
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
        (P::ALIGN, Literal::Str(s)) => Some(V::Align(match s {
            "start" | "flex-start" => Align::Start,
            "end" | "flex-end" => Align::End,
            "center" => Align::Center,
            "stretch" => Align::Stretch,
            _ => return None,
        })),
        _ => None,
    }
}
