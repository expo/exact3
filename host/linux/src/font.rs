//! The panel's bitmap font: its glyph table, and the one line breaker that both layout's
//! measurement and the painter use, so that a measured line is the painted line.
//!
//! The strike is drawn at [`SIZE`] CSS pixels. Another font size is shown at the nearest
//! whole multiple of the strike, never between pixels.

use exact_engine_api::Metrics;
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform, WhiteSpace};

mod table {
    include!(concat!(env!("OUT_DIR"), "/glyphs.rs"));
}

/// The font size the strike is drawn at, in CSS pixels.
pub const SIZE: f32 = 16.0;
/// A line's height at scale one, in pixels.
pub const LINE: u32 = table::LINE;
/// The baseline's distance below a line's top at scale one, in pixels.
pub const ASCENT: u32 = table::ASCENT;

/// The whole multiple of the strike that shows text of `size` CSS pixels.
pub fn scale(size: f32) -> u32 {
    if size.is_finite() {
        ((size / SIZE).round() as u32).max(1)
    } else {
        1
    }
}

/// A character's advance and rows. One the font lacks is drawn as `?`.
pub fn glyph(character: char) -> (u32, &'static [u16]) {
    let index = (character as u32)
        .checked_sub(table::FIRST)
        .map(|i| i as usize);
    let fallback = ('?' as u32 - table::FIRST) as usize;
    let (advance, rows) = &table::GLYPHS[index
        .filter(|&i| i < table::GLYPHS.len())
        .unwrap_or(fallback)];
    (u32::from(*advance), rows)
}

/// The width of `text` on one line at scale one. Each advance ends in a column of spacing,
/// which the last glyph of a line does not need.
pub fn width(text: &str) -> u32 {
    let advances: u32 = text.chars().map(|c| glyph(c).0).sum();
    advances.saturating_sub(1)
}

/// The lines of `text` within `limit` pixels at scale one; no limit breaks only where the
/// text forces a break. A word wider than the limit keeps its own line and overflows it.
pub fn wrap(text: &str, limit: Option<u32>, white_space: WhiteSpace) -> Vec<String> {
    let preserves = matches!(white_space, WhiteSpace::Pre | WhiteSpace::PreWrap);
    let breaks = preserves || white_space == WhiteSpace::PreLine;
    let limit = limit.filter(|_| !matches!(white_space, WhiteSpace::Nowrap | WhiteSpace::Pre));
    let mut lines = Vec::new();
    let paragraphs: Vec<&str> = if breaks {
        text.split('\n').collect()
    } else {
        vec![text]
    };
    for paragraph in paragraphs {
        let mut line = String::new();
        let words: Vec<&str> = if preserves {
            paragraph.split_inclusive(' ').collect()
        } else {
            paragraph.split_ascii_whitespace().collect()
        };
        for word in words {
            let joined = match (preserves, line.is_empty()) {
                (true, _) | (false, true) => format!("{line}{word}"),
                (false, false) => format!("{line} {word}"),
            };
            if limit.is_some_and(|l| width(joined.trim_end()) > l) && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                line.push_str(word);
            } else {
                line = joined;
            }
        }
        lines.push(line);
    }
    lines
}

/// The measurement layout asks for, answered from the same breaker the painter uses.
pub struct Measurer;

impl StyledPlatform for Measurer {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let text: String = request.runs.iter().map(|run| run.text.as_ref()).collect();
        let scale = request
            .runs
            .first()
            .map_or(1, |run| scale(run.style.font_size));
        let limit = match request.width {
            AxisOffer::Definite(width) => Some(pixels(width) / scale),
            AxisOffer::MinContent => Some(0),
            AxisOffer::MaxContent => None,
        };
        let lines = wrap(&text, limit, request.paragraph.white_space);
        let widest = lines
            .iter()
            .map(|line| width(line.trim_end()))
            .max()
            .unwrap_or(0);
        Metrics::new(
            (widest * scale) as f32,
            (lines.len().max(1) as u32 * LINE * scale) as f32,
            (ASCENT * scale) as f32,
        )
    }
}

/// A layout length as whole pixels: layout carries sixty-fourths, and a length a hair
/// under a whole pixel is that pixel.
pub fn pixels(length: f32) -> u32 {
    if length.is_finite() && length > 0.0 {
        length.round() as u32
    } else {
        0
    }
}
