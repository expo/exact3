//! CSS's 3D transform properties (LLP 1077 D8): `rotate`'s axis forms,
//! `translate`'s z, and `perspective`. `rotate` stays the angle row the
//! engine animates; its axis is a row of its own, which the `rotate`
//! attribute sets beside it, each row taking its part of one value.

use super::{parse_pixel_length, StyleId, StyleValueError, Vec2};

#[cfg(target_arch = "wasm32")]
type Parsers = (
    fn(&str) -> Option<([f32; 3], f32)>,
    fn(&str) -> Option<RotateAxis>,
);
#[cfg(target_arch = "wasm32")]
static LINKED: std::sync::OnceLock<Parsers> = std::sync::OnceLock::new();

/// Link the rotation grammars on wasm (LLP 1047 D2). Native hosts parse directly.
pub fn link() {
    #[cfg(target_arch = "wasm32")]
    let _ = LINKED.set((rotate_grammar, RotateAxis::grammar));
}

pub(super) fn velocity(text: &str) -> Result<Vec2, StyleValueError> {
    let mut numbers = text.split_whitespace().map(str::parse::<f32>);
    match (numbers.next(), numbers.next(), numbers.next()) {
        (Some(Ok(x)), Some(Ok(y)), None) if x.is_finite() && y.is_finite() => Ok(Vec2 { x, y }),
        _ => Err(StyleValueError::WrongKind {
            style: StyleId::TranslateVelocity,
            expected: "two finite numbers, x and y velocity in CSS px/s",
        }),
    }
}

/// The axis a `rotate` turns about, as authored (not normalised): `z` for
/// a bare angle, CSS's initial.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotateAxis(pub [f32; 3]);

impl Default for RotateAxis {
    fn default() -> Self {
        Self([0.0, 0.0, 1.0])
    }
}

/// An angle in degrees: `deg`, `rad`, `grad`, `turn`, or a bare number.
fn angle(word: &str) -> Option<f32> {
    let lower = word.to_ascii_lowercase();
    let (number, per_degree) = [
        ("deg", 1.0),
        ("grad", 0.9),
        ("rad", 180.0 / std::f32::consts::PI),
        ("turn", 360.0),
    ]
    .into_iter()
    .find_map(|(unit, k)| lower.strip_suffix(unit).map(|n| (n.to_string(), k)))
    .unwrap_or((lower.clone(), 1.0));
    let n = exact_num::parse_f32(&number).ok()? * per_degree;
    n.is_finite().then_some(n)
}

/// `rotate`'s value: `none`, `<angle>`, `x|y|z <angle>`, or
/// `<number>{3} <angle>`, as its axis and its angle in degrees.
pub fn rotate(text: &str) -> Option<([f32; 3], f32)> {
    #[cfg(target_arch = "wasm32")]
    return LINKED.get().and_then(|p| (p.0)(text));
    #[cfg(not(target_arch = "wasm32"))]
    rotate_grammar(text)
}

fn rotate_grammar(text: &str) -> Option<([f32; 3], f32)> {
    let words: Vec<&str> = text.split_ascii_whitespace().collect();
    match words[..] {
        [none] if none.eq_ignore_ascii_case("none") => Some(([0.0, 0.0, 1.0], 0.0)),
        [a] => Some(([0.0, 0.0, 1.0], angle(a)?)),
        [axis, a] | [a, axis] if angle(a).is_some() && axis.len() == 1 => {
            let axis = match axis.to_ascii_lowercase().as_str() {
                "x" => [1.0, 0.0, 0.0],
                "y" => [0.0, 1.0, 0.0],
                "z" => [0.0, 0.0, 1.0],
                _ => return None,
            };
            Some((axis, angle(a)?))
        }
        [x, y, z, a] => {
            let v = [x, y, z].map(|n| exact_num::parse_f32(n).ok().filter(|n| n.is_finite()));
            let [Some(x), Some(y), Some(z)] = v else {
                return None;
            };
            (x != 0.0 || y != 0.0 || z != 0.0).then_some(([x, y, z], angle(a)?))
        }
        _ => None,
    }
}

impl RotateAxis {
    /// The row's parse: the axis of a `rotate` value, or the axis alone
    /// (its wire form, `css()`). An axis along z is z: a `-z` one turns the
    /// angle the other way instead (`f32_row`), so the 2D path draws it.
    pub fn parse(css: &str) -> Option<Self> {
        #[cfg(target_arch = "wasm32")]
        return LINKED.get().and_then(|p| (p.1)(css));
        #[cfg(not(target_arch = "wasm32"))]
        Self::grammar(css)
    }

    fn grammar(css: &str) -> Option<Self> {
        let axis = rotate_grammar(css)
            .map(|(axis, _)| axis)
            .or_else(|| axis_only(css))?;
        Some(Self(if axis[0] == 0.0 && axis[1] == 0.0 {
            [0.0, 0.0, 1.0]
        } else {
            axis
        }))
    }

    /// Canonical CSS: `x`, `y`, `z`, or three numbers.
    pub fn css(&self) -> String {
        match self.0 {
            [1.0, 0.0, 0.0] => "x".into(),
            [0.0, 1.0, 0.0] => "y".into(),
            [0.0, 0.0, 1.0] => "z".into(),
            [x, y, z] => exact_num::text!(
                "{} {} {}",
                exact_num::Shortest32(x),
                exact_num::Shortest32(y),
                exact_num::Shortest32(z)
            ),
        }
    }

    /// Whether it turns out of the screen's plane.
    pub fn is_3d(&self) -> bool {
        self.0[0] != 0.0 || self.0[1] != 0.0
    }
}

/// An axis on its own: `x`, `y`, `z` or three numbers.
fn axis_only(text: &str) -> Option<[f32; 3]> {
    let words: Vec<&str> = text.split_ascii_whitespace().collect();
    match words[..] {
        [w] => match w.to_ascii_lowercase().as_str() {
            "x" => Some([1.0, 0.0, 0.0]),
            "y" => Some([0.0, 1.0, 0.0]),
            "z" => Some([0.0, 0.0, 1.0]),
            _ => None,
        },
        [x, y, z] => {
            let v = [x, y, z].map(|n| exact_num::parse_f32(n).ok().filter(|n| n.is_finite()));
            let [Some(x), Some(y), Some(z)] = v else {
                return None;
            };
            (x != 0.0 || y != 0.0 || z != 0.0).then_some([x, y, z])
        }
        _ => None,
    }
}

/// `translate`'s x, y and z: x and y are each a length in px (unitless zero
/// allowed) or a percentage of the node's own border box, and optional z is a
/// length in px. `none` is deliberately not zero: CSS gives the two different
/// containing-block and stacking semantics; `calc()` is refused.
fn translate_parts(text: &str) -> Option<(Vec2, Vec2, f32)> {
    // CSS whitespace is TAB, LF, FF, CR and SPACE; ASCII VT is not included.
    let mut parts = text
        .split(['\t', '\n', '\u{c}', '\r', ' '])
        .filter(|s| !s.is_empty());
    let axis = |token: &str| match token.strip_suffix('%') {
        Some(n) => parse_pixel_length(&format!("{n}px")).map(|p| (0.0, p)),
        None => parse_pixel_length(token).map(|l| (l, 0.0)),
    };
    let (x, px) = axis(parts.next()?)?;
    let (y, py) = parts.next().map_or(Some((0.0, 0.0)), axis)?;
    let z = match parts.next() {
        None => 0.0,
        Some(token) => parse_pixel_length(token)?,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((Vec2 { x, y }, Vec2 { x: px, y: py }, z))
}

/// `translate`'s x and y as `(lengths, percentages)`.
pub fn translate(text: &str) -> Option<(Vec2, Vec2)> {
    let (px, pct, _) = translate_parts(text)?;
    Some((px, pct))
}

/// `translate`'s z: its third length, 0 when it has two or fewer, validating
/// x and y with the same reader as [`translate`].
pub fn translate_z(text: &str) -> Option<f32> {
    let (_, _, z) = translate_parts(text)?;
    Some(z)
}

/// `perspective`: `none` (0) or a nonnegative length in px.
pub fn perspective(text: &str) -> Option<f32> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    parse_pixel_length(t).filter(|n| *n >= 0.0)
}

/// `font-stretch` (CSS Fonts 4 §2.4) as a percentage of normal width: a
/// nonnegative `<percentage>` or one of the nine keywords.
pub fn font_stretch(text: &str) -> Option<f32> {
    let t = text.trim();
    if let Some(n) = t.strip_suffix('%') {
        return super::parse_css_number(n)
            .and_then(|_| exact_num::parse_f32(n).ok())
            .filter(|n| n.is_finite() && *n >= 0.0);
    }
    const KEYWORDS: [(&str, f32); 9] = [
        ("ultra-condensed", 50.0),
        ("extra-condensed", 62.5),
        ("condensed", 75.0),
        ("semi-condensed", 87.5),
        ("normal", 100.0),
        ("semi-expanded", 112.5),
        ("expanded", 125.0),
        ("extra-expanded", 150.0),
        ("ultra-expanded", 200.0),
    ];
    KEYWORDS
        .iter()
        .find(|(k, _)| t.eq_ignore_ascii_case(k))
        .map(|(_, v)| *v)
}

/// The `f32` rows that take CSS text or a range of their own (LLP 1077):
/// `rotate`'s angle, `translate`'s z and `perspective` (D8), a symbol's
/// value (D11), `-webkit-text-stroke`'s width (D7) and `font-stretch`
/// (LLP 1019 D8). `None` for any other row, which the plain number parse
/// takes.
#[doc(hidden)]
pub fn f32_row(
    value: &super::StyleValue,
    style: crate::StyleId,
) -> Option<Result<f32, crate::error::StyleValueError>> {
    use super::StyleValue;
    use crate::error::StyleValueError;
    use crate::StyleId;
    let wrong = |expected| Err(StyleValueError::WrongKind { style, expected });
    Some(match (style, value) {
        // A -z axis is z with the angle turned the other way (`RotateAxis`).
        (StyleId::Rotate, StyleValue::Text(t)) => rotate(t)
            .map(|(a, deg)| {
                if a[0] == 0.0 && a[1] == 0.0 && a[2] < 0.0 {
                    -deg
                } else {
                    deg
                }
            })
            .map_or_else(
                || wrong("an angle, and optionally an axis: `x`, `y`, `z` or three numbers"),
                Ok,
            ),
        (StyleId::TranslateZ, StyleValue::Text(t)) => {
            translate_z(t).map_or_else(|| wrong("up to three lengths in px"), Ok)
        }
        // `translate: -50%` has no z.
        (StyleId::TranslateZ, StyleValue::Percent(p)) if p.is_finite() => Ok(0.0),
        (StyleId::Perspective, StyleValue::Text(t)) => {
            perspective(t).map_or_else(|| wrong("`none` or a nonnegative length"), Ok)
        }
        (StyleId::Perspective, StyleValue::Number(n)) if n.is_nan() || *n < 0.0 => {
            wrong("`none` or a nonnegative length")
        }
        (StyleId::SymbolValue, StyleValue::Text(t)) if t.trim().eq_ignore_ascii_case("none") => {
            Ok(-1.0)
        }
        (StyleId::SymbolValue, StyleValue::Number(n)) if (0.0..=1.0).contains(n) || *n == -1.0 => {
            Ok(*n as f32)
        }
        (StyleId::SymbolValue, _) => wrong("`none` or a number from 0 to 1"),
        (StyleId::TextStrokeWidth, StyleValue::Number(n))
            if (*n as f32).is_finite() && *n >= 0.0 =>
        {
            Ok(*n as f32)
        }
        (StyleId::TextStrokeWidth, StyleValue::Text(t)) => super::stroke::parse(t)
            .map(|(w, _)| w)
            .map_err(|reason| StyleValueError::BadTextStroke { style, reason }),
        (StyleId::TextStrokeWidth, _) => wrong("a nonnegative width in px"),
        // @ref LLP 1019 D8 — CSS Fonts 4 §2.4: a nonnegative percentage or a
        // keyword, never a bare number.
        (StyleId::FontStretch, StyleValue::Percent(p)) if (*p as f32).is_finite() && *p >= 0.0 => {
            Ok(*p as f32)
        }
        (StyleId::FontStretch, StyleValue::Text(t)) => font_stretch(t).map_or_else(
            || wrong("a nonnegative percentage or a keyword such as `condensed`"),
            Ok,
        ),
        (StyleId::FontStretch, _) => {
            wrong("a nonnegative percentage or a keyword such as `condensed`")
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_takes_css_forms_and_splits_into_axis_and_angle() {
        assert_eq!(rotate("45deg"), Some(([0.0, 0.0, 1.0], 45.0)));
        assert_eq!(rotate("x 0.25turn"), Some(([1.0, 0.0, 0.0], 90.0)));
        assert_eq!(rotate("30deg y"), Some(([0.0, 1.0, 0.0], 30.0)));
        assert_eq!(rotate("1 1 0 10deg"), Some(([1.0, 1.0, 0.0], 10.0)));
        assert_eq!(rotate("none"), Some(([0.0, 0.0, 1.0], 0.0)));
        assert_eq!(rotate("12"), Some(([0.0, 0.0, 1.0], 12.0)));
        assert_eq!(rotate("w 10deg"), None);
        assert_eq!(rotate("0 0 0 10deg"), None);
        assert_eq!(RotateAxis::parse("y 30deg").unwrap().css(), "y");
        assert!(RotateAxis::parse("y 30deg").unwrap().is_3d());
        // The wire form round-trips, and a -z axis is z (its angle turns).
        for text in ["y 30deg", "1 1 0 10deg", "x 1turn"] {
            let a = RotateAxis::parse(text).unwrap();
            assert_eq!(RotateAxis::parse(&a.css()), Some(a), "{text}");
        }
        assert_eq!(
            RotateAxis::parse("0 0 -1 30deg").unwrap().0,
            [0.0, 0.0, 1.0]
        );
        let mut s = crate::StyleProps::default();
        s.set_dynamic(
            crate::StyleId::Rotate,
            &crate::StyleValue::Text("0 0 -1 30deg".into()),
        )
        .unwrap();
        assert_eq!(s.rotate, -30.0);
        assert_eq!(translate_z("10px 20px 30px"), Some(30.0));
        assert_eq!(translate_z("10px"), Some(0.0));
        assert_eq!(perspective("none"), Some(0.0));
        assert_eq!(perspective("800px"), Some(800.0));
        assert_eq!(perspective("-1px"), None);
    }

    #[test]
    fn translate_z_validates_x_and_y_like_translate() {
        for bad in [
            "bogus",
            "bogus 10px",
            "10px bogus 20px",
            "10px 20px 10%",
            "10px 20px 30px 40px",
            "10px\u{b}20px",
        ] {
            assert_eq!(translate(bad), None, "translate({bad:?})");
            assert_eq!(translate_z(bad), None, "translate_z({bad:?})");
        }
        assert_eq!(translate_z("50% 10px 20px"), Some(20.0));
        assert_eq!(translate_z("0 0 0"), Some(0.0));
        assert_eq!(translate_z("10px\t20px\n30px"), Some(30.0));
    }
}
