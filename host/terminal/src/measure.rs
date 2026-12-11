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
    let mut lines: Vec<Line> = Vec::new();
    let mut byte_cursor = 0usize;

    for raw_line in text.split('\n') {
        let line_start = byte_cursor;
        byte_cursor += raw_line.len() + 1;
        let raw_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        let mut clusters: Vec<Glyph> = Vec::new();
        for (rel, g) in raw_line.grapheme_indices(true) {
            let cols = cluster_cols(g);
            if cols == 0 {
                continue;
            }
            let text_val: SmolStr = if g == "\t" { "    ".into() } else { g.into() };
            clusters.push(Glyph {
                text: text_val,
                cols,
                byte_start: line_start + rel,
                byte_end: line_start + rel + g.len(),
            });
        }

        let Some(limit) = max_cols else {
            lines.push(Line { glyphs: clusters });
            continue;
        };
        let limit = limit.max(1);
        if clusters.is_empty() {
            lines.push(Line::default());
            continue;
        }

        let mut i = 0;
        while i < clusters.len() {
            if !preserve_ws {
                while i < clusters.len() && clusters[i].text == " " && !lines.is_empty() && i > 0 {
                    i += 1;
                }
                if i >= clusters.len() {
                    break;
                }
            }
            let mut cols = 0usize;
            let mut end = i;
            let mut last_space: Option<usize> = None;
            while end < clusters.len() {
                let g = &clusters[end];
                if cols > 0 && cols + g.cols > limit {
                    break;
                }
                if g.text == " " {
                    last_space = Some(end);
                }
                cols += g.cols;
                end += 1;
            }
            let mut next = end;
            if end < clusters.len() {
                if let Some(sp) = last_space {
                    if preserve_ws {
                        end = sp + 1;
                        next = sp + 1;
                    } else if sp > i {
                        end = sp;
                        next = sp + 1;
                    }
                }
            }
            let mut slice = clusters[i..end].to_vec();
            if !preserve_ws {
                while slice.last().is_some_and(|g| g.text == " ") {
                    slice.pop();
                }
            }
            lines.push(Line { glyphs: slice });
            i = next;
        }
    }

    if lines.is_empty() {
        lines.push(Line::default());
    }
    lines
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

        if joined.is_empty() {
            return Metrics::new(0.0, ROW, ROW);
        }

        let lines = wrap_text(&joined, max_cols, preserve_ws);
        let max_w_cols = lines.iter().map(Line::cols).max().unwrap_or(0);
        let rows = lines.len().max(1);
        Metrics::new(max_w_cols as f32 * COLUMN, rows as f32 * ROW, ROW)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
