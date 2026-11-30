//! The engine's published lines, read back as the browser measures text: a
//! rectangle for each line an authored box's own text lies on. The block
//! solver's line records carry each glyph's inline position, advance, source
//! range and baseline; the source range addresses the paragraph's text, which
//! the solver collects in tree order (a box's own text, then its inline
//! children; an atomic inline takes one byte; floats and positioned boxes
//! none). A paragraph ends at a block-level child.
use crate::document::Node;
use exact_layout::{rendered_text, Display, FloatSide, LayoutTree, NodeKey, Position};
use std::ops::Range;

/// One paragraph of a block container: whose text each source range is, at
/// what font size, and whether it can make a line at all.
#[derive(Clone, Debug, Default)]
pub struct Paragraph {
    segments: Vec<(usize, Range<usize>, f32)>,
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
                _ if out_of_flow => (),
                Display::Contents => {
                    // At a paragraph's start the solver's flow walk applies
                    // the rendered-text rule; inside one, any text counts.
                    if !paragraph.text.is_empty() || rendered_text(tree, child) {
                        text(tree, paragraph, child);
                    }
                    members(tree, paragraph, done, child);
                }
                Display::Inline if !tree.has_measured_leaf(child) => {
                    text(tree, paragraph, child);
                    members(tree, paragraph, done, child);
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
            members(tree, &mut paragraph, &mut done, key);
            done.push(paragraph);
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
        let (x, y) = (record.origin.x.raw(), record.origin.y.raw());
        let line_baseline = record.baseline.raw();
        // An empty line (white space the solver kept no glyph of) belongs to
        // no paragraph the browser draws, unless a preserved newline ends
        // it: the browser draws that newline as a zero-width rectangle at
        // the line's start edge, in its box's font.
        if record.glyphs.is_empty() && record.atomics.is_empty() {
            let restart = !first && source.start < previous_end;
            let from = if restart { paragraph + 1 } else { paragraph };
            let newline = (from..paragraphs.len()).find_map(|p| {
                let shift = if p == paragraph { base } else { 0 };
                let found = paragraphs[p]
                    .text
                    .get(shift + source.start..shift + source.end)?;
                let at = shift + source.start + found.find(['\n', '\r'])?;
                paragraphs[p]
                    .segments
                    .iter()
                    .find(|(_, r, _)| r.contains(&at))
                    .map(|&(owner, _, size)| (owner, size))
            });
            if let Some((owner, size)) = newline {
                let [ascent, descent] = metrics(size);
                if let Some(rects) = text[owner].as_mut() {
                    rects.push([
                        origin[0] + x,
                        origin[1] + y + line_baseline - ascent,
                        0,
                        ascent + descent,
                    ]);
                }
            }
            continue;
        }
        // The line is the current paragraph's unless its source starts over
        // or its glyphs are not that paragraph's text; then it is the next
        // paragraph's whose text they are (white space the browser draws no
        // line for can still make one in the solver).
        let characters: Vec<_> = record
            .glyphs
            .iter()
            .map(|g| (g.glyph.id, g.source.start))
            .collect();
        let restart = !first && source.start < previous_end;
        first = false;
        let from = if restart { paragraph + 1 } else { paragraph };
        let holds =
            |p: usize| paragraphs[p].holds(if p == paragraph { base } else { 0 }, &characters);
        match (from..paragraphs.len()).find(|&p| holds(p)) {
            Some(p) if p == paragraph => {}
            Some(p) => (paragraph, base) = (p, 0),
            // The solver began a paragraph inside this one, where the last
            // one's source ended: its positions count from there.
            None if restart && paragraphs[paragraph].holds(base + previous_end, &characters) => {
                base += previous_end
            }
            None => {
                let count = paragraphs.len();
                return Err(format!(
                    "a line at source {source:?} is the text of none of the {count} paragraphs \
                     from {from}"
                ));
            }
        }
        previous_end = source.end;
        let segments = paragraphs[paragraph].segments.as_slice();
        // Per box on this line: left, right, baseline.
        let mut line: Vec<(usize, [i32; 3], f32)> = Vec::new();
        for placed in &record.glyphs {
            let (inline, baseline) = (placed.position.x.raw(), placed.position.y.raw());
            let advance = placed.glyph.advance;
            let glyph = &placed.source;
            let Some(&(owner, _, size)) = segments
                .iter()
                .find(|(_, r, _)| r.contains(&(base + glyph.start)))
            else {
                return Err(format!("a glyph at source {} has no owner", glyph.start));
            };
            let right = inline + (f64::from(advance) * 64.).round() as i32;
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
