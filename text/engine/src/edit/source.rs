use super::{shifted, EditReceipt};
use crate::items::{ItemKind, Items};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::ops::Range;
#[derive(Clone)]
struct Piece {
    source: Range<usize>,
    style: usize,
    marker: Option<ItemKind>,
}
pub(super) struct StyledSource {
    pieces: Vec<Piece>,
}
impl StyledSource {
    pub fn new(source: &str, items: &Items) -> Self {
        let mut pieces = vec![];
        for item in items.items() {
            if matches!(item.kind, ItemKind::EmptyInline { .. }) {
                // Derived again from the markers around it.
                continue;
            }
            let original = source
                .get(item.source.clone())
                .expect("item outside UTF-8 source");
            let marker = match item.kind {
                ItemKind::InlineBoxStart { .. }
                | ItemKind::InlineBoxEnd { .. }
                | ItemKind::AtomicInline { .. } => Some(item.kind.clone()),
                _ if original == &items.text()[item.bytes.clone()] => None,
                ItemKind::Text => panic!("text item differs from source"),
                _ => Some(item.kind.clone()),
            };
            pieces.push(Piece {
                source: item.source.clone(),
                style: item.style,
                marker,
            })
        }
        Self { pieces }
    }
    pub fn apply(&mut self, e: &EditReceipt) {
        let finish = e.range.start + e.new_text.len();
        let delta = finish as isize - e.range.end as isize;
        let mut before = vec![];
        let mut after = vec![];
        let mut inherited = None;
        let split = self.insertion_split(e);
        for (j, mut p) in self.pieces.drain(..).enumerate() {
            let r = p.source.clone();
            if let Some((first, cut, end, _)) = split {
                if (first..end).contains(&j) {
                    if j >= cut {
                        p.source = finish..finish;
                        after.push(p);
                    } else {
                        before.push(p);
                    }
                    continue;
                }
            }
            if r.end <= e.range.start
                && !(r.is_empty()
                    && r.start == e.range.start
                    && matches!(p.marker, Some(ItemKind::InlineBoxEnd { .. })))
            {
                inherited = Some(p.style);
                before.push(p);
                continue;
            }
            if r.start >= e.range.end {
                if r.start == e.range.start && p.marker.is_none() {
                    inherited = Some(p.style)
                }
                p.source = shifted(r.start, delta)..shifted(r.end, delta);
                after.push(p);
                continue;
            }
            if p.marker.is_none() {
                if r.start <= e.range.start {
                    inherited = Some(p.style)
                }
                if r.start < e.range.start {
                    let mut left = p.clone();
                    left.source.end = e.range.start;
                    before.push(left)
                }
                if r.end > e.range.end {
                    p.source = finish..shifted(r.end, delta);
                    after.push(p)
                }
            } else if matches!(
                p.marker,
                Some(ItemKind::InlineBoxStart { .. } | ItemKind::InlineBoxEnd { .. })
            ) {
                p.source = finish..finish;
                after.push(p)
            }
        }
        if let Some((.., Some(style))) = split {
            inherited = Some(style);
        }
        if !e.new_text.is_empty() {
            before.push(Piece {
                source: e.range.start..finish,
                style: inherited.unwrap_or(0),
                marker: None,
            })
        }
        before.append(&mut after);
        self.pieces = before;
    }
    /// Where an insertion lands among the box edges at its offset: at the
    /// deepest point of the run of edges there, the earliest of equals, so
    /// text typed into an empty box goes inside it, text at a box's start or
    /// end edge goes inside that box, and between one box's end and the
    /// next one's start it stays with the text before. Returns the run, the
    /// cut and the style of the box the text joins.
    fn insertion_split(&self, e: &EditReceipt) -> Option<(usize, usize, usize, Option<usize>)> {
        if !e.range.is_empty() {
            return None;
        }
        let at = e.range.start;
        let edge = |p: &Piece| {
            p.source == (at..at)
                && matches!(
                    p.marker,
                    Some(ItemKind::InlineBoxStart { .. } | ItemKind::InlineBoxEnd { .. })
                )
        };
        let first = self.pieces.iter().position(edge)?;
        let end = first + self.pieces[first..].iter().take_while(|p| edge(p)).count();
        let (mut depth, mut best, mut cut) = (0, 0, first);
        for (j, p) in self.pieces[first..end].iter().enumerate() {
            depth += match p.marker {
                Some(ItemKind::InlineBoxStart { .. }) => 1,
                _ => -1,
            };
            if depth > best {
                (best, cut) = (depth, first + j + 1);
            }
        }
        let style = if cut > first {
            Some(self.pieces[cut - 1].style)
        } else {
            Some(self.pieces[first].style)
        };
        Some((first, cut, end, style))
    }
    pub fn window(&self, result: &mut Items, source: &str, range: Range<usize>) {
        for p in &self.pieces {
            if let Some(kind) = &p.marker {
                let at = p.source.start;
                if at < range.start
                    || at > range.end
                    || at == range.start
                        && range.start > 0
                        && matches!(kind, ItemKind::InlineBoxEnd { .. })
                    || at == range.end
                        && range.end < source.len()
                        && !matches!(kind, ItemKind::InlineBoxEnd { .. })
                {
                    continue;
                }
                let start = at - range.start;
                let end = p.source.end.min(range.end) - range.start;
                result.push(kind.clone(), start..end, p.style);
            } else {
                let a = p.source.start.max(range.start);
                let b = p.source.end.min(range.end);
                if a < b {
                    result.push_text(&source[a..b], a - range.start, p.style)
                }
            }
        }
    }
}
