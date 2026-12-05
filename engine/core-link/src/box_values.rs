//! Only box values that the solver input can represent exactly enter a closed choice.
use exact_core::style_ir::{literal, CalcExpr, StylePropId as P, StyleValue as V};
use exact_style_api::css::{
    color_parse::{parse_css_number, parse_pixel_length},
    relative::{self, Unit},
    viewport,
};
use exact_style_api::{StyleCodec, StyleId};

pub(super) fn supports(p: P) -> bool {
    p.limit().is_some()
        || p.padding_side().is_some()
        || p.margin_side().is_some()
        || p.border_style_side().is_some()
        || p.border_width_side().is_some()
        || matches!(
            p,
            P::WIDTH
                | P::HEIGHT
                | P::ROW_GAP
                | P::COLUMN_GAP
                | P::TOP
                | P::RIGHT
                | P::BOTTOM
                | P::LEFT
                | P::FLEX_BASIS
                | P::SHRINK
                | P::FLEX_GROW
                | P::BOX_SIZING
                | P::APPEARANCE
                | P::FLEX_DIRECTION
                | P::WRAP
                | P::ALIGN
                | P::ALIGN_SELF
                | P::ALIGN_CONTENT
                | P::JUSTIFY
                | P::DISPLAY
        )
}

fn units(n: f32, scale: f64) -> Option<i32> {
    let scaled = f64::from(n) * scale;
    let rounded = scaled.round();
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&rounded) {
        return None;
    }
    let result = rounded as i32;
    ((f64::from(result) / scale) as f32 == n).then_some(result)
}

fn admits_auto(k: StyleId) -> bool {
    matches!(
        k,
        StyleId::Width
            | StyleId::Height
            | StyleId::MinWidth
            | StyleId::MinHeight
            | StyleId::MaxWidth
            | StyleId::MaxHeight
            | StyleId::MarginTop
            | StyleId::MarginRight
            | StyleId::MarginBottom
            | StyleId::MarginLeft
            | StyleId::Top
            | StyleId::Right
            | StyleId::Bottom
            | StyleId::Left
            | StyleId::FlexBasis
    )
}

fn absolute_length(token: &str) -> Option<f32> {
    if let Some(px) = parse_pixel_length(token) {
        return Some(px);
    }
    let split = token.len().checked_sub(2)?;
    let (n, unit) = (token.get(..split)?, token.get(split..)?);
    let scale = match unit.to_ascii_lowercase().as_str() {
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "ch" => 8.0,
        "lh" => 16.0,
        _ => return None,
    };
    let v = parse_pixel_length(&format!("{n}px"))?;
    let px = v * scale;
    px.is_finite().then_some(px)
}

/// Parse a simple linear `calc(...)` expression over `px`/absolute lengths and `%`.
/// Returns `Ok(Some((percent, points)))` when representable as linear `% + px`,
/// `Ok(None)` for valid but non-linear/unadmitted math (`min`/`max`/`clamp`/`vw`/`rem`),
/// and `Err(())` for syntactically invalid CSS.
fn parse_calc(text: &str) -> Result<Option<(f32, f32)>, ()> {
    let t = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("min(") || lower.starts_with("max(") || lower.starts_with("clamp(") {
        if t.ends_with(')') {
            return Ok(None);
        }
        return Err(());
    }
    let Some(inner) = lower
        .strip_prefix("calc(")
        .and_then(|_| t.get(5..t.len().checked_sub(1)?))
        .filter(|_| t.ends_with(')'))
    else {
        return Err(());
    };
    let mut parser = CalcParser { s: inner.trim() };
    let val = parser.expr()?;
    parser.skip_ws();
    if !parser.s.is_empty() {
        return Err(());
    }
    match val {
        CalcVal::Num(_) => Err(()),
        CalcVal::Dim(pct, px) => {
            if !pct.is_finite() || !px.is_finite() {
                return Err(());
            }
            Ok(Some((pct as f32, px as f32)))
        }
    }
}

#[derive(Clone, Copy)]
enum CalcVal {
    Num(f64),
    Dim(f64, f64), // (percent, px)
}

struct CalcParser<'a> {
    s: &'a str,
}

impl<'a> CalcParser<'a> {
    fn skip_ws(&mut self) {
        self.s = self.s.trim_start_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    }

    fn expr(&mut self) -> Result<CalcVal, ()> {
        let mut lhs = self.term()?;
        loop {
            let had_ws = self.s.starts_with(['\t', '\n', '\u{c}', '\r', ' ']);
            self.skip_ws();
            let op =
                match self.s.as_bytes().first().copied() {
                    Some(b'+') | Some(b'-')
                        if had_ws
                            && self.s.as_bytes().get(1).is_some_and(|b| {
                                matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' ')
                            }) =>
                    {
                        let c = self.s.as_bytes()[0];
                        self.s = &self.s[1..];
                        c
                    }
                    _ => break,
                };
            let rhs = self.term()?;
            lhs = match (lhs, rhs) {
                (CalcVal::Dim(p1, x1), CalcVal::Dim(p2, x2)) => {
                    if op == b'+' {
                        CalcVal::Dim(p1 + p2, x1 + x2)
                    } else {
                        CalcVal::Dim(p1 - p2, x1 - x2)
                    }
                }
                (CalcVal::Num(a), CalcVal::Num(b)) => {
                    CalcVal::Num(if op == b'+' { a + b } else { a - b })
                }
                _ => return Err(()),
            };
        }
        Ok(lhs)
    }

    fn term(&mut self) -> Result<CalcVal, ()> {
        let mut lhs = self.factor()?;
        loop {
            let trimmed = self.s.trim_start_matches(['\t', '\n', '\u{c}', '\r', ' ']);
            let op = match trimmed.as_bytes().first().copied() {
                Some(c @ (b'*' | b'/')) => {
                    self.s = &trimmed[1..];
                    c
                }
                _ => break,
            };
            let rhs = self.factor()?;
            lhs = match (op, lhs, rhs) {
                (b'*', CalcVal::Dim(p, x), CalcVal::Num(k))
                | (b'*', CalcVal::Num(k), CalcVal::Dim(p, x)) => CalcVal::Dim(p * k, x * k),
                (b'*', CalcVal::Num(a), CalcVal::Num(b)) => CalcVal::Num(a * b),
                (b'/', CalcVal::Dim(p, x), CalcVal::Num(k)) if k != 0.0 => {
                    CalcVal::Dim(p / k, x / k)
                }
                (b'/', CalcVal::Num(a), CalcVal::Num(b)) if b != 0.0 => CalcVal::Num(a / b),
                _ => return Err(()),
            };
        }
        Ok(lhs)
    }

    fn factor(&mut self) -> Result<CalcVal, ()> {
        self.skip_ws();
        if let Some(rest) = self.s.strip_prefix('(') {
            self.s = rest;
            let v = self.expr()?;
            self.skip_ws();
            self.s = self.s.strip_prefix(')').ok_or(())?;
            return Ok(v);
        }
        let end = self
            .s
            .find(|c: char| matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' ' | ')' | '*' | '/'))
            .unwrap_or(self.s.len());
        let token = &self.s[..end];
        if token.is_empty() {
            return Err(());
        }
        self.s = &self.s[end..];
        if let Some(pct) = token.strip_suffix('%') {
            let n = parse_css_number(pct).ok_or(())?;
            return Ok(CalcVal::Dim(n, 0.0));
        }
        if let Some(px) = absolute_length(token) {
            // Bare zero inside calc() is a number unless unit was written.
            if token
                .as_bytes()
                .last()
                .is_some_and(|b| b.is_ascii_alphabetic())
            {
                return Ok(CalcVal::Dim(0.0, f64::from(px)));
            }
        }
        let n = parse_css_number(token).ok_or(())?;
        Ok(CalcVal::Num(n))
    }
}

/// Parse a box style property directly without `exact_kernel::StyleProps`.
/// - `Ok(Some(v))`: valid CSS admitted by the core.
/// - `Ok(None)`: valid CSS outside the core's closed admission domain.
/// - `Err(())`: invalid CSS declaration (commits an `invalid <prop> value ...; unset` note).
pub(super) fn parse(p: P, k: StyleId, value: &exact_plan::Value) -> Result<Option<V>, ()> {
    let nonneg = relative::nonnegative_row(k);
    if let Some(text) = value.as_str() {
        let trimmed = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
        if let Some((unit, n)) = relative::parse(trimmed) {
            if matches!(unit, Unit::TextStyle(_) | Unit::TextStyleAtMost(_))
                || !relative::admits_relative(k)
            {
                return Err(());
            }
            if n < 0.0 && nonneg {
                return Err(());
            }
            if unit == Unit::Em && p.font_relative_length() && n.is_finite() {
                return Ok(Some(V::Em(n.to_bits())));
            }
            return Ok(None);
        }
        if viewport::parse_unit(trimmed).is_some() && k.codec() == StyleCodec::Dimension {
            return Ok(None);
        }
        if let Some(sa) = exact_core::style_ir::grid::parse_safe_area_length(trimmed) {
            if k.codec() == StyleCodec::Dimension {
                return Ok(Some(sa));
            }
        }
    }

    match k.codec() {
        StyleCodec::Dimension => match value {
            exact_plan::Value::Number(n) => {
                let f = *n as f32;
                if !f.is_finite() || (nonneg && *n < 0.0) {
                    return Err(());
                }
                Ok(units(f, 64.).map(V::Length))
            }
            v if v.is_str() => {
                let s = v
                    .as_str()
                    .unwrap()
                    .trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
                if s.eq_ignore_ascii_case("auto") {
                    return if admits_auto(k) {
                        Ok(Some(V::Auto))
                    } else {
                        Err(())
                    };
                }
                if matches!(k, StyleId::MaxWidth | StyleId::MaxHeight)
                    && s.eq_ignore_ascii_case("none")
                {
                    return Ok(Some(V::Auto));
                }
                if let Some(pct_str) = s.strip_suffix('%') {
                    let pct = parse_css_number(pct_str).ok_or(())?;
                    let f = pct as f32;
                    if !f.is_finite() || (nonneg && pct < 0.0) {
                        return Err(());
                    }
                    let Some(bits) =
                        literal::basis_points(pct_str.strip_prefix('-').unwrap_or(pct_str))
                    else {
                        return Ok(None);
                    };
                    let signed = if pct_str.starts_with('-') {
                        bits.checked_neg()
                    } else {
                        Some(bits)
                    };
                    return Ok(signed.map(V::Percent));
                }
                if let Some(px) = absolute_length(s) {
                    if !px.is_finite() || (nonneg && px < 0.0) {
                        return Err(());
                    }
                    return Ok(units(px, 64.).map(V::Length));
                }
                if let Ok(calc) = parse_calc(s) {
                    let Some((pct, mut px)) = calc else {
                        return Ok(None);
                    };
                    if nonneg && pct == 0.0 && px < 0.0 {
                        px = 0.0;
                    }
                    if pct == 0.0 {
                        return Ok(units(px, 64.).map(V::Length));
                    }
                    if px == 0.0 {
                        let pct = if nonneg && pct < 0.0 { 0.0 } else { pct };
                        return Ok(units(pct, 100.).map(V::Percent));
                    }
                    let (Some(length), Some(basis_points)) = (units(px, 64.), units(pct, 100.))
                    else {
                        return Ok(None);
                    };
                    return Ok(Some(V::Calc(CalcExpr {
                        length,
                        basis_points,
                    })));
                }
                Err(())
            }
            _ => Err(()),
        },
        StyleCodec::F32 => {
            let n = match value {
                exact_plan::Value::Number(n) if (*n as f32).is_finite() => *n,
                v if v.is_str() && relative::admits_relative(k) => {
                    let s = v
                        .as_str()
                        .unwrap()
                        .trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
                    let px = parse_pixel_length(s).ok_or(())?;
                    f64::from(px)
                }
                _ => return Err(()),
            };
            if nonneg && n < 0.0 {
                return Err(());
            }
            if p == P::SHRINK || p == P::FLEX_GROW {
                return Ok(literal::value(p, literal::Literal::Number(n)));
            }
            if p.border_width_side().is_some() {
                return Ok(units(n as f32, 64.)
                    .and_then(|_| literal::value(p, literal::Literal::Number(n))));
            }
            if p == P::ROW_GAP || p == P::COLUMN_GAP {
                return Ok(units(n as f32, 64.).map(V::Length));
            }
            Ok(None)
        }
        StyleCodec::Enum => {
            let s = value.as_str().ok_or(())?;
            let lower = s
                .trim_matches(['\t', '\n', '\u{c}', '\r', ' '])
                .to_ascii_lowercase();
            let valid = literal::value(p, literal::Literal::Str(&lower));
            if let Some(v) = valid {
                Ok(Some(v))
            } else {
                Err(())
            }
        }
        _ => Ok(None),
    }
}
