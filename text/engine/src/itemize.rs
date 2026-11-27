use crate::{
    bidi::Paragraph,
    items::{Flow, ItemKind},
};
use exact_layout::{BidiLevel, FontId, LayoutUnit, NodeKey, Shaper, TextStyle, VerticalAlign};
use exact_text_tables::{bidi_bracket, script, script_extensions, BidiBracketType, Script};
use std::ops::Range;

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
fn scripts(flow: &Flow) -> (Vec<Script>, usize) {
    let mut out = vec![Script::Common; flow.cells.len()];
    let mut open = vec![];
    let mut choices: Vec<Script> = vec![];
    let mut start = 0;
    let mut committed = 0;
    for (i, c) in flow.cells.iter().enumerate() {
        let mut allowed = script_extensions(c.ch)
            .iter()
            .copied()
            .filter(|s| specific(*s))
            .collect::<Vec<_>>();
        if let Some((partner, kind)) = bidi_bracket(c.ch) {
            match kind {
                BidiBracketType::Open => open.push((partner, i)),
                BidiBracketType::Close => {
                    if let Some(j) = open.iter().rposition(|&(p, _)| p == c.ch) {
                        let k = open[j].1;
                        open.truncate(j);
                        if k < start && specific(out[k]) {
                            allowed = vec![out[k]]
                        }
                    }
                }
            }
        }
        if allowed.is_empty() {
            continue;
        }
        if choices.is_empty() {
            choices = allowed
        } else {
            let joint: Vec<_> = choices
                .iter()
                .copied()
                .filter(|s| allowed.contains(s))
                .collect();
            if joint.is_empty() {
                out[start..i].fill(choices[0]);
                start = i;
                choices = allowed
            } else {
                choices = joint
            }
        }
        if specific(script(c.ch)) {
            committed = flow.byte(i + 1)
        }
    }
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
fn special(kind: &ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::AtomicInline { .. } | ItemKind::Tab | ItemKind::ForcedBreak
    )
}
fn edges(flow: &Flow) -> Vec<Edge> {
    let mut stack = vec![];
    let mut edges = vec![];
    for e in &flow.edges {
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
    let (scripts, committed_through) = scripts(flow);
    let edges = edges(flow);
    let splits: Vec<_> = edges.iter().filter(|e| e.split).map(|e| e.byte).collect();
    let mut boxes: Vec<InlineBox> = vec![];
    let mut contexts = vec![];
    let mut active = None;
    for edge in &flow.edges {
        contexts.resize(flow.index(edge.bytes.start), active);
        match edge.kind {
            ItemKind::InlineBoxStart {
                node,
                vertical_align,
                ..
            } => {
                let key = boxes.len();
                boxes.push(InlineBox {
                    parent: active,
                    node,
                    align: vertical_align,
                    style: edge.style,
                });
                active = Some(key)
            }
            ItemKind::InlineBoxEnd { .. } => active = active.and_then(|j| boxes[j].parent),
            _ => (),
        }
    }
    contexts.resize(flow.cells.len(), active);
    let mut runs = vec![];
    // Removed format characters belong to the surrounding shaping run. In
    // particular, a discretionary hyphen inside a joining word stays invisible.
    let mut preceding = bidi.base;
    let levels: Vec<_> = bidi
        .levels
        .iter()
        .map(|level| {
            preceding = level.unwrap_or(preceding);
            preceding
        })
        .collect();
    let mut i = 0;
    while i < flow.cells.len() {
        let start = i;
        let c = &flow.cells[i];
        let style = &styles[c.style];
        let level = BidiLevel(levels[i]);
        i += 1;
        while i < flow.cells.len() {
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
        let s = &flow.text[bytes.clone()];
        let fonts = shaper.fallback(s, &style.font, style.lang);
        let clusters = (fonts.len() > 1).then(|| crate::grapheme::boundaries(s));
        let mut consumed = 0;
        for (range, font) in fonts {
            assert!(
                range.start == consumed && range.start < range.end && s.is_char_boundary(range.end),
                "invalid fallback range"
            );
            assert!(
                clusters
                    .as_ref()
                    .is_none_or(|bounds| bounds.binary_search(&range.end).is_ok()),
                "fallback split a grapheme"
            );
            consumed = range.end;
            runs.push(Run {
                bytes: bytes.start + range.start..bytes.start + range.end,
                level,
                font,
                script: scripts[start],
                style: c.style,
            });
        }
        assert_eq!(consumed, s.len(), "font fallback left text uncovered");
    }
    Itemization {
        runs,
        committed_through,
        edges,
        boxes,
        contexts,
    }
}
