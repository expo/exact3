//! Selection geometry recoverable from a record with missing glyphless ranges.
use super::Paragraph;
use exact_layout::{Direction, LayoutPoint, LayoutUnit, LineRecord, WhiteSpace};
use std::ops::Range;

pub(super) fn candidates(text: &str, at: usize, mode: WhiteSpace) -> Vec<(Range<usize>, char)> {
    let preserve = matches!(
        mode,
        WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces
    );
    let mut chars = text.char_indices().peekable();
    let mut out = Vec::new();
    while let Some((i, ch)) = chars.next() {
        let mut end = i + ch.len_utf8();
        let ch = match ch {
            '\r' | '\n' if preserve || mode == WhiteSpace::PreLine => {
                if ch == '\r' && chars.next_if(|(_, c)| *c == '\n').is_some() {
                    end += 1;
                }
                '\n'
            }
            '\t' if preserve => ch,
            '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' | '\u{200e}' | '\u{200f}'
            | '\u{61c}' => ch,
            _ => continue,
        };
        out.push((at + i..at + end, ch));
    }
    out
}

impl Paragraph {
    pub(super) fn candidates(&self, base: usize, source: &Range<usize>) -> &[(Range<usize>, char)] {
        let start = self
            .controls
            .partition_point(|(r, _)| r.start < base + source.start);
        let end = self
            .controls
            .partition_point(|(r, _)| r.start < base + source.end);
        &self.controls[start..end]
    }

    /// A blank forced line has its caret at the line origin. Two adjacent
    /// glyphs bound an interior tab, and coincident caret edges locate a
    /// mark. A trailing tab in an ordinary preserved line can use its used
    /// edge. A legacy record can leave mixed-level or adjacent tabs ambiguous.
    pub(super) fn legacy_ranges(
        &self,
        line: &LineRecord,
        base: usize,
    ) -> Vec<(usize, LayoutPoint, i32)> {
        let candidates = self.candidates(base, &line.source);
        if candidates.len() <= line.text_ranges.len() {
            return Vec::new();
        }
        let mut published: Vec<_> = line.text_ranges.iter().map(|r| &r.source).collect();
        published.sort_unstable_by_key(|r| r.start);
        let mut glyphs: Vec<_> = line.glyphs.iter().collect();
        glyphs.sort_by_key(|g| g.source.start);
        let rtl = self.direction == Direction::Rtl;
        let baseline = line.origin.y + line.baseline;
        let start = line.origin.x.raw();
        let end = start.saturating_add(line.used.raw());
        let mut out = Vec::new();
        for (r, ch) in candidates {
            let at = r.start - base;
            let next_range = published.partition_point(|range| range.end <= at);
            if published
                .get(next_range)
                .is_some_and(|range| range.contains(&at))
            {
                continue;
            }
            let after = r.end - base;
            let split = glyphs.partition_point(|g| g.source.start < at);
            let before = split
                .checked_sub(1)
                .map(|i| glyphs[i])
                .filter(|g| g.source.end >= at);
            let next = glyphs
                .get(split)
                .copied()
                .filter(|g| g.source.start == after);
            let glyph_end = |g: &exact_layout::LineGlyph| {
                g.position
                    .x
                    .raw()
                    .saturating_add((f64::from(g.glyph.advance) * 64.).round() as i32)
            };
            let reverse = match (before, next) {
                (Some(a), Some(b)) => a.position.x > b.position.x,
                _ => rtl,
            };
            let left = before
                .map(|g| {
                    if reverse {
                        g.position.x.raw()
                    } else {
                        glyph_end(g)
                    }
                })
                .or_else(|| (at == line.source.start).then_some(if rtl { end } else { start }));
            let right = next
                .map(|g| {
                    if reverse {
                        glyph_end(g)
                    } else {
                        g.position.x.raw()
                    }
                })
                .or_else(|| (after == line.source.end).then_some(if rtl { start } else { end }));
            let (x, width) = match *ch {
                '\t' => match (left, right) {
                    (Some(a), Some(b)) => (a.min(b), a.max(b).saturating_sub(a.min(b))),
                    _ => continue,
                },
                '\u{200e}' | '\u{200f}' | '\u{61c}' => match (left, right) {
                    (Some(a), Some(b)) if a != b => continue,
                    (Some(x), _) | (_, Some(x)) => (x, 0),
                    _ => continue,
                },
                _ if line.forced && after == line.source.end => {
                    (if glyphs.is_empty() || rtl { start } else { end }, 0)
                }
                _ => continue,
            };
            let y = before.or(next).map_or(baseline, |g| g.position.y);
            out.push((
                at,
                LayoutPoint {
                    x: LayoutUnit::from_raw(x),
                    y,
                },
                width,
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_layout::{Glyph, LineGlyph, LineTextRange};

    #[test]
    fn one_published_break_covers_crlf_across_source_segments() {
        let paragraph = Paragraph {
            controls: vec![(0..1, '\n'), (1..2, '\n')],
            ..Default::default()
        };
        let line = LineRecord {
            source: 0..2,
            forced: true,
            text_ranges: vec![LineTextRange {
                character: '\n',
                source: 0..2,
                position: LayoutPoint::default(),
                width: LayoutUnit::ZERO,
            }],
            ..Default::default()
        };
        assert!(paragraph.legacy_ranges(&line, 0).is_empty());
    }

    #[test]
    fn omitted_ranges_use_a_tab_gap_and_a_blank_forced_line() {
        let text = "a\tb\n\n";
        let paragraph = Paragraph {
            controls: candidates(text, 0, WhiteSpace::Pre),
            text: text.into(),
            segments: vec![
                (0, 0..1, 16.),
                (1, 1..2, 16.),
                (2, 2..3, 16.),
                (3, 3..5, 16.),
            ],
            ..Default::default()
        };
        let u = LayoutUnit::from_raw;
        let baseline = u(13 * 64);
        let glyph = |at, x, ch: char| LineGlyph {
            glyph: Glyph {
                id: u32::from(ch),
                advance: 16.,
                x_offset: 0.,
                y_offset: 0.,
                cluster: at as u32,
            },
            face: 0,
            source: at..at + 1,
            position: LayoutPoint {
                x: u(x * 64),
                y: baseline,
            },
        };
        let mut line = LineRecord {
            source: 0..4,
            baseline,
            used: u(144 * 64),
            forced: true,
            glyphs: vec![glyph(0, 0, 'a'), glyph(2, 128, 'b')],
            ..Default::default()
        };
        let blank = LineRecord {
            source: 4..5,
            baseline,
            forced: true,
            origin: LayoutPoint {
                x: u(0),
                y: u(16 * 64),
            },
            ..Default::default()
        };
        let mut rects = vec![Some(Vec::new()); 4];
        super::super::attribute(
            &[line.clone(), blank],
            std::slice::from_ref(&paragraph),
            [0, 0],
            &mut rects,
            &|_| [13 * 64, 3 * 64],
        )
        .unwrap();
        assert_eq!(
            rects[1].as_deref().unwrap(),
            [[16 * 64, 0, 112 * 64, 16 * 64]]
        );
        assert_eq!(
            rects[3].as_deref().unwrap(),
            [[144 * 64, 0, 0, 16 * 64], [0, 16 * 64, 0, 16 * 64]]
        );
        line.text_ranges.push(LineTextRange {
            character: '\t',
            source: 1..2,
            position: LayoutPoint {
                x: u(16 * 64),
                y: baseline,
            },
            width: u(112 * 64),
        });
        let missing = paragraph.legacy_ranges(&line, 0);
        assert_eq!(
            missing,
            [(
                3,
                LayoutPoint {
                    x: u(144 * 64),
                    y: baseline
                },
                0
            )]
        );
        line.text_ranges.push(LineTextRange {
            character: '\n',
            source: 3..4,
            position: missing[0].1,
            width: LayoutUnit::ZERO,
        });
        assert!(paragraph.legacy_ranges(&line, 0).is_empty());
    }
}
