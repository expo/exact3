//! Pure CSS `Dimension`, `StyleValueExt`, and `RowValue` extracted from `kernel/src/style.rs` (LLP 1210.000 D1).

use super::error::StyleValueError;
use super::{
    backdrop::BackdropFilter,
    calc::{self, Comparison},
    color_parse::parse_pixel_length,
    env::{self, Edge, Env, Region, SegmentVar},
    features::FontFeatures,
    grid::{GridPlacement, GridTracks},
    relative,
    shadow::{BoxShadows, TextShadow},
    space, stroke,
    style_value::StyleValue,
    symbols,
    variations::FontVariations,
    viewport::{self, ViewportUnit},
    ColorValue,
};
use crate::{Color, LineHeight, StyleId, Vec2};
use std::borrow::Cow;

/// Largest explicit grid Taffy lays out on one axis.
pub const MAX_GRID_TRACKS: usize = 10_000;

/// A length: automatic, absolute points, a percentage of the parent (0–100),
/// a percentage plus points — CSS's `calc(<p>% + <n>px)`, which the engine
/// resolves against the percentage's basis — or a safe-area inset of the
/// viewport plus points — `env(safe-area-inset-<edge>)` and
/// `calc(env(safe-area-inset-<edge>) + <n>px)`, resolved against the
/// kernel's [`Env`] at layout.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Dimension {
    /// Let the engine decide.
    #[default]
    Auto,
    /// Layout points.
    Points(f32),
    /// Percent of the containing block, authored as 0–100.
    Percent(f32),
    /// Percent of the containing block (0–100) plus points: `calc(50% - 89px)`
    /// is `Calc(50.0, -89.0)`.
    Calc(f32, f32),
    /// The viewport's safe-area inset at an edge, plus points (zero for a
    /// bare `env()`).
    Env(Edge, f32),
    /// A layout region's inset at an edge plus points (LLP 1123 D10; [`env`]).
    Region(Region, Edge, f32),
    /// A viewport segment's length (LLP 1078 D3): `env(viewport-segment-<var>
    /// <x> <y>)`, plus points. Undefined on a viewport with one segment, or
    /// past its grid: the row's initial value then (CSS-ENV-1 §2.3).
    Segment(SegmentVar, u8, u8, f32),
    /// A percentage of a viewport dimension, resolved at layout.
    Viewport(ViewportUnit, f32),
    /// A math function the other forms do not hold exactly: its simplified
    /// calculation tree (CSS Values 4 §10.10), interned, so the row holds a
    /// handle; resolved as `env()` is, or at layout against its basis when
    /// it holds a percentage ([`calc`]).
    Compare(Comparison),
}

impl Dimension {
    /// Whether the value is a finite number (or `Auto`).
    pub fn is_finite(&self) -> bool {
        match self {
            Dimension::Auto | Dimension::Compare(_) => true,
            Dimension::Points(v)
            | Dimension::Percent(v)
            | Dimension::Viewport(_, v)
            | Dimension::Env(_, v)
            | Dimension::Region(_, _, v)
            | Dimension::Segment(_, _, _, v) => v.is_finite(),
            Dimension::Calc(p, v) => p.is_finite() && v.is_finite(),
        }
    }

    /// Whether it resolves against a percentage basis: a percentage, alone
    /// or in a calculation.
    pub fn has_percent(&self) -> bool {
        match self {
            Dimension::Percent(_) | Dimension::Calc(..) => true,
            Dimension::Compare(c) => c.has_percent(),
            _ => false,
        }
    }

    /// A math function as the dimension it simplifies to ([`calc`]), or `None`.
    pub fn parse_calc(text: &str) -> Option<Dimension> {
        calc::parse(text).ok().flatten()
    }

    /// An `env()` length by CSS's grammar, or `None` when the text is not one:
    /// `env(safe-area-inset-<edge>)`, `env(viewport-segment-<var> <x> <y>)`
    /// (LLP 1078 D3), either with a fallback, or a math function
    /// ([`Self::parse_calc`]). An undefined segment without a fallback takes
    /// the row's initial value. A text that names one of the variables
    /// wrongly is `None` too; [`env::parse`] says why.
    pub fn parse_env(text: &str) -> Option<Dimension> {
        env::parse(text)
            .ok()
            .flatten()
            .or_else(|| Self::parse_calc(text))
    }

    /// The points an `env()` length resolves to under `env`; any other
    /// dimension unchanged. A segment length whose segment `env` does not
    /// define is `Auto` — the stand-in for the row's initial value, which
    /// [`StyleProps::to_taffy`] substitutes exactly before lowering.
    pub fn resolve(&self, env: &Env) -> Dimension {
        match self.clone() {
            Dimension::Env(..) | Dimension::Region(..) => env::resolve_inset(self.clone(), env),
            Dimension::Viewport(unit, n) => Dimension::Points(calc::narrow(
                f64::from(unit.basis(env)) * f64::from(n) / 100.0,
            )),
            Dimension::Segment(var, x, y, plus) => env::resolve(var, x, y, plus, env),
            Dimension::Compare(c) if c.undefined(env) => Dimension::Auto,
            Dimension::Compare(c) => match c.substituted(env) {
                // A tree needs a basis only where it reads a percentage,
                // and goes to layout with its local insets in it
                Some(Dimension::Compare(t)) if t == c => match c.value(env, None) {
                    Some(v) => Dimension::Points(v),
                    None => c
                        .localized(env)
                        .map_or(Dimension::Compare(c), |d| d.resolve(env)),
                },
                // A text substituted is the row's value it reads as
                Some(d) => d.resolve(env),
                None => Dimension::Auto,
            },
            other => other,
        }
    }

    /// The points this length is against `basis`, the size its percentage is
    /// a fraction of, under `env`; zero for `auto` or an undefined segment.
    /// What a host that sizes a box itself (a radius, a native control's
    /// padding) reads.
    pub fn at_basis(&self, env: &Env, basis: f32) -> f32 {
        let basis = f64::from(basis);
        match self.resolve(env) {
            Dimension::Points(v) => v,
            Dimension::Percent(p) => calc::narrow(basis * f64::from(p) / 100.0),
            Dimension::Calc(p, x) => calc::narrow(basis * f64::from(p) / 100.0 + f64::from(x)),
            Dimension::Compare(c) => calc::narrow(c.wide(env, Some(basis)).unwrap_or(0.0)),
            _ => 0.0,
        }
    }

    /// Whether this is a segment length `env` does not define (LLP 1078 D3),
    /// or a calculation that reads one or an undefined title-bar area.
    pub fn undefined_segment(&self, env: &Env) -> bool {
        match self {
            Dimension::Segment(_, x, y, _) => env.segment(*x, *y).is_none(),
            Dimension::Compare(c) => c.undefined(env),
            _ => false,
        }
    }
}

/// CSS line-height, preserved through inheritance and resolved per receiving font.

/// A packed RGBA color, `0xRRGGBBAA`.

/// The `transition` row's type: CSS `transition` declarations, owned by
/// `exact-motion` so the evaluator and the kernel share one definition. The
/// kernel owns the bytes (`wire::codec`); the engine owns the semantics.
pub use exact_motion::{link_animations, Animations, Transitions};

pub trait StyleValueExt {
    fn line_height(&self, style: StyleId) -> Result<LineHeight, StyleValueError>;
    fn f32(&self, style: StyleId) -> Result<f32, StyleValueError>;
    fn int(&self, style: StyleId, min: f64, max: f64) -> Result<i64, StyleValueError>;
    fn auto_i32(&self, style: StyleId) -> Result<Option<i32>, StyleValueError>;
    fn css_text(&self, style: StyleId) -> Result<Cow<'_, str>, StyleValueError>;
    fn text(&self, style: StyleId) -> Result<&str, StyleValueError>;
    fn dimension(&self, style: StyleId, admits_auto: bool) -> Result<Dimension, StyleValueError>;
    fn color_value(&self, style: StyleId) -> Result<ColorValue, StyleValueError>;
    fn keyword_color(
        &self,
        style: StyleId,
        keyword: &str,
    ) -> Result<Option<ColorValue>, StyleValueError>;
    fn color(&self, style: StyleId) -> Result<Color, StyleValueError>;
    fn vec2(&self, style: StyleId) -> Result<Vec2, StyleValueError>;
}

impl StyleValueExt for StyleValue<'_> {
    fn line_height(&self, style: StyleId) -> Result<LineHeight, StyleValueError> {
        let value = match self {
            Self::Number(n) if *n >= 0.0 => Some(LineHeight::Number(*n as f32)),
            Self::Text(t) if t.trim().eq_ignore_ascii_case("normal") => Some(LineHeight::Normal),
            Self::Text(t) => t
                .trim()
                .strip_suffix("px")
                .and_then(|n| exact_num::parse_f64(n).ok())
                .filter(|n| *n >= 0.0)
                .map(|n| LineHeight::Length(n as f32)),
            _ => None,
        };
        value
            .filter(|v| v.is_valid())
            .ok_or(StyleValueError::WrongKind {
            style,
            expected:
                "nonnegative finite number, px, rem or em length, or normal (percent unsupported)",
        })
    }

    fn f32(&self, style: StyleId) -> Result<f32, StyleValueError> {
        // @ref LLP 1077 D7, D8, D11 — the rows that take CSS text or a
        // range of their own.
        if let Some(value) = space::f32_row(self, style) {
            return value;
        }
        // @ref LLP 1043.000 §3 D1 — shape-margin is a nonnegative CSS length.
        if style == StyleId::ShapeMargin {
            let value = match self {
                StyleValue::Number(n) => Some(*n as f32),
                StyleValue::Text(s) => s
                    .trim()
                    .strip_suffix("px")
                    .and_then(|s| exact_num::parse_f32(s).ok()),
                _ => None,
            };
            return value.filter(|n| n.is_finite() && *n >= 0.0).ok_or(StyleValueError::WrongKind {
                style, expected: "nonnegative finite length in points/px (percentage shape-margin is not implemented in exact2 v1)",
            });
        }
        // @ref LLP 1053 G3 — a row CSS gives no negative value refuses a
        // negative number, as it refuses a negative length written as text.
        if calc::nonnegative_row(style) {
            return match self {
                StyleValue::Number(n) if (*n as f32).is_finite() && *n >= 0.0 => Ok(*n as f32),
                _ => Err(StyleValueError::WrongKind {
                    style,
                    expected: "nonnegative number",
                }),
            };
        }
        match self {
            StyleValue::Number(n) if (*n as f32).is_finite() => Ok(*n as f32),
            _ => Err(StyleValueError::WrongKind {
                style,
                expected: "number",
            }),
        }
    }

    fn int(&self, style: StyleId, min: f64, max: f64) -> Result<i64, StyleValueError> {
        match self {
            StyleValue::Number(n) if n.is_finite() && n.fract() == 0.0 => {
                if *n < min || *n > max {
                    Err(StyleValueError::OutOfRange { style })
                } else {
                    Ok(*n as i64)
                }
            }
            _ => Err(StyleValueError::WrongKind {
                style,
                expected: "integer",
            }),
        }
    }

    fn auto_i32(&self, style: StyleId) -> Result<Option<i32>, StyleValueError> {
        match self {
            StyleValue::Auto => Ok(None),
            StyleValue::Text(t) if t.trim().eq_ignore_ascii_case("auto") => Ok(None),
            StyleValue::Text(t) => {
                t.trim()
                    .parse()
                    .map(Some)
                    .map_err(|_| StyleValueError::WrongKind {
                        style,
                        expected: "integer or auto",
                    })
            }
            _ => self
                .int(style, i32::MIN as f64, i32::MAX as f64)
                .map(|n| Some(n as i32)),
        }
    }

    /// A CSS-valued row's text: text as given, a number (`aspect-ratio: 2`),
    /// a percentage (`transform-origin: 25%`) or `auto` as CSS spells it.
    fn css_text(&self, style: StyleId) -> Result<Cow<'_, str>, StyleValueError> {
        match self {
            StyleValue::Number(n) => Ok(exact_num::Shortest(*n).to_string().into()),
            StyleValue::Percent(p) => Ok(format!("{}%", exact_num::Shortest(*p)).into()),
            StyleValue::Auto => Ok("auto".into()),
            _ => self.text(style).map(Cow::Borrowed),
        }
    }

    fn text(&self, style: StyleId) -> Result<&str, StyleValueError> {
        match self {
            StyleValue::Text(t) => Ok(t),
            _ => Err(StyleValueError::WrongKind {
                style,
                expected: "text",
            }),
        }
    }

    fn dimension(&self, style: StyleId, admits_auto: bool) -> Result<Dimension, StyleValueError> {
        let value = match self {
            StyleValue::Number(n) if (*n as f32).is_finite() => Ok(Dimension::Points(*n as f32)),
            StyleValue::Percent(p) if (*p as f32).is_finite() => Ok(Dimension::Percent(*p as f32)),
            StyleValue::Auto if admits_auto => Ok(Dimension::Auto),
            StyleValue::Auto => Err(StyleValueError::AutoNotAdmitted { style }),
            // CSS's initial maximum, the unbounded one `auto` already names here (LLP 1102 §3.11).
            StyleValue::Text(t)
                if matches!(style, StyleId::MaxWidth | StyleId::MaxHeight)
                    && t.trim_matches(['\t', '\n', '\u{c}', '\r', ' '])
                        .eq_ignore_ascii_case("none") =>
            {
                Ok(Dimension::Auto)
            }
            // An `env()` with a fallback is substituted before this row's
            // grammar reads the value (CSS Environment Variables 1 §3): held
            // as written, its syntax checked
            StyleValue::Text(t)
                if calc::substitutes(t).map_err(|r| match r {
                    calc::Refused::Env(refusal) => StyleValueError::BadEnv { style, refusal },
                    calc::Refused::Comparison(reason) => {
                        StyleValueError::BadComparison { style, reason }
                    }
                })? =>
            {
                let text = t.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
                // Refuse a text the wire's string cannot carry
                if text.len() > crate::css::wire_codec::MAX_STRING_BYTES as usize {
                    return Err(StyleValueError::BadComparison {
                        style,
                        reason: calc::refusal::TOO_LONG,
                    });
                }
                return Ok(Dimension::Compare(Comparison::substitution(text, style)));
            }
            StyleValue::Text(t) => match calc::parse(t) {
                Err(calc::Refused::Comparison(reason)) => {
                    Err(StyleValueError::BadComparison { style, reason })
                }
                Err(calc::Refused::Env(refusal)) => Err(StyleValueError::BadEnv { style, refusal }),
                Ok(Some(d)) => Ok(Some(d)),
                Ok(None) => env::parse(t).map_err(|refusal| StyleValueError::BadEnv { style, refusal }),
            }?
            .or_else(|| viewport::parse(t))
                .or_else(|| {
                    parse_pixel_length(t.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']))
                        .map(Dimension::Points)
                })
                // CSS's absolute units (96 px to the inch) and a percentage
                // written as text (LLP 1055.000 D4).
                .or_else(|| absolute_length(t.trim_matches(['\t', '\n', '\u{c}', '\r', ' '])))
                .ok_or(StyleValueError::WrongKind {
                    style,
                    expected: "number, px, rem or em length, viewport length (vw/vh/vmin/vmax/svw/svh/lvw/lvh/dvw/dvh), percent, auto, env(safe-area-inset-*), env(viewport-segment-* x y), a calc() of these (+ and - between lengths, * and / by a number), or min()/max()/clamp() of these",
                }),
            _ => Err(StyleValueError::WrongKind {
                style,
                expected: "number, percent, auto, env(safe-area-inset-*), env(viewport-segment-* x y), a calc() of these (+ and - between lengths, * and / by a number), or min()/max()/clamp()",
            }),
        }?;
        // A row CSS gives no percentage refuses one inside a math function
        // too: there is no basis to resolve it against (CSS Values 4 §10.9)
        if style.refuses_percent() && value.has_percent() {
            return Err(StyleValueError::WrongKind {
                style,
                expected: "a length or auto: CSS takes no percentage here, nor one inside calc(), min(), max() or clamp()",
            });
        }
        // CSS clamps a math function to the row's range (CSS Values 4 §9.1)
        let math = matches!(self, StyleValue::Text(t) if calc::names_math(t) && !calc::is_env(t));
        calc::signed(style, value, math)
    }

    /// A colour as a row holds it. `light-dark(a, b)` is the one text a
    /// colour row takes beyond a hex, exactly as `env()` is the one text a
    /// dimension row takes (LLP 1034 D1).
    fn color_value(&self, style: StyleId) -> Result<ColorValue, StyleValueError> {
        if let StyleValue::Text(t) = self {
            if let Some(pair) = ColorValue::parse_light_dark(t) {
                return Ok(pair);
            }
        }
        self.color(style).map(ColorValue::Fixed)
    }

    /// A colour keyword remains distinct from transparent paint.
    fn keyword_color(
        &self,
        style: StyleId,
        keyword: &str,
    ) -> Result<Option<ColorValue>, StyleValueError> {
        match self {
            StyleValue::Auto if keyword == "auto" => Ok(None),
            StyleValue::Text(t) if t.eq_ignore_ascii_case(keyword) => Ok(None),
            // @ref LLP 1077 D7 — a colour, else the shorthand's colour part.
            StyleValue::Text(t) if style == StyleId::TextStrokeColor => {
                self.color_value(style).map(Some).or_else(|_| {
                    stroke::parse(t)
                        .map(|(_, c)| c)
                        .map_err(|reason| StyleValueError::BadTextStroke { style, reason })
                })
            }
            _ => self.color_value(style).map(Some),
        }
    }

    fn color(&self, style: StyleId) -> Result<Color, StyleValueError> {
        match self {
            StyleValue::Number(n)
                if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= u32::MAX as f64 =>
            {
                Ok(Color(*n as u32))
            }
            StyleValue::Text(t) => Color::parse(t).ok_or(StyleValueError::BadColor { style }),
            _ => Err(StyleValueError::WrongKind {
                style,
                expected: "color",
            }),
        }
    }

    fn vec2(&self, style: StyleId) -> Result<Vec2, StyleValueError> {
        match self {
            StyleValue::Vec2(x, y) if x.is_finite() && y.is_finite() => Ok(Vec2 { x: *x, y: *y }),
            StyleValue::Text(t) if style == StyleId::TranslateVelocity => space::velocity(t),
            // @ref LLP 1077 D8 — each row sets its part of translate (lengths, percentages, z).
            StyleValue::Text(t)
                if style == StyleId::Translate || style == StyleId::TranslatePercent =>
            {
                space::translate(t)
                    .map(|(px, pct)| if style == StyleId::Translate { px } else { pct })
                    .ok_or(StyleValueError::WrongKind {
                        style,
                        expected: "one or two lengths in px or percentages of the box (unitless zero allowed)",
                    })
            }
            // `translate: -50%`: one percentage, the x's, which the
            // compiler and the runner pass as a percentage.
            StyleValue::Percent(p)
                if p.is_finite()
                    && (style == StyleId::Translate || style == StyleId::TranslatePercent) =>
            {
                let x = if style == StyleId::Translate { 0.0 } else { *p as f32 };
                Ok(Vec2 { x, y: 0.0 })
            }
            _ => Err(StyleValueError::WrongKind {
                style,
                expected: "vec2",
            }),
        }
    }
}

/// Whether `set_dynamic` reads any text on row `style` besides the CSS-wide
/// keywords [`StyleValue::unsets`] clears a row with. A number row with no
/// text arm (`opacity`, `flex-grow`, `font-weight`) refuses every
/// computed string, where a browser applies one (`opacity: 0.5`), so the
/// compiler refuses a string-typed binding of such a row as it refuses the
/// literal (LLP 1017 P1a). The rows listed are those whose conversion has a
/// text arm: `rem`/`em` and `px` lengths ([`relative`]), SVG's stroke
/// lengths, and the CSS forms [`StyleValue::f32`] reads.
pub fn takes_text(style: StyleId) -> bool {
    use crate::schema::StyleCodec;
    use StyleId::*;
    match style.codec() {
        StyleCodec::F32 => {
            relative::admits_relative(style)
                || matches!(
                    style,
                    StrokeWidth
                        | StrokeDashoffset
                        | Rotate
                        | TranslateZ
                        | Perspective
                        | SymbolValue
                        | TextStrokeWidth
                        | ShapeMargin
                        | FontStretch
                )
        }
        StyleCodec::U16 | StyleCodec::U32 | StyleCodec::I32 => false,
        _ => true,
    }
}

// CSS pixel length or unitless zero, shared by dimensions and translation.
/// A CSS length in an absolute unit (96 px to the inch), or a percentage
/// written as text, with the CSS number grammar `px` lengths use (LLP
/// 1055.000 D4). Unitless text stays refused.
fn absolute_length(token: &str) -> Option<Dimension> {
    let number = |n: &str| parse_pixel_length(&format!("{n}px"));
    if let Some(n) = token.strip_suffix('%') {
        return number(n).map(Dimension::Percent);
    }
    let split = token.len().checked_sub(2)?;
    let (n, unit) = (token.get(..split)?, token.get(split..)?);
    let scale = match unit.to_ascii_lowercase().as_str() {
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        _ => return None,
    };
    number(n).map(|v| Dimension::Points(v * scale))
}

/// One style row's value, read by id — the read-side twin of [`StyleValue`]
/// for consumers that lower rows generically (a web host emitting CSS).
#[derive(Debug, Clone, PartialEq)]
pub enum RowValue<'a> {
    /// CSS line-height, retaining its kind.
    LineHeight(LineHeight),
    /// A validated CSS clipping path.
    ClipPath(&'a crate::css::clip::ClipPath),
    /// CSS shape-outside, resolved after layout (LLP 1043.000 D1).
    ShapeOutside(&'a crate::css::shape_outside::ShapeOutside),
    /// CSS `aspect-ratio` as authored (LLP 1053 G1).
    AspectRatio(&'a crate::css::ratio::AspectRatio),
    /// Ordered invoker-popover flip attempts (LLP 1021 D2).
    PositionTryFallbacks(&'a crate::css::position_try::PositionTryFallbacks),
    /// `-exact-drag-timeline` (LLP 1057.003).
    DragTimeline(&'a crate::css::timeline::DragTimeline),
    /// CSS `animation-timeline` (LLP 1057.003).
    AnimationTimeline(&'a crate::css::timeline::AnimationTimeline),
    /// CSS `animation-range` (LLP 1057.003).
    AnimationRange(&'a crate::css::timeline::AnimationRange),
    /// CSS `timeline-scope` (LLP 1057.003 D4).
    TimelineScope(&'a crate::css::timeline::TimelineScope),
    /// CSS `scroll-timeline-name` or `view-timeline-name` (LLP 1057.003 D5).
    TimelineName(&'a crate::css::timeline::TimelineName),
    /// CSS `view-timeline-inset` (LLP 1057.003 D5).
    ViewTimelineInset(&'a crate::css::timeline::ViewTimelineInset),
    /// SVG paint (LLP 1055 D2).
    Paint(&'a crate::css::svg::Paint),
    /// SVG `stroke-dasharray` (LLP 1055 D2).
    DashArray(&'a crate::css::svg::DashArray),
    /// CSS `transform` on an SVG element (LLP 1055.000 D5).
    Transform(&'a crate::css::svg::TransformList),
    /// CSS `transform-origin` (LLP 1055.000 D5).
    TransformOrigin(&'a crate::css::svg::TransformOrigin),
    /// SVG `paint-order` (LLP 1055.000 D7).
    PaintOrder(&'a crate::css::svg::PaintOrder),
    /// SVG `marker-start`, `marker-mid`, `marker-end` (LLP 1055.000 D9).
    Marker(&'a crate::css::svg::MarkerRef),
    /// CSS `filter` on SVG elements (LLP 1055.000 D14).
    Filter(&'a crate::css::svg::filter::FilterList),
    /// CSS `background-image`: `none` or one gradient (LLP 1066).
    BackgroundImage(&'a crate::css::gradient::BackgroundImage),
    /// CSS `box-shadow`: `none` or a list (LLP 1077 D4).
    BoxShadow(&'a BoxShadows),
    /// CSS `backdrop-filter`, in authored order (LLP 1053.000 D1).
    BackdropFilter(&'a BackdropFilter),
    /// CSS `text-shadow` (LLP 1077 D3).
    TextShadow(&'a TextShadow),
    /// CSS `font-variation-settings` (LLP 1019 D9).
    FontVariations(&'a FontVariations),
    /// CSS `font-feature-settings` (CSS Fonts 4 §6.12).
    FontFeatures(&'a FontFeatures),
    /// CSS `mask-image`: `none` or one gradient (LLP 1077 D2).
    MaskImage(&'a crate::css::gradient::BackgroundImage),
    /// CSS `corner-shape` (LLP 1077 D1).
    CornerShape(&'a crate::css::corner::CornerShape),
    /// CSS `rotate`'s axis (LLP 1077 D8).
    RotateAxis(&'a space::RotateAxis),
    /// A symbol's palette (LLP 1077 D10).
    SymbolPalette(&'a symbols::SymbolPalette),
    /// A dimension.
    Dimension(Dimension),
    /// A number (`f32`, `u8`, `u16`, `u32`, `i32` rows).
    Number(f64),
    /// A colour a row holds: fixed, or a `light-dark()` pair a host resolves
    /// (LLP 1034 D1).
    ColorValue(ColorValue),
    /// Two numbers.
    Vec2(Vec2),
    /// An enum value, by its declared (CSS) name.
    Enum(&'static str),
    /// Grid tracks.
    Tracks(&'a GridTracks),
    /// A grid placement.
    Placement(&'a GridPlacement),
    /// The `transition` row.
    Transitions(&'a Transitions),
    /// The `animation` row (LLP 1055 D5).
    Animations(&'a Animations),
}

use super::StyleProps;
impl StyleProps {
    pub fn env_resolved(&self, env: &Env) -> std::borrow::Cow<'_, StyleProps> {
        if self.has_undefined_segment(env) {
            std::borrow::Cow::Owned(self.with_initial_segments(env))
        } else {
            std::borrow::Cow::Borrowed(self)
        }
    }

    fn has_undefined_segment(&self, env: &Env) -> bool {
        self.mask
            .iter()
            .any(|id| matches!(self.get(id), RowValue::Dimension(d) if d.undefined_segment(env)))
    }

    /// A copy whose undefined segment rows hold the table's defaults.
    fn with_initial_segments(&self, env: &Env) -> StyleProps {
        let defaults = StyleProps::default();
        let mut out = self.clone();
        for id in self.mask.iter() {
            let RowValue::Dimension(d) = self.get(id) else {
                continue;
            };
            if !d.undefined_segment(env) {
                continue;
            }
            let RowValue::Dimension(initial) = defaults.get(id) else {
                continue;
            };
            let value = match initial {
                Dimension::Auto => StyleValue::Auto,
                Dimension::Percent(p) => StyleValue::Percent(f64::from(p)),
                Dimension::Points(v) => StyleValue::Number(f64::from(v)),
                _ => StyleValue::Number(0.0),
            };
            // The default fits its own row; nothing to refuse.
            let _ = out.set_dynamic(id, &value);
        }
        out
    }
}

impl StyleProps {
    pub fn clear_authored(&mut self, cleared: crate::StyleMask, authored: bool) {
        self.clear(cleared);
        if authored {
            self.written = self.written.union(cleared);
        }
    }
}
