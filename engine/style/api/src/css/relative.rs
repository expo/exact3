//! Pure CSS font-relative/viewport lengths, text style ramps, and named platform lengths (LLP 1210.000 D1).

use crate::{StyleCodec, StyleId};

/// Largest layout magnitude admitted by CSS math functions.
pub const LARGEST: f64 = 33_554_432.0;

/// Whether CSS refuses negative lengths on this style row.
pub fn nonnegative_row(style: crate::StyleId) -> bool {
    use crate::StyleId::*;
    matches!(
        style,
        Width
            | Height
            | MinWidth
            | MinHeight
            | MaxWidth
            | MaxHeight
            | FlexBasis
            | ColumnWidth
            | PaddingTop
            | PaddingRight
            | PaddingBottom
            | PaddingLeft
            | FlexGrow
            | FlexShrink
            | RowGap
            | ColumnGap
            | ColumnRuleWidth
            | BorderWidthTop
            | BorderWidthRight
            | BorderWidthBottom
            | BorderWidthLeft
            | BorderRadiusTopLeft
            | BorderRadiusTopRight
            | BorderRadiusBottomRight
            | BorderRadiusBottomLeft
            | BorderSpacing
            | FontSize
            | LineHeight
            | ShapeMargin
            | StrokeWidth
            | HitSlopTop
            | HitSlopRight
            | HitSlopBottom
            | HitSlopLeft
            | ScrollPaddingTop
            | ScrollPaddingRight
            | ScrollPaddingBottom
            | ScrollPaddingLeft
            | R
            | Rx
            | Ry
    )
}

/// CSS's initial root font size: `medium`, 16 px.
pub const MEDIUM: f32 = 16.0;

/// The basis a relative length multiplies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    /// The root element's font size.
    Rem,
    /// One percent of a viewport dimension (CSS Values 4 §6.1.2).
    Viewport(super::ViewportUnit),
    /// The element's font size (for `font-size`, the parent's).
    Em,
    /// A platform text style's size at the root font size, by its id in
    /// [`crate::TEXT_STYLES`]; only a `font-size` is one.
    TextStyle(u8),
    /// One device pixel (`-exact-hairline`): 1 px over the display's scale.
    Hairline,
    /// A length ramp's length at the root font size, by its index in
    /// [`crate::LENGTH_RAMPS`] (LLP 1137): a platform metric that grows with
    /// the text size as a text style does.
    Ramp(u8),
    /// `min(<text style>, <length>)` on a `font-size`: the style's size at
    /// the root font size, at most the row's number of pixels, as UIKit's
    /// `UIFontMetrics.scaledFont(for:maximumPointSize:)` caps one (a
    /// calendar's day numbers stop growing at AX1, where seven columns of two
    /// digits still fit). The one unit whose number is no factor ([`Unit::px`]).
    TextStyleAtMost(u8),
}

impl Unit {
    /// The pixels one of this unit is, given the root's and the
    /// reference (the parent's or the element's) font size, and the pixels
    /// one device pixel is ([`device_pixel`]), and the viewport environment.
    pub fn basis(
        self,
        root: f32,
        reference: f32,
        device: f32,
        env: &impl super::ViewportDimensions,
    ) -> f32 {
        match self {
            Unit::Rem => root,
            Unit::Viewport(unit) => unit.basis(env) / 100.0,
            Unit::Em => reference,
            Unit::TextStyle(id) => text_style_size(id, root),
            Unit::Hairline => device,
            Unit::Ramp(id) => crate::LENGTH_RAMPS
                .get(usize::from(id))
                .map_or(0.0, |(_, sizes)| ramp(sizes, root)),
            Unit::TextStyleAtMost(id) => text_style_size(id, root),
        }
    }

    /// A capped text style as the web writes it: the style's `rem` at CSS's
    /// `medium`, held to the cap by the browser's `min()`.
    pub fn capped_css(self, n: f32) -> String {
        let rem = self.basis(MEDIUM, MEDIUM, 1.0, &(0.0_f32, 0.0_f32)) / MEDIUM;
        format!(
            "min({}rem, {}px)",
            exact_num::Shortest(f64::from(rem)),
            exact_num::Shortest(f64::from(n))
        )
    }

    /// The pixels `n` of this unit is: `n` times [`Unit::basis`], or for a
    /// capped text style, the style's size held to `n`.
    pub fn px(
        self,
        n: f32,
        root: f32,
        reference: f32,
        device: f32,
        env: &impl super::ViewportDimensions,
    ) -> f32 {
        match self {
            Unit::TextStyleAtMost(_) => self.basis(root, reference, device, env).min(n),
            _ => n * self.basis(root, reference, device, env),
        }
    }
}

/// The pixels one device pixel is on a display of `scale` device pixels a
/// px: what a hairline resolves to.
pub fn device_pixel(scale: f32) -> f32 {
    1.0 / scale
}

/// A named length's unit by its written name, `-exact-<name>` of the
/// schema's `lengths`, ASCII case-insensitively, as CSS matches keywords.
/// @ref LLP 1115.000 D10.3
pub fn named_length(name: &str) -> Option<Unit> {
    let name = name.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    let exact = name
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("-exact-"))
        .map(|_| &name[7..])?;
    if crate::NAMED_LENGTHS
        .iter()
        .any(|n| exact.eq_ignore_ascii_case(n))
    {
        return Some(Unit::Hairline);
    }
    crate::LENGTH_RAMPS
        .iter()
        .position(|(n, _)| exact.eq_ignore_ascii_case(n))
        .map(|i| Unit::Ramp(i as u8))
}

/// A text style's id by its written name: `-exact-<name>` or its WebKit
/// alias, ASCII case-insensitively, as CSS matches keywords. An Exact role's
/// trailing number may follow a hyphen: `-exact-title-1` is `-exact-title1`.
/// @ref LLP 1115 D3, LLP 1116.007 D3.2
pub fn text_style(name: &str) -> Option<u8> {
    let name = name.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    let exact = name
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("-exact-"))
        .map(|_| &name[7..]);
    crate::TEXT_STYLES
        .iter()
        .position(|s| {
            exact.is_some_and(|n| same_role(n, s.name))
                || (!s.alias.is_empty() && name.eq_ignore_ascii_case(s.alias))
        })
        .map(|i| i as u8)
}

/// Whether `written` is the role `name`, or `name` with a hyphen before its
/// last digit (`title-1` for `title1`).
fn same_role(written: &str, name: &str) -> bool {
    written.eq_ignore_ascii_case(name)
        || written.rsplit_once('-').is_some_and(|(stem, number)| {
            number.len() == 1
                && name.len() == stem.len() + 1
                && name.ends_with(number)
                && name.as_bytes()[..stem.len()].eq_ignore_ascii_case(stem.as_bytes())
        })
}

/// The index of `column` among a text style's columns (the metric table's).
pub fn column_index(column: super::metrics::Column) -> usize {
    use super::metrics::Column;
    match column {
        // Android's type is the device's reported ramp, never a table's
        // (LLP 1115.001.001 D2.5): its look reads the web's until that lands.
        Column::Web | Column::Material | Column::Terminal => 0,
        Column::Ios => 1,
        Column::Mac => 2,
        Column::Neutral => 3,
    }
}

/// Text style `id`'s weight in `column`, CSS's number (LLP 1115.000 D12.2).
pub fn text_style_weight(id: u8, column: super::metrics::Column) -> u16 {
    crate::TEXT_STYLES
        .get(usize::from(id))
        .map_or(400, |s| s.weights[column_index(column)])
}

/// Text style `id`'s leading in `column`: a line height over its size, or
/// `normal`, the face's own (LLP 1115.000 D12.2).
pub fn text_style_leading(id: u8, column: super::metrics::Column) -> crate::LineHeight {
    crate::TEXT_STYLES
        .get(usize::from(id))
        .and_then(|s| s.leadings[column_index(column)])
        .map_or(crate::LineHeight::Normal, crate::LineHeight::Number)
}

/// The size of text style `id` where the root font size is `root`: the
/// schema's ramp read at `root` (LLP 1115 D3). Between two of its body
/// sizes it interpolates; below the first or above the last, the nearest
/// row scales with the root.
pub fn text_style_size(id: u8, root: f32) -> f32 {
    crate::TEXT_STYLES
        .get(usize::from(id))
        .map_or(root, |style| ramp(style.sizes, root))
}

/// A ramp of sizes, one per [`crate::TEXT_STYLE_BODIES`] body size, read
/// where the root font size is `root`: between two body sizes it
/// interpolates; below the first or above the last, the nearest size scales
/// with the root.
fn ramp(sizes: &[f32], root: f32) -> f32 {
    let bodies = crate::TEXT_STYLE_BODIES;
    let last = bodies.len() - 1;
    if root <= bodies[0] {
        return sizes[0] * root / bodies[0];
    }
    if root >= bodies[last] {
        return sizes[last] * root / bodies[last];
    }
    let i = bodies.iter().position(|&b| b >= root).unwrap_or(last);
    let (b0, b1) = (bodies[i - 1], bodies[i]);
    let t = (root - b0) / (b1 - b0);
    sizes[i - 1] + (sizes[i] - sizes[i - 1]) * t
}

/// The rows of one style authored as relative lengths, with the factor written.
/// Empty — no allocation — for every style that uses none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Relative(pub Vec<(StyleId, Unit, f32)>);

impl Relative {
    /// Whether no row is relative.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The row's relative length, if it has one.
    pub fn get(&self, id: StyleId) -> Option<(Unit, f32)> {
        self.0
            .iter()
            .find(|(row, ..)| *row == id)
            .map(|(_, unit, n)| (*unit, *n))
    }

    /// Every relative row, in row order.
    pub fn iter(&self) -> impl Iterator<Item = (StyleId, Unit, f32)> + '_ {
        self.0.iter().copied()
    }

    /// Set or remove the row's relative length.
    pub fn put(&mut self, id: StyleId, value: Option<(Unit, f32)>) {
        let at = self.0.iter().position(|(row, ..)| *row >= id);
        let here = at.is_some_and(|i| self.0[i].0 == id);
        match (value, at) {
            (Some((unit, n)), Some(i)) if here => self.0[i] = (id, unit, n),
            (Some((unit, n)), Some(i)) => self.0.insert(i, (id, unit, n)),
            (Some((unit, n)), None) => self.0.push((id, unit, n)),
            (None, Some(i)) if here => {
                self.0.remove(i);
            }
            (None, _) => {}
        }
    }

    /// Take `from`'s relative lengths for the rows in `mask`, as the rows
    /// themselves are copied.
    pub fn copy(&mut self, from: &Relative, mask: crate::StyleMask) {
        if self.0.is_empty() && from.0.is_empty() {
            return;
        }
        self.0.retain(|(row, ..)| !mask.has(*row));
        for (row, unit, n) in &from.0 {
            if mask.has(*row) {
                self.put(*row, Some((*unit, *n)));
            }
        }
    }

    /// The bytes that tell two styles' relative rows apart, for sharing.
    pub fn encode(&self, out: &mut Vec<u8>) {
        for (row, unit, n) in &self.0 {
            out.extend_from_slice(&row.bit().to_le_bytes());
            match unit {
                Unit::Rem => out.push(0),
                Unit::Viewport(unit) => out.extend_from_slice(&[6, *unit as u8]),
                Unit::Em => out.push(1),
                Unit::TextStyle(id) => out.extend_from_slice(&[2, *id]),
                Unit::Hairline => out.push(3),
                Unit::Ramp(id) => out.extend_from_slice(&[4, *id]),
                Unit::TextStyleAtMost(id) => out.extend_from_slice(&[5, *id]),
            }
            out.extend_from_slice(&n.to_bits().to_le_bytes());
        }
    }
}

/// Whether CSS admits a length on this row: every
/// dimension row, `line-height`, and the pixel rows below. Which of them
/// refuse a negative length is [`nonnegative_row`]'s to say.
pub fn admits_relative(id: StyleId) -> bool {
    use StyleId::*;
    matches!(id.codec(), StyleCodec::Dimension | StyleCodec::LineHeight)
        || matches!(
            id,
            FontSize
                | LetterSpacing
                | TextIndent
                | RowGap
                | ColumnGap
                | BorderWidthTop
                | BorderWidthRight
                | BorderWidthBottom
                | BorderWidthLeft
                | ShapeMargin
                | BorderSpacing
        )
}

/// A length row that takes `px` and no relative unit yet.
pub fn pixels_only(id: StyleId) -> bool {
    use StyleId::*;
    matches!(
        id,
        StrokeWidth | StrokeDashoffset | TranslateZ | Perspective | TextStrokeWidth
    )
}

/// A font-relative or viewport length, a text style, or a named platform length.
pub fn parse(text: &str) -> Option<(Unit, f32)> {
    if let Some(id) = text_style(text) {
        return Some((Unit::TextStyle(id), 1.0));
    }
    if let Some(capped) = text_style_at_most(text) {
        return Some(capped);
    }
    if let Some(unit) = named_length(text) {
        return Some((unit, 1.0));
    }
    let t = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    if let Some((unit, n)) = super::viewport::parse_unit(t) {
        return Some((Unit::Viewport(unit), n));
    }
    let suffix = t.get(t.len().saturating_sub(3)..)?;
    let (unit, number) = if suffix.eq_ignore_ascii_case("rem") {
        (Unit::Rem, &t[..t.len() - 3])
    } else if suffix
        .get(suffix.len().saturating_sub(2)..)
        .is_some_and(|s| s.eq_ignore_ascii_case("em"))
    {
        (Unit::Em, &t[..t.len() - 2])
    } else {
        return None;
    };
    // A number with no sign or digit before the unit (`rem`, `-em`) is none.
    let n = super::color_parse::parse_pixel_length(&format!("{number}px"))?;
    (!number.is_empty() && n.is_finite()).then_some((unit, n))
}

/// `min(<text style>, <px length>)`, in either order: a capped text style.
pub fn text_style_at_most(text: &str) -> Option<(Unit, f32)> {
    let t = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    t.get(..4).filter(|h| h.eq_ignore_ascii_case("min("))?;
    let args = t[4..].strip_suffix(')')?;
    let (a, b) = args.split_once(',')?;
    let (a, b) = (a.trim(), b.trim());
    let (style, cap) = match (text_style(a), text_style(b)) {
        (Some(id), None) => (id, b),
        (None, Some(id)) => (id, a),
        _ => return None,
    };
    let px = super::color_parse::parse_pixel_length(cap)?;
    (px.is_finite() && px > 0.0).then_some((Unit::TextStyleAtMost(style), px))
}

// --- Extracted from kernel/src/style/relative.rs ---
// CSS's font-relative and viewport lengths (CSS Values 4 §6.1), a
// platform text style as a `font-size` (`-exact-title1`, LLP 1115 D3), and
// the hairline, one device pixel (`-exact-hairline`, LLP 1115.000 D10.3).
//
// A row authored as `1.5rem` or `0.8em` keeps what was written here, beside
// the row, and the row itself always holds the pixels it resolves to — what
// CSS calls the computed value. Layout, measurement and native paint read
// those pixels. Live web CSS keeps authored `em` and viewport units and writes
// `rem` as pixels; the JS target's CSS keeps all three
// (`exact_web::css::css_text_relative`). SVG
// geometry attributes on both targets keep authored `em` and `rem` for the
// browser to resolve. The kernel resolves relative rows at the end of a
// commit only when their inputs change: style, ancestry, inherited or control
// font, root font size, display scale, or viewport basis. Parents resolve before children
// ([`crate::txn`]).
// `rem` resolves against the root font size the host sets
// ([`crate::Kernel::set_root_font_size`]), `em` against the element's own
// computed `font-size` — and, for `font-size` itself, against the parent's,
// as CSS says. `px` never scales. A text style is the platform's size for it
// at the root font size (the platform's body size): the schema's ramp,
// [`text_style_size`]. A hairline is 1 px over the display's scale, which
// the host sets as it sets the root font size
// ([`crate::Kernel::set_display_scale`]) and which is 1 until it does: a
// layout input, so a hairline border is one device pixel in layout and in
// paint on every host, where an authored `0.5` is one only at 2x.
// @ref LLP 1069.000 D3
// @ref LLP 1115.000 D10.3

use crate::css::error::StyleValueError;
use crate::css::StyleProps;
use crate::css::StyleValue;

pub mod wire;

/// The row's relative length when `value` is one, refused when the row
/// admits no length or no negative one.
pub fn of(id: StyleId, value: &StyleValue) -> Result<Option<(Unit, f32)>, StyleValueError> {
    let StyleValue::Text(text) = value else {
        return Ok(None);
    };
    let Some((unit, n)) = parse(text) else {
        return Ok(None);
    };
    if matches!(unit, Unit::TextStyle(_) | Unit::TextStyleAtMost(_)) && id != StyleId::FontSize {
        return Err(StyleValueError::WrongKind {
            style: id,
            expected: "a length: a text style is a `font-size`",
        });
    }
    if matches!(unit, Unit::Hairline | Unit::Ramp(_))
        && matches!(id, StyleId::FontSize | StyleId::LineHeight)
    {
        return Err(StyleValueError::WrongKind {
            style: id,
            expected: "a size of text: `-exact-hairline` is a width",
        });
    }
    if matches!(unit, Unit::Viewport(_)) && id.codec() == StyleCodec::Dimension {
        return Ok(None);
    }
    if !admits_relative(id) {
        return Err(StyleValueError::WrongKind {
            style: id,
            expected: if pixels_only(id) {
                "px: relative units are not built on this row"
            } else {
                "no length: relative units are lengths"
            },
        });
    }
    if n < 0.0 && nonnegative_row(id) {
        return Err(StyleValueError::WrongKind {
            style: id,
            expected: "a nonnegative length",
        });
    }
    Ok(Some((unit, n)))
}

/// A `<number>px` text on a pixel row that reads a bare number as pixels
/// (`font-size="14px"`, `letter-spacing="0.5px"`): the number, as CSS takes
/// both spellings (LLP 1102 §3.10). A dimension or line-height row reads its
/// own text; any other row is left to its conversion, which refuses it. A
/// negative length on a row CSS refuses one on is refused, as `rem` is.
pub fn pixels_text(
    id: StyleId,
    value: &StyleValue,
) -> Result<Option<StyleValue<'static>>, StyleValueError> {
    let StyleValue::Text(text) = value else {
        return Ok(None);
    };
    // SVG's stroke lengths read a bare number as pixels too, and CSS takes `2px` there.
    let stroke = matches!(id, StyleId::StrokeWidth | StyleId::StrokeDashoffset);
    if matches!(id.codec(), StyleCodec::Dimension | StyleCodec::LineHeight)
        || !(admits_relative(id) || stroke)
    {
        return Ok(None);
    }
    let t = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    let px = t.len() > 2
        && t.get(t.len() - 2..)
            .is_some_and(|u| u.eq_ignore_ascii_case("px"));
    let Some(n) = super::parse_pixel_length(t).filter(|_| px) else {
        return Ok(None);
    };
    if n < 0.0 && nonnegative_row(id) {
        return Err(StyleValueError::WrongKind {
            style: id,
            expected: "a nonnegative length",
        });
    }
    Ok(Some(StyleValue::Number(n as f64)))
}

/// CSS's unitless zero, a length (CSS Values 4 §6.1), on a pixel row: the
/// number 0, which the row's codec reads. A computed shorthand's side is
/// one (`border-width=`${w}px 0``). Not `line-height`, whose bare number
/// is a multiplier.
fn unitless_zero(id: StyleId, value: &StyleValue) -> Option<StyleValue<'static>> {
    let StyleValue::Text(text) = value else {
        return None;
    };
    let stroke = matches!(id, StyleId::StrokeWidth | StyleId::StrokeDashoffset);
    if id.codec() == StyleCodec::LineHeight || !(admits_relative(id) || stroke) {
        return None;
    }
    let n = exact_num::parse_f64(text.trim_matches(['\t', '\n', '\u{c}', '\r', ' '])).ok()?;
    (n == 0.0).then_some(StyleValue::Number(0.0))
}

type PreparedLength = (Option<(Unit, f32)>, Option<StyleValue<'static>>);

/// Dispatch a length by its final byte, after CSS whitespace. Viewport units
/// share final bytes with cell and pixel lengths, so those try both parsers.
pub fn prepare(id: StyleId, value: &StyleValue) -> Result<PreparedLength, StyleValueError> {
    // A text style is a keyword, so no last byte tells it: every name and
    // alias begins `-` (LLP 1115 D3), which only a negative length shares.
    if let StyleValue::Text(text) = value {
        let dashed = text
            .trim_start_matches(['\t', '\n', '\u{c}', '\r', ' '])
            .starts_with('-');
        if (dashed && (text_style(text).is_some() || named_length(text).is_some()))
            || text_style_at_most(text).is_some()
        {
            let relative = of(id, value)?;
            return Ok((relative, relative.map(|r| provisional(id, r))));
        }
    }
    let last = match value {
        StyleValue::Text(text) => text
            .trim_end_matches(['\t', '\n', '\u{c}', '\r', ' '])
            .as_bytes()
            .last()
            .copied(),
        _ => None,
    };
    match last {
        Some(b'm' | b'M' | b'w' | b'W' | b'n' | b'N') => {
            let relative = of(id, value)?;
            Ok((relative, relative.map(|r| provisional(id, r))))
        }
        Some(b'h' | b'H') => {
            let relative = of(id, value)?;
            let converted = match relative {
                Some(r) => Some(provisional(id, r)),
                None => super::cells::of(id, value)?,
            };
            Ok((relative, converted))
        }
        Some(b'x' | b'X') => {
            let relative = of(id, value)?;
            let converted = match relative {
                Some(r) => Some(provisional(id, r)),
                None => pixels_text(id, value)?,
            };
            Ok((relative, converted))
        }
        Some(b'0'..=b'9' | b'.') => Ok((None, unitless_zero(id, value))),
        _ => Ok((None, None)),
    }
}

/// What the row holds until the kernel resolves it: the length at CSS's
/// initial font size and an unset viewport, in the form the row's codec reads as pixels.
pub fn provisional(id: StyleId, (unit, n): (Unit, f32)) -> StyleValue<'static> {
    pixels(
        id,
        unit.px(n, MEDIUM, MEDIUM, 1.0, &crate::css::Env::default()),
    )
}

fn pixels(id: StyleId, px: f32) -> StyleValue<'static> {
    if id.codec() == StyleCodec::LineHeight {
        StyleValue::Text(format!("{}px", exact_num::Shortest(px as f64)).into())
    } else {
        StyleValue::Number(px as f64)
    }
}

impl StyleProps {
    /// Write the pixels a relative row resolves to, keeping it relative.
    /// `false` when the row already held them.
    pub fn set_resolved(&mut self, id: StyleId, px: f32) -> bool {
        let mut patch = StyleProps::default();
        // A resolved length the row refuses (an overflow to infinity) leaves
        // the row as it was.
        if patch.set_dynamic(id, &pixels(id, px)).is_err()
            || (self.mask.has(id) && self.get(id) == patch.get(id))
        {
            return false;
        }
        let keep = self.relative.get(id);
        self.copy_rows(&patch, crate::StyleMask::of(id));
        self.relative.put(id, keep);
        true
    }
}
