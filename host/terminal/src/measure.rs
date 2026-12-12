//! Text measurement and wrapping in character cells (LLP 1211 D2).
//!
//! One wrap function drives both [`CellPlatform`] (layout) and the cell painter so
//! measured heights, painted lines, caret positions, and inline link hits agree
//! identically. Definite offered widths are floored to whole columns (`8.0` px)
//! before wrapping so flex/percentage rounding cannot disagree with cell painting.

use crate::{COLUMN, ROW};
use exact_engine_api::Metrics;
use exact_scene::text::{AxisOffer, Measurement, StyledPlatform};
use smol_str::SmolStr;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// One grapheme cluster on a laid-out line, with its byte offset in the source string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glyph {
    /// The grapheme cluster text.
    pub text: SmolStr,
    /// Terminal display columns occupied (1 or 2).
    pub cols: usize,
    /// Byte offset of this cluster in the source text.
    pub byte_start: usize,
    /// Byte end offset (exclusive) in the source text.
    pub byte_end: usize,
}

/// One laid-out line of grapheme clusters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub glyphs: Vec<Glyph>,
}

impl Line {
    /// Total display columns occupied by this line.
    pub fn cols(&self) -> usize {
        self.glyphs.iter().map(|g| g.cols).sum()
    }
}

/// Whole terminal columns held by a layout pixel width, forgiving float noise.
pub fn columns(px: f32) -> usize {
    ((px / COLUMN) + 0.01).floor().max(0.0) as usize
}

/// Display width of a single grapheme cluster in terminal columns.
pub fn cluster_cols(g: &str) -> usize {
    if g == "\n" || g == "\r" || g == "\r\n" {
        return 0;
    }
    if g == "\t" {
        return 4;
    }
    if g.chars().any(|c| c.is_control()) {
        return 0;
    }
    let w = UnicodeWidthStr::width(g);
    if w > 0 {
        w.min(2)
    } else if g.chars().any(|c| !c.is_control() && c as u32 >= 0x1F300) {
        2
    } else {
        0
    }
}

/// Wrap `text` into terminal lines under `max_cols` (`None` = unwrapped).
/// When `preserve_ws` is true (`pre` / `pre-wrap`), leading/trailing spaces are kept;
/// otherwise runs of spaces collapse at wrap boundaries.
pub fn wrap_text(text: &str, max_cols: Option<usize>, preserve_ws: bool) -> Vec<Line> {
    rows(text, max_cols, preserve_ws)
        .map(|(start, row, _)| Line {
            glyphs: glyphs(start, row).collect(),
        })
        .collect()
}

pub(crate) fn glyphs(start: usize, row: &str) -> impl Iterator<Item = Glyph> + '_ {
    row.grapheme_indices(true).filter_map(move |(i, g)| {
        let cols = cluster_cols(g);
        (cols != 0).then(|| Glyph {
            text: if g == "\t" { "    ".into() } else { g.into() },
            cols,
            byte_start: start + i,
            byte_end: start + i + g.len(),
        })
    })
}

// Measure spans without building glyphs. Only a painted row needs owned text.
pub(crate) fn rows(
    text: &str,
    max_cols: Option<usize>,
    preserve_ws: bool,
) -> impl Iterator<Item = (usize, &str, usize)> {
    let limit = max_cols.unwrap_or(usize::MAX).max(1);
    let trim = max_cols.is_some() && !preserve_ws;
    let mut offset = 0;
    text.split('\n').flat_map(move |raw| {
        let base = offset;
        offset += raw.len() + 1;
        // LF has already been split out, so each ASCII byte is a cluster.
        let ascii = raw.is_ascii();
        let mut next_row = Some(0);
        std::iter::from_fn(move || {
            let mut start = next_row.take()?;
            let first = start == 0;
            let mut cols = 0;
            let mut ink = (start, 0);
            let mut space = None;
            let mut clusters = raw[start..].graphemes(true);
            let mut end = start;
            while end < raw.len() {
                let pos = end;
                let g = if ascii {
                    &raw[pos..pos + 1]
                } else {
                    clusters.next().unwrap()
                };
                end += g.len();
                let width = cluster_cols(g);
                if width == 0 {
                    continue;
                }
                if trim && !first && cols == 0 && g == " " {
                    start = end;
                    continue;
                }
                if cols > 0 && cols + width > limit {
                    let (next, (end, width)) = space.unwrap_or((pos, ink));
                    let row = (base + start, &raw[start..end], width);
                    next_row = Some(next);
                    return Some(row);
                }
                cols += width;
                if !trim || g != " " {
                    ink = (end, cols);
                }
                if g == " " && (!trim || cols > 1) {
                    space = Some((end, ink));
                }
            }
            (first || cols != 0).then(|| (base + start, &raw[start..ink.0], ink.1))
        })
    })
}

/// [`StyledPlatform`] implementation for `CoreEngine` on a fixed `8×16` cell grid.
pub struct CellPlatform;

impl StyledPlatform for CellPlatform {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let mut joined = String::new();
        for run in request.runs {
            joined.push_str(run.text.as_ref());
        }
        let preserve_ws = matches!(
            request.paragraph.white_space,
            exact_scene::text::WhiteSpace::Pre | exact_scene::text::WhiteSpace::PreWrap
        );
        let no_wrap = matches!(
            request.paragraph.white_space,
            exact_scene::text::WhiteSpace::Nowrap | exact_scene::text::WhiteSpace::Pre
        );
        let max_cols = if no_wrap {
            None
        } else {
            match request.width {
                AxisOffer::Definite(w) => Some(columns(w).max(1)),
                AxisOffer::MinContent => Some(1),
                AxisOffer::MaxContent => None,
            }
        };

        let mut max_w_cols = 0;
        let mut count = 0usize;
        for (_, _, cols) in rows(&joined, max_cols, preserve_ws) {
            max_w_cols = max_w_cols.max(cols);
            count += 1;
        }
        Metrics::new(max_w_cols as f32 * COLUMN, count as f32 * ROW, ROW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_rows_keep_source_offsets_after_collapsed_spaces_and_crlf() {
        let text = "ab   界\r\n\tX\n";
        let spans = rows(text, Some(3), false).collect::<Vec<_>>();
        assert_eq!(&spans[..2], &[(0, "ab", 2), (5, "界", 2)]);
        assert_eq!(&spans[2..], &[(10, "\t", 4), (11, "X", 1), (13, "", 0)]);
    }

    #[test]
    fn wrap_respects_wide_graphemes_and_word_breaks() {
        let lines = wrap_text("hello world", Some(6), false);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].cols(), 5);
        assert_eq!(lines[1].cols(), 5);

        let wide = wrap_text("日本語", Some(4), false);
        assert_eq!(wide.len(), 2);
        assert_eq!(wide[0].cols(), 4);
        assert_eq!(wide[1].cols(), 2);
    }

    #[test]
    fn pre_wrap_retains_breaking_space_glyph_span_and_columns() {
        let lines = wrap_text("ab cd", Some(4), true);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].cols(), 3);
        assert_eq!(lines[1].cols(), 2);
        assert_eq!(
            lines[0]
                .glyphs
                .iter()
                .map(|g| (g.text.as_str(), g.cols, g.byte_start, g.byte_end))
                .collect::<Vec<_>>(),
            vec![("a", 1, 0, 1), ("b", 1, 1, 2), (" ", 1, 2, 3)]
        );
        assert_eq!(
            lines[1]
                .glyphs
                .iter()
                .map(|g| (g.text.as_str(), g.cols, g.byte_start, g.byte_end))
                .collect::<Vec<_>>(),
            vec![("c", 1, 3, 4), ("d", 1, 4, 5)]
        );

        let joined: String = lines
            .iter()
            .flat_map(|line| line.glyphs.iter().map(|g| g.text.as_str()))
            .collect();
        assert_eq!(joined, "ab cd");

        // Leading space at index 0 with a narrow wrap still preserves the space and makes progress.
        let leading = wrap_text(" ab", Some(2), true);
        assert_eq!(leading.len(), 2);
        assert_eq!(
            leading[0]
                .glyphs
                .iter()
                .map(|g| (g.text.as_str(), g.byte_start, g.byte_end))
                .collect::<Vec<_>>(),
            vec![(" ", 0, 1)]
        );
        assert_eq!(
            leading[1]
                .glyphs
                .iter()
                .map(|g| (g.text.as_str(), g.byte_start, g.byte_end))
                .collect::<Vec<_>>(),
            vec![("a", 1, 2), ("b", 2, 3)]
        );

        // Normal wrapping still collapses the breaking space.
        let normal = wrap_text("ab cd", Some(4), false);
        assert_eq!(normal.len(), 2);
        assert_eq!(normal[0].cols(), 2);
        assert_eq!(normal[1].cols(), 2);
        let normal_joined: String = normal
            .iter()
            .flat_map(|line| line.glyphs.iter().map(|g| g.text.as_str()))
            .collect();
        assert_eq!(normal_joined, "abcd");
    }

    #[test]
    fn cluster_cols_rejects_clusters_containing_any_control_character() {
        assert_eq!(cluster_cols("\x1b"), 0);
        assert_eq!(cluster_cols("\x1b\u{0301}"), 0);
        assert_eq!(cluster_cols("\u{009b}\u{0308}"), 0);
        assert_eq!(cluster_cols("a"), 1);
    }
}
