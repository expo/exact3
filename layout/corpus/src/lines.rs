//! The engine's published lines, read back as the browser measures text: a
//! rectangle for each line an authored box's own text lies on. The block
//! solver records glyphs and glyphless intervals with their inline position,
//! width, source range and baseline. The range addresses the paragraph’s text, which
//! the solver collects in tree order (a box's own text, then its inline
//! children; an atomic inline takes one byte; floats and positioned boxes
//! none). A paragraph ends at a block-level child.
use crate::document::Node;
use exact_layout::{rendered_text, Display, FloatSide, LayoutTree, NodeKey, Position};
use std::ops::Range;
#[path = "lines_legacy.rs"]
mod legacy;

/// One paragraph of a block container: whose text each source range is, at
/// what font size, and whether it can make a line at all.
#[derive(Clone, Debug, Default)]
pub struct Paragraph {
    segments: Vec<(usize, Range<usize>, f32)>,
    controls: Vec<(Range<usize>, char)>,
    direction: exact_layout::Direction,
    /// The paragraph's source text, an atomic inline as the one byte U+0001
    /// (the solver counts it as one source byte).
    text: String,
}

impl Paragraph {
    /// Whether a line of these glyphs (character, source start) can be this
    /// paragraph's: each glyph is the source character it names, a
    /// transformed white space being a space and a taken soft hyphen a
    /// hyphen.
    fn holds(&self, base: usize, glyphs: &[(u32, usize)]) -> bool {
        glyphs.iter().all(|&(id, start)| {
            let at = base + start;
            let Some(found) = self.text.get(at..).and_then(|t| t.chars().next()) else {
                return false;
            };
            // A taken soft hyphen is drawn as a hyphen.
            char::from_u32(id) == Some(found)
                || (id == u32::from('\n') && found == '\r')
                || (id == u32::from(' ') && found.is_ascii_whitespace())
                || (id == 0x2010 && found == '\u{ad}')
        })
    }
}

/// Every authored box's paragraphs, in preorder, read from the engine's own
/// tree: a box's own text when the solver renders it (white space alone
/// that collapses starts no paragraph), then its inline children's.
pub fn paragraphs(tree: &dyn LayoutTree, keys: &[NodeKey]) -> Vec<Vec<Paragraph>> {
    fn text(tree: &dyn LayoutTree, paragraph: &mut Paragraph, key: NodeKey) {
        let text = tree.text(key);
        if text.is_empty() {
            return;
        }
        let start = paragraph.text.len();
        paragraph.controls.extend(legacy::candidates(
            text,
            start,
            tree.text_style(key).white_space,
        ));
        paragraph.text.push_str(text);
        paragraph.segments.push((
            key.index as usize - 1,
            start..paragraph.text.len(),
            tree.text_style(key).font.size,
        ));
    }
    fn members(
        tree: &dyn LayoutTree,
        paragraph: &mut Paragraph,
        done: &mut Vec<Paragraph>,
        key: NodeKey,
        inside_inline: bool,
    ) {
        for &child in tree.children(key) {
            let style = tree.style(child);
            // A `display: contents` element makes no box: its own float
            // and position take nothing out of flow.
            let out_of_flow = style.display != Display::Contents
                && (style.float != FloatSide::None
                    || matches!(style.position, Position::Absolute | Position::Fixed));
            match style.display {
                Display::None => (),
                _ if out_of_flow => {
                    if style.float != FloatSide::None
                        && !inside_inline
                        && !paragraph.text.is_empty()
                    {
                        done.push(std::mem::take(paragraph));
                    }
                }
                Display::Contents => {
                    // The block's child walk admits rendered text; an inline's
                    // child walk collects every anonymous text node.
                    if inside_inline || rendered_text(tree, child) {
                        text(tree, paragraph, child);
                    }
                    members(tree, paragraph, done, child, inside_inline);
                }
                Display::Inline if !tree.has_measured_leaf(child) => {
                    text(tree, paragraph, child);
                    members(tree, paragraph, done, child, true);
                }
                Display::Inline
                | Display::InlineBlock
                | Display::InlineFlex
                | Display::InlineGrid => {
                    paragraph.text.push('\u{1}');
                }
                _ => done.push(std::mem::take(paragraph)),
            }
        }
    }
    keys.iter()
        .map(|&key| {
            let mut done = Vec::new();
            let mut paragraph = Paragraph::default();
            if rendered_text(tree, key) {
                text(tree, &mut paragraph, key);
            }
            members(tree, &mut paragraph, &mut done, key, false);
            done.push(paragraph);
            for p in &mut done {
                p.direction = tree.style(key).writing.direction;
            }
            done
        })
        .collect()
}

/// An empty line list for every box with text of its own.
pub fn owners(document: &Node) -> Vec<Option<Vec<[i32; 4]>>> {
    fn visit(node: &Node, owners: &mut Vec<Option<Vec<[i32; 4]>>>) {
        owners.push((!node.text.is_empty()).then(Vec::new));
        for child in &node.children {
            visit(child, owners);
        }
    }
    let mut owners = Vec::new();
    visit(document, &mut owners);
    owners
}

/// Adds the text rectangles of one block fragment's lines to their owners:
/// for each box, on each line, the span of its glyphs' inline positions and
/// advances, from the baseline less the ascent to the descent below it.
/// `origin` is the fragment's page position; `metrics` gives the ascent and
/// descent in sixty-fourths at a font size.
pub fn attribute(
    records: &[exact_layout::LineRecord],
    paragraphs: &[Paragraph],
    origin: [i32; 2],
    text: &mut [Option<Vec<[i32; 4]>>],
    metrics: &dyn Fn(f32) -> [i32; 2],
) -> Result<(), String> {
    let mut paragraph = 0;
    // Where in its paragraph's text the solver's source positions count
    // from: past zero when the solver ended the paragraph early and began
    // another inside it.
    let mut base = 0;
    let mut previous_end = 0;
    let mut first = true;
    for record in records {
        let source = &record.source;
        let glyphless =
            record.glyphs.is_empty() && record.text_ranges.is_empty() && record.atomics.is_empty();
        // The line is the current paragraph's unless its source starts over
        // or its glyphs are not that paragraph's text; then it is the next
        // paragraph's whose text they are (white space the browser draws no
        // line for can still make one in the solver).
        let characters: Vec<_> = record
            .glyphs
            .iter()
            .map(|g| (g.glyph.id, g.source.start))
            .chain(
                record
                    .text_ranges
                    .iter()
                    .map(|r| (u32::from(r.character), r.source.start)),
            )
            .collect();
        let restart = !first && source.start < previous_end;
        let from = if restart { paragraph + 1 } else { paragraph };
        let holds = |p: usize, shift| {
            paragraphs[p].holds(shift, &characters)
                && (!glyphless
                    || !paragraphs[p].candidates(shift, source).is_empty()
                    || !record.forced
                        && paragraphs[p]
                            .text
                            .get(shift + source.start..shift + source.end)
                            .is_some_and(|s| s.chars().all(|c| c.is_whitespace() || c == '\u{ad}')))
        };
        match (from..paragraphs.len()).find(|&p| holds(p, if p == paragraph { base } else { 0 })) {
            Some(p) if p == paragraph => {}
            Some(p) => (paragraph, base) = (p, 0),
            // The solver began a paragraph inside this one, where the last
            // one's source ended: its positions count from there.
            None if restart && holds(paragraph, base + previous_end) => base += previous_end,
            None if glyphless => continue,
            None => {
                let count = paragraphs.len();
                return Err(format!(
                    "a line at source {source:?} is the text of none of the {count} paragraphs \
                     from {from}"
                ));
            }
        }
        first = false;
        previous_end = source.end;
        let segments = paragraphs[paragraph].segments.as_slice();
        // Per box on this line: left, right, baseline.
        let mut line: Vec<(usize, [i32; 3], f32)> = Vec::new();
        let glyphs = record.glyphs.iter().map(|g| {
            // This range selects the entire source text node.
            let extra = record
                .selection_extension
                .as_ref()
                .filter(|extent| extent.source.end == g.source.end)
                .map_or(0, |extent| extent.advance.raw());
            let mut position = g.position;
            position.x = position.x + exact_layout::LayoutUnit::from_raw(extra.min(0));
            (
                g.source.start,
                position,
                (f64::from(g.glyph.advance) * 64.).round() as i32 + extra.abs(),
            )
        });
        let ranges = record
            .text_ranges
            .iter()
            .map(|r| (r.source.start, r.position, r.width.raw()));
        let fallback = paragraphs[paragraph].legacy_ranges(record, base);
        for (start, position, width) in glyphs.chain(ranges).chain(fallback) {
            let (inline, baseline) = (position.x.raw(), position.y.raw());
            let Some(&(owner, _, size)) = segments
                .iter()
                .find(|(_, r, _)| r.contains(&(base + start)))
            else {
                return Err(format!("a character at source {start} has no owner"));
            };
            let right = inline + width;
            // A box's glyphs on one line share a baseline; one drawn at
            // another baseline (a collapsed space kept in a neighbour's
            // style) is a rectangle of its own, which the browser's count
            // of lines refuses.
            match line
                .iter_mut()
                .find(|(o, [.., b], _)| *o == owner && *b == baseline)
            {
                Some((_, [l, r, _], _)) => {
                    *l = (*l).min(inline);
                    *r = (*r).max(right);
                }
                None => line.push((owner, [inline, right, baseline], size)),
            }
        }
        for (owner, [left, right, baseline], size) in line {
            let [ascent, descent] = metrics(size);
            text[owner]
                .as_mut()
                .ok_or_else(|| format!("box {owner} has glyphs and no text"))?
                .push([
                    origin[0] + left,
                    origin[1] + baseline - ascent,
                    right - left,
                    ascent + descent,
                ]);
        }
    }
    Ok(())
}
