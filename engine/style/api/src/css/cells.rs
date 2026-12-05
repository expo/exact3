//! A terminal's cell units, `ch` and `lh` (CSS Values 4 §6.1), at a fixed
//! cell: one column is 8 px and one row 16 px.
//!
//! In a monospace face at a fixed line height, `1ch × 1lh` is one terminal
//! cell, so a terminal entry writes its lengths in them (LLP 1101 D3). The
//! layout space keeps a 1:2 cell, whatever the physical terminal's, so a
//! length in cells lands exactly on the grid and aspect ratios stay square.
//! The terminal host snaps everything else to it.
//! @ref LLP 1101 D3

use crate::css::error::StyleValueError;
use crate::css::relative::admits_relative;
use crate::css::StyleValue;
use crate::css::{Dimension, Env};
use crate::schema::{StyleCodec, StyleId};

/// One column, in layout pixels.
pub const COLUMN: f32 = 8.0;
/// One row, in layout pixels.
pub const ROW: f32 = 16.0;

/// Each side's border as it occupies space in a terminal: a drawn side is
/// one cell — a row on top and bottom, a column on the sides — whatever
/// width was written (LLP 1101 §4, a declared deviation). Applied only
/// under a kernel's terminal border rule ([`crate::css::Env::cell_borders`]).
pub fn border(widths: [f32; 4]) -> [f32; 4] {
    let cell = [ROW, COLUMN, ROW, COLUMN];
    std::array::from_fn(|i| if widths[i] > 0.0 { cell[i] } else { 0.0 })
}

/// A space (a padding, margin or gap) of `px` as a terminal lays it out,
/// whole cells of `cell` (a [`ROW`] down, a [`COLUMN`] across): to the
/// nearest, a tie toward zero, so half a cell of space is none (LLP 1101 §4,
/// a declared deviation beside [`border`]; LLP 1121 stage 11 (c)). Applied
/// only under a kernel's terminal space rule ([`crate::css::Env::cell_spaces`]).
pub fn space(px: f32, cell: f32) -> f32 {
    // In f64, so a length already whole cells keeps every one of them.
    let n = ((f64::from(px) / f64::from(cell)).abs() - 0.5)
        .ceil()
        .max(0.0);
    match n == 0.0 {
        true => 0.0,
        false => ((n * f64::from(cell)) as f32).copysign(px),
    }
}

/// A gap of `px` points under `env`'s terminal space rule ([`space`]).
pub fn gap(env: &Env, px: f32, cell: f32) -> f32 {
    match env.cell_spaces {
        true => space(px, cell),
        false => px,
    }
}

impl Dimension {
    /// A space (padding, margin, gap) under `env`'s terminal space rule: a
    /// length that resolves to points is whole cells of `cell` on its axis
    /// ([`space`]); a percentage or a `calc()` with one is as it is.
    pub fn spaced(&self, env: &Env, cell: f32) -> Dimension {
        match (env.cell_spaces, self.resolve(env)) {
            // (A calc() whose percentage is 0 is points on every basis.)
            (true, Dimension::Points(v)) => Dimension::Points(space(v, cell)),
            (true, Dimension::Calc(0.0, v)) => Dimension::Points(space(v, cell)),
            // A tree whose percentages count for nothing (`0%`), the same on
            // any basis, is points too.
            (true, Dimension::Compare(c)) => {
                match (c.value(env, Some(0.0)), c.value(env, Some(1e4))) {
                    (Some(a), Some(b)) if a == b => Dimension::Points(space(a, cell)),
                    _ => self.clone(),
                }
            }
            _ => self.clone(),
        }
    }
}

/// `<number>ch` or `<number>lh` in pixels, or `None` when the text is neither.
pub fn parse(text: &str) -> Option<f32> {
    let t = text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']);
    let suffix = t.get(t.len().saturating_sub(2)..)?;
    let scale = if suffix.eq_ignore_ascii_case("ch") {
        COLUMN
    } else if suffix.eq_ignore_ascii_case("lh") {
        ROW
    } else {
        return None;
    };
    let number = &t[..t.len() - 2];
    let n = super::parse_pixel_length(&format!("{number}px"))?;
    (!number.is_empty() && n.is_finite()).then_some(n * scale)
}

/// The row's value in pixels when `value` is in cells, refused where the row
/// admits no length or no negative one.
pub fn of(id: StyleId, value: &StyleValue) -> Result<Option<StyleValue<'static>>, StyleValueError> {
    let StyleValue::Text(text) = value else {
        return Ok(None);
    };
    let Some(px) = parse(text) else {
        return Ok(None);
    };
    if !admits_relative(id) {
        return Err(StyleValueError::WrongKind {
            style: id,
            expected: if super::relative::pixels_only(id) {
                "px: `ch` and `lh` are not built on this row"
            } else {
                "no length: `ch` and `lh` are lengths"
            },
        });
    }
    if px < 0.0 && crate::css::calc::nonnegative_row(id) {
        return Err(StyleValueError::WrongKind {
            style: id,
            expected: "a nonnegative length",
        });
    }
    Ok(Some(if id.codec() == StyleCodec::LineHeight {
        StyleValue::Text(format!("{}px", exact_num::Shortest(px as f64)).into())
    } else {
        StyleValue::Number(px as f64)
    }))
}
