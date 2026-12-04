#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{
    bidi::Paragraph,
    items::{Flow, ItemKind},
};
use core::ops::Range;
use exact_layout::{
    BidiLevel, Direction, FontId, LayoutUnit, NodeKey, Shaper, TextStyle, VerticalAlign,
};
use exact_text_tables::{bidi_bracket, script, script_extensions, BidiBracketType, Script};

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub bytes: Range<usize>,
    pub level: BidiLevel,
    pub script: Script,
    pub font: FontId,
    pub style: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Itemization {
    pub runs: Vec<Run>,
    pub committed_through: usize,
    pub edges: Vec<Edge>,
    pub boxes: Vec<InlineBox>,
    /// Innermost box containing each scalar. Parent links share nested stacks.
    pub contexts: Vec<Option<usize>>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct InlineBox {
    pub parent: Option<usize>,
    pub node: NodeKey,
    pub align: VerticalAlign,
    pub style: usize,
    pub direction: Direction,
    pub cells: Range<usize>,
    pub boundaries: [bool; 2],
    /// Advance of the inline-axis edges, before and after the box's contents.
    pub edges: [InlineEdge; 2],
    /// The box generates no rectangle of its own (`paint_only`).
    pub culled: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InlineEdge {
    pub decoration: LayoutUnit,
    pub margin: LayoutUnit,
}
impl InlineEdge {
    pub fn advance(self) -> f64 {
        self.decoration.to_f64() + self.margin.to_f64()
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub byte: usize,
    pub start: bool,
    pub width: f64,
    pub split: bool,
}

fn specific(s: Script) -> bool {
    !matches!(s, Script::Common | Script::Inherited | Script::Unknown)
}
/// The open brackets of a flow, innermost last. A closing bracket finds the innermost
/// bracket it closes without a search: `innermost` holds that bracket's place for each
/// closing bracket, and an open bracket holds the place of the one below it that the
/// same bracket closes, which is the innermost again once it has gone. The stack is
/// written in parts, so a bracket pushed moves none before it (LLP 1186 §3.3).
#[derive(Default)]
struct Open {
    /// Each open bracket: its closing bracket, its cell, and that place below it.
    stack: crate::work::Parts<(char, usize, Option<usize>)>,
    innermost: alloc::collections::BTreeMap<char, usize>,
}
impl Open {
    fn push(&mut self, closing: char, cell: usize) {
        let below = self.innermost.insert(closing, self.stack.len());
        self.stack.push((closing, cell, below));
    }
    /// The place and the cell of the innermost open bracket that `closing` closes.
    fn closed_by(&mut self, closing: char) -> Option<(usize, usize)> {
        let at = *self.innermost.get(&closing)?;
        Some((at, self.stack.get_mut(at).1))
    }
    /// Takes the innermost open bracket off.
    fn pop(&mut self) {
        let Some((closing, _, below)) = self.stack.pop() else {
            return;
        };
        match below {
            Some(below) => self.innermost.insert(closing, below),
            None => self.innermost.remove(&closing),
        };
    }
}
async fn scripts(flow: &Flow, work: &mut crate::work::Work) -> (Vec<Script>, usize) {
    let mut out = crate::work::filled(work, Script::Common, flow.cells.len()).await;
    let mut open = Open::default();
    let mut choices: Vec<Script> = Vec::new();
    let mut allowed: Vec<Script> = Vec::new();
    let mut joint: Vec<Script> = Vec::new();
    let mut start = 0;
    let mut committed = 0;
    for (i, c) in flow.cells.iter().enumerate() {
        charge!(work);
        let exts = script_extensions(c.ch);
        let bracket = bidi_bracket(c.ch);
        if exts.len() == 1 && bracket.is_none() {
            let s = exts[0];
            if !specific(s) {
                continue;
            }
            if choices.is_empty() {
                choices.push(s);
            } else if choices.len() == 1 && choices[0] == s {
                // Unchanged single-script run.
            } else if choices.contains(&s) {
                choices.clear();
                choices.push(s);
            } else {
                out[start..i].fill(choices[0]);
                start = i;
                choices.clear();
                choices.push(s);
            }
            if specific(script(c.ch)) {
                committed = flow.byte(i + 1);
            }
            continue;
        }
        allowed.clear();
        for &s in exts {
            if specific(s) {
                allowed.push(s);
            }
        }
        if let Some((partner, kind)) = bracket {
            match kind {
                BidiBracketType::Open => open.push(partner, i),
                BidiBracketType::Close => {
                    if let Some((j, k)) = open.closed_by(c.ch) {
                        // It goes, and then each bracket left open inside it, one a
                        // charge: closing the innermost takes no charge of its own.
                        open.pop();
                        while open.stack.len() > j {
                            charge!(work);
                            open.pop();
                        }
                        if k < start && specific(out[k]) {
                            allowed.clear();
                            allowed.push(out[k]);
                        }
                    }
                }
            }
        }
        if allowed.is_empty() {
            continue;
        }
        if choices.is_empty() {
            core::mem::swap(&mut choices, &mut allowed);
        } else {
            joint.clear();
            for &s in &choices {
                if allowed.contains(&s) {
                    joint.push(s);
                }
            }
            if joint.is_empty() {
                out[start..i].fill(choices[0]);
                start = i;
                core::mem::swap(&mut choices, &mut allowed);
            } else {
                core::mem::swap(&mut choices, &mut joint);
            }
        }
        if specific(script(c.ch)) {
            committed = flow.byte(i + 1)
        }
    }
    open.stack.discard(work).await;
    out[start..].fill(choices.first().copied().unwrap_or(Script::Common));
    (out, committed)
}
fn same_metrics(a: &TextStyle, b: &TextStyle) -> bool {
    a.font == b.font
        && a.lang == b.lang
        && a.letter_spacing == b.letter_spacing
        && a.word_spacing == b.word_spacing
        && a.vertical_align == b.vertical_align
}
/// A cell that is a run of its own. An undecorated empty inline box is not:
/// its paint position is invisible to shaping, so a run (and a ligature)
/// continues across it.
fn special(kind: &ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::AtomicInline { .. }
            | ItemKind::EmptyInline { decorated: true }
            | ItemKind::Tab
            | ItemKind::ForcedBreak
    )
}
async fn edges(flow: &Flow, work: &mut crate::work::Work) -> Vec<Edge> {
    let mut stack = vec![];
    let mut edges = vec![];
    for e in &flow.edges {
        charge!(work);
        let (start, parts, mut split) = match e.kind {
            ItemKind::InlineBoxStart {
                padding_start,
                border_start,
                margin_start,
                vertical_align,
                ..
            } => (
                true,
                [padding_start, border_start, margin_start],
                vertical_align != VerticalAlign::Baseline,
            ),
            ItemKind::InlineBoxEnd {
                padding_end,
                border_end,
                margin_end,
                ..
            } => (false, [padding_end, border_end, margin_end], false),
            _ => continue,
        };
        split |= parts.iter().any(|&w| w != LayoutUnit::ZERO);
        if start {
            stack.push(edges.len())
        } else if let Some(j) = stack.pop() {
            let opener: &mut Edge = &mut edges[j];
            split |= opener.split;
            opener.split = split
        }
        edges.push(Edge {
            byte: e.bytes.start,
            start,
            width: parts.into_iter().map(LayoutUnit::to_f64).sum(),
            split,
        });
    }
    edges
}
pub fn itemize(
    flow: &Flow,
    styles: &[TextStyle],
    bidi: &Paragraph,
    shaper: &mut dyn Shaper,
) -> Itemization {
    let cluster_starts = crate::grapheme::boundaries(&flow.text);
    crate::work::finish(itemize_steps(
        flow,
        styles,
        bidi,
        shaper,
        &cluster_starts,
        &mut Default::default(),
    ))
}
pub(crate) async fn itemize_steps(
    flow: &Flow,
    styles: &[TextStyle],
    bidi: &Paragraph,
    shaper: &mut dyn Shaper,
    cluster_starts: &[usize],
    work: &mut crate::work::Work,
) -> Itemization {
    let (scripts, committed_through) = scripts(flow, work).await;
    let edges = edges(flow, work).await;
    let mut splits = Vec::with_capacity(edges.len());
    for edge in &edges {
        charge!(work);
        if edge.split {
            splits.push(edge.byte);
        }
    }
    let mut boxes = crate::work::Parts::<InlineBox>::default();
    // The table has a place for each cell from the start, so a box's cells move none.
    let mut contexts = Vec::with_capacity(flow.cells.len());
    let mut active = None;
    for edge in &flow.edges {
        charge!(work);
        let at = flow.index(edge.bytes.start);
        crate::work::grow(work, &mut contexts, active, at).await;
        match edge.kind {
            ItemKind::InlineBoxStart {
                node,
                direction,
                continuation,
                vertical_align,
                padding_start,
                border_start,
                margin_start,
                paint_only,
                ..
            } => {
                let key = boxes.len();
                boxes.push(InlineBox {
                    culled: paint_only,
                    parent: active,
                    node,
                    align: vertical_align,
                    style: edge.style,
                    direction,
                    cells: at..flow.cells.len(),
                    boundaries: [!continuation, false],
                    edges: [
                        InlineEdge {
                            decoration: padding_start + border_start,
                            margin: margin_start,
                        },
                        InlineEdge::default(),
                    ],
                });
                active = Some(key)
            }
            ItemKind::InlineBoxEnd {
                padding_end,
                border_end,
                margin_end,
                ..
            } => {
                if let Some(i) = active {
                    let bx = boxes.get_mut(i);
                    bx.cells.end = at;
                    bx.boundaries[1] = true;
                    bx.edges[1] = InlineEdge {
                        decoration: padding_end + border_end,
                        margin: margin_end,
                    };
                    active = bx.parent;
                }
            }
            _ => (),
        }
    }
    crate::work::grow(work, &mut contexts, active, flow.cells.len()).await;
    let boxes = boxes.gather(work).await;
    let mut runs = crate::work::Parts::<Run>::default();
    // Removed format characters belong to the surrounding shaping run. In
    // particular, a discretionary hyphen inside a joining word stays invisible.
    let mut preceding = bidi.base;
    let levels = crate::work::collect(
        work,
        bidi.levels.iter().map(|level| {
            preceding = level.unwrap_or(preceding);
            preceding
        }),
    )
    .await;
    let mut i = 0;
    while i < flow.cells.len() {
        charge!(work);
        let start = i;
        let c = &flow.cells[i];
        let style = &styles[c.style];
        let level = BidiLevel(levels[i]);
        i += 1;
        while i < flow.cells.len() {
            charge!(work);
            let next = &flow.cells[i];
            if special(&c.kind)
                || special(&next.kind)
                || scripts[start] != scripts[i]
                || levels[i] != level.0
                || !same_metrics(style, &styles[next.style])
                || splits.binary_search(&next.byte).is_ok()
            {
                break;
            }
            i += 1;
        }
        let bytes = c.byte..flow.byte(i);
        let mut g = cluster_starts.partition_point(|&b| b <= bytes.start);
        let mut cursor = bytes.start;
        while cursor < bytes.end {
            charge!(work);
            let step_g = (g + 256).min(cluster_starts.len());
            let (chunk_end, next_g) = if step_g > g
                && step_g < cluster_starts.len()
                && cluster_starts[step_g - 1] < bytes.end
            {
                (cluster_starts[step_g - 1], step_g)
            } else {
                (bytes.end, step_g)
            };
            let s = &flow.text[cursor..chunk_end];
            let fonts = shaper.fallback(s, &style.font, style.lang);
            let check_clusters = fonts.len() > 1;
            let mut consumed = 0;
            for (range, font) in fonts {
                charge!(work);
                assert!(
                    range.start == consumed
                        && range.start < range.end
                        && s.is_char_boundary(range.end),
                    "invalid fallback range"
                );
                assert!(
                    !check_clusters
                        || range.end == s.len()
                        || cluster_starts.binary_search(&(cursor + range.end)).is_ok(),
                    "fallback split a grapheme"
                );
                consumed = range.end;
                let run_start = cursor + range.start;
                let run_end = cursor + range.end;
                match runs.last_mut() {
                    Some(prev)
                        if run_start > bytes.start
                            && prev.bytes.end == run_start
                            && prev.font == font =>
                    {
                        prev.bytes.end = run_end;
                    }
                    _ => runs.push(Run {
                        bytes: run_start..run_end,
                        level,
                        font,
                        script: scripts[start],
                        style: c.style,
                    }),
                }
            }
            assert_eq!(consumed, s.len(), "font fallback left text uncovered");
            cursor = chunk_end;
            g = next_g;
        }
    }
    Itemization {
        runs: runs.gather(work).await,
        committed_through,
        edges,
        boxes,
        contexts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scripts of a flow by the search the index replaces: a closing bracket reads
    /// the open brackets from the innermost for the one it closes, and takes off that
    /// one and every one inside it; or, `forgetful`, leaves those inside it open.
    fn searched(flow: &Flow, forgetful: bool) -> (Vec<Script>, usize) {
        let mut out = vec![Script::Common; flow.cells.len()];
        let mut open: Vec<(char, usize)> = vec![];
        let mut choices: Vec<Script> = vec![];
        let (mut start, mut committed) = (0, 0);
        for (i, c) in flow.cells.iter().enumerate() {
            let mut allowed = script_extensions(c.ch).to_vec();
            allowed.retain(|s| specific(*s));
            match bidi_bracket(c.ch) {
                Some((partner, BidiBracketType::Open)) => open.push((partner, i)),
                Some((_, BidiBracketType::Close)) => {
                    if let Some(j) = open.iter().rposition(|&(p, _)| p == c.ch) {
                        let k = open[j].1;
                        match forgetful {
                            true => drop(open.remove(j)),
                            false => open.truncate(j),
                        }
                        if k < start && specific(out[k]) {
                            allowed = vec![out[k]]
                        }
                    }
                }
                None => {}
            }
            if allowed.is_empty() {
                continue;
            }
            let joint: Vec<_> = choices
                .iter()
                .copied()
                .filter(|s| allowed.contains(s))
                .collect();
            if choices.is_empty() {
                choices = allowed
            } else if joint.is_empty() {
                out[start..i].fill(choices[0]);
                start = i;
                choices = allowed
            } else {
                choices = joint
            }
            if specific(script(c.ch)) {
                committed = flow.byte(i + 1)
            }
        }
        out[start..].fill(choices.first().copied().unwrap_or(Script::Common));
        (out, committed)
    }

    /// Whether the itemizer gives `text` the scripts the search gives it.
    fn agrees_with(text: &str, forgetful: bool) -> bool {
        let items = crate::items::Items::plain(text);
        let flow = crate::whitespace::phase_one(&items, &[TextStyle::default()]);
        let indexed = crate::work::finish(scripts(&flow, &mut Default::default()));
        indexed == searched(&flow, forgetful)
    }
    fn agrees(text: &str) -> bool {
        agrees_with(text, false)
    }

    /// The itemizer's own loop gives every paragraph the scripts the search gave it.
    /// A bracket's script is the one its pair began in only where a run of another
    /// script lies between the two, so the paragraphs are of brackets and of letters
    /// of two scripts: every one of six of three pairs of brackets, a Latin and a
    /// Hebrew letter, 262,144 of them, in which brackets close none, nest, cross and
    /// are left open. Seeded by a search that leaves open the brackets inside the one
    /// it closes, with which the itemizer disagrees.
    #[test]
    fn the_itemizer_gives_the_scripts_a_search_of_the_open_brackets_gives() {
        const SYMBOLS: [char; 8] = ['(', ')', '[', ']', '{', '}', 'a', '\u{5d0}'];
        let paragraph = |mut code: usize| {
            let mut text = String::new();
            for _ in 0..6 {
                text.push(SYMBOLS[code % 8]);
                code /= 8;
            }
            text
        };
        let all = 8usize.pow(6);
        assert!((0..all).all(|code| agrees(&paragraph(code))));
        let refused = (0..all).filter(|&code| !agrees_with(&paragraph(code), true));
        let refused = refused.count();
        assert!(refused > 0, "the seed is not refused");
        println!("the seeded search is refused by {refused} paragraphs");
    }

    /// The open brackets are written in parts of 256, and a closing bracket takes off
    /// every bracket inside the one it closes, across parts: at each depth about a
    /// part's edge, a run of open brackets of one script closed from outside by a
    /// bracket of another gives the scripts the search gives, as do brackets a script
    /// extension names, a bracket whose pair is its canonical equivalent, and a
    /// closing bracket that closes nothing over a stack of more than a part.
    #[test]
    fn the_itemizer_agrees_with_the_search_across_parts_and_script_extensions() {
        for depth in [1, 255, 256, 257, 511, 512, 513, 1_025] {
            for inner in ["(", "[(", "\u{5d0}(", "(\u{3b1}"] {
                // A Latin bracket, `depth` brackets of the inner kind, and closers
                // that close the innermost, the outermost, and nothing.
                let nested = inner.repeat(depth);
                for tail in [")a", "]a", "}a", "\u{5d0}}a)", ")\u{5d0}]a}", "}}\u{3b1}"] {
                    let text = format!("a{{{nested}\u{5d0}{tail}");
                    assert!(agrees(&text), "{depth} of {inner:?} and {tail:?}");
                }
            }
        }
        // Script_Extensions: an ideographic comma, a prolonged sound mark and a
        // Devanagari stress sign, each of several scripts, about brackets of two
        // widths; and the angle brackets that are canonical equivalents of each other.
        for text in [
            "\u{3042}\u{3010}\u{3001}a\u{30fc}\u{3011}\u{30a2}",
            "a\u{ff08}\u{3001}\u{4e00}\u{30fc}\u{ff09}\u{3042}(\u{3001})",
            "\u{915}(\u{951}a)\u{951}[\u{915}\u{951}]\u{5d0}",
            "a\u{2329}\u{5d0}\u{3009}b\u{3008}\u{5d0}\u{232a}c",
            "\u{5d0}\u{3008}a\u{2329}b\u{232a}\u{3009}\u{5d0}",
        ] {
            assert!(agrees(text), "{text:?}");
        }
    }
}
