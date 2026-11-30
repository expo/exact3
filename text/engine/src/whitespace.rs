use crate::items::*;
use exact_layout::{TextStyle, WhiteSpace};
use exact_text_tables::{east_asian_width, script, EastAsianWidth, Script};
pub fn collapses(mode: WhiteSpace) -> bool {
    matches!(
        mode,
        WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
    )
}
pub fn wraps(mode: WhiteSpace) -> bool {
    !matches!(mode, WhiteSpace::Pre | WhiteSpace::Nowrap)
}
fn wide(ch: char) -> bool {
    matches!(
        east_asian_width(ch),
        EastAsianWidth::W | EastAsianWidth::F | EastAsianWidth::H
    ) && script(ch) != Script::Hangul
}
pub fn phase_one(items: &Items, styles: &[TextStyle]) -> Flow {
    collapsed(items, styles, true)
}
/// `phase_one`, reading past out-of-flow places when `places` is set: a
/// development paragraph can leave that out (`PlaceRule::Collapsing`).
pub(crate) fn collapsed(items: &Items, styles: &[TextStyle], places: bool) -> Flow {
    let mut raw = vec![];
    let mut edges = vec![];
    for item in items.items() {
        if item.bytes.is_empty() {
            edges.push((raw.len(), item.clone()));
            continue;
        }
        for (i, ch) in items.text()[item.bytes.clone()].char_indices() {
            let source = if item.kind == ItemKind::Text {
                item.source.start + i..item.source.start + i + ch.len_utf8()
            } else {
                item.source.clone()
            };
            raw.push(Cell {
                byte: 0,
                ch,
                source,
                kind: item.kind.clone(),
                style: item.style,
            });
        }
    }
    let mut flow = Flow::default();
    let mut map = vec![0; raw.len() + 1];
    let mut i = 0;
    while i < raw.len() {
        let start = i;
        let mut c = raw[i].clone();
        let mode = styles[c.style].white_space;
        i += 1;
        if c.ch == '\r' && raw.get(i).is_some_and(|v| v.ch == '\n') {
            c.source.end = raw[i].source.end;
            i += 1
        }
        if c.ch == '\r' {
            c.ch = '\n'
        }
        let mut emit = true;
        if collapses(mode) && matches!(c.ch, ' ' | '\n' | '\t') {
            let mut segment = c.ch == '\n';
            if mode != WhiteSpace::PreLine || !segment {
                while let Some(v) = raw.get(i) {
                    if styles[v.style].white_space != mode
                        || !matches!(v.ch, ' ' | '\t' | '\n' | '\r')
                        || mode == WhiteSpace::PreLine && matches!(v.ch, '\n' | '\r')
                    {
                        break;
                    }
                    segment |= matches!(v.ch, '\n' | '\r');
                    c.source.end = v.source.end;
                    i += 1;
                }
                // The characters on each side, read past any out-of-flow
                // place: a place is no character of the text.
                let prev = flow
                    .cells
                    .iter()
                    .rev()
                    .find(|v| !(places && v.kind.place()));
                let prev = prev.map(|v| v.ch);
                let next = raw[i..].iter().find(|v| !(places && v.kind.place()));
                let next = next.map(|v| v.ch);
                emit = !(segment
                    && (prev.is_some_and(wide) && next.is_some_and(wide)
                        || prev == Some('\u{200b}')
                        || next == Some('\u{200b}'))
                    || mode == WhiteSpace::PreLine
                        && (prev == Some('\n') || matches!(next, Some('\n' | '\r'))));
                c.ch = ' ';
                c.kind = ItemKind::Text;
                // A collapsible space after a collapsible space is removed
                // even across an empty inline's paint position, a bidi
                // control or an out-of-flow box's place, which are not
                // characters of the text (CSS Text 3 §4.1.1).
                let previous = flow.cells.iter().rev().find(|v| {
                    !matches!(
                        v.kind,
                        ItemKind::EmptyInline { .. } | ItemKind::BidiControl(_)
                    ) && !(places && v.kind.place())
                });
                if previous.is_some_and(|v| {
                    v.ch == ' '
                        && v.kind == ItemKind::Text
                        && collapses(styles[v.style].white_space)
                }) && flow.cells.last().is_some_and(|v| v.ch != ' ')
                {
                    emit = false;
                }
            }
        }
        // The first of a run of collapsed spaces is the one kept: a box
        // that opens or closes among the spaces after it does so after the
        // kept space.
        map[start] = flow.text.len();
        if emit {
            flow.push_cell(c)
        }
        map[start + 1..i].fill(flow.text.len());
    }
    map[raw.len()] = flow.text.len();
    for (index, mut edge) in edges {
        edge.bytes = map[index]..map[index];
        flow.edges.push(edge)
    }
    flow
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trailing {
    Remove,
    Hang,
    Keep,
}
pub fn phase_two(mode: WhiteSpace) -> Trailing {
    match mode {
        WhiteSpace::PreWrap => Trailing::Hang,
        WhiteSpace::BreakSpaces | WhiteSpace::Pre => Trailing::Keep,
        _ => Trailing::Remove,
    }
}
