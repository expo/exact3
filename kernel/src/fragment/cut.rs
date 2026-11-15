//! @ref LLP 1093 D3–D5 — the cut: a walk over the flow thread in document
//! order, as Chrome 154 breaks, and Chrome's column balancer over it.
//!
//! Each candidate break gets an *appeal* (Chrome's term), best first:
//! perfect; violating `orphans`/`widows`; violating `break-*: avoid`. When
//! the next line or box would cross the column's end, the walk breaks at the
//! latest candidate of the best appeal seen since the column began; a forced
//! break ends the column wherever it is. Every column consumes box height
//! or takes at least one line or box, so the walk always makes progress.

use super::build::{self, Flow, Para};
use super::{Column, Columns, Fragment, FragmentRefusal, Placement};
use crate::arena::NodeArena;
use crate::generated::{AlignContent, ColumnFill, Direction, NodeType, StyleMask};
use crate::id::AxisOffer;
use crate::layout::LayoutTree;
use crate::text::{TextMeasureRequest, TextMeasurer, TextRun};
use crate::Dimension;

/// What one container's cut publishes.
#[derive(Debug, Default)]
pub(crate) struct Cut {
    pub used_height: Option<f32>,
    pub overflow: Option<taffy::Rect<f32>>,
    pub columns: Columns,
    pub placements: Vec<(u32, Placement)>,
    pub fragments: Vec<(u32, Vec<super::Fragment>)>,
    pub refusals: Vec<(u32, FragmentRefusal)>,
    /// Walks the cut took (LLP 1093 §3's probe).
    #[cfg(test)]
    pub walks: usize,
    /// The container's border box once its used height applies.
    pub size: (f32, f32),
    /// Whether an absolutely positioned box in the flow placed against the
    /// container's final size counts in its overflow.
    pub absolutes: bool,
}

// A unit of the walk: an atom, or one line box of an expanded paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Pos {
    pub atom: usize,
    pub line: usize,
}

// Chrome's break appeal, worst first.
const AVOID: u8 = 1;
const ORPHANS_WIDOWS: u8 = 2;
const PERFECT: u8 = 3;
const EPSILON: f32 = 0.01;

/// One walk at one column height.
#[derive(Debug, Default)]
pub(super) struct Walk {
    /// Where each column starts, and the flow-thread y it shows at its top.
    pub starts: Vec<(Pos, f32)>,
    /// Extra line placement for the paragraph continued at each start.
    /// Box height consumption stays in `starts`, independently of its lines.
    pub text_shifts: Vec<f32>,
    /// The least addition to the column height that would let some column
    /// end later than it does; `None` when none would (forced breaks).
    pub shortage: Option<f32>,
    /// Kernel-only monolithic atoms that did not fit their column.
    pub refused: Vec<usize>,
    /// The tallest unit a column took whole although it was taller than the
    /// column: a piece nothing could break (a paragraph whose host gave no
    /// lines is one), which a balanced height is never lower than.
    pub unbroken: f32,
}

pub(super) struct Cutter<'a> {
    pub flow: Flow,
    arena: &'a NodeArena,
    measurer: &'a mut dyn TextMeasurer,
    /// Where the flow thread starts: the container's content top.
    pub top: f32,
    /// Walks run, for the probe (LLP 1093 §3).
    #[cfg(test)]
    pub walks: usize,
}

impl<'a> Cutter<'a> {
    pub(super) fn new(
        flow: Flow,
        arena: &'a NodeArena,
        measurer: &'a mut dyn TextMeasurer,
        top: f32,
    ) -> Self {
        Cutter {
            flow,
            arena,
            measurer,
            top,
            #[cfg(test)]
            walks: 0,
        }
    }

    // A paragraph's line boxes, asked of the host once (D6): the walk asks
    // only when the paragraph would cross a column's end.
    fn expand(&mut self, para: usize) {
        let p = &self.flow.paras[para];
        if p.lines.is_some() {
            return;
        }
        let bottoms = lines(self.arena, self.measurer, p.slot, p.width).1;
        self.flow.paras[para].lines = Some(bottoms);
    }

    // Expand every paragraph whose lines are unknown among atoms
    // `from..to`; whether there was one.
    fn expand_between(&mut self, from: usize, to: usize) -> bool {
        let mut any = false;
        for atom in from..to {
            if let Some(p) = self.flow.atoms[atom].para {
                if self.flow.paras[p].lines.is_none() {
                    self.expand(p);
                    any = true;
                }
            }
        }
        any
    }

    fn lines_of(&self, atom: usize) -> Option<&[f32]> {
        let para = self.flow.atoms[atom].para?;
        self.flow.paras[para]
            .lines
            .as_deref()
            .filter(|l| !l.is_empty())
    }

    pub(super) fn units(&self, atom: usize) -> usize {
        self.lines_of(atom).map_or(1, |lines| {
            let a = &self.flow.atoms[atom];
            let p = &self.flow.paras[a.para.unwrap()];
            lines.len()
                + usize::from(
                    p.line_offset > 0.0
                        && a.bottom > p.content_top + lines[lines.len() - 1] + EPSILON,
                )
        })
    }

    fn unit(&self, pos: Pos) -> (f32, f32) {
        let atom = &self.flow.atoms[pos.atom];
        match self.lines_of(pos.atom) {
            Some(lines) => {
                let top = atom.para.map_or(0.0, |p| self.flow.paras[p].content_top);
                if pos.line == lines.len() {
                    return (top + lines[lines.len() - 1], atom.bottom);
                }
                let start = if pos.line == 0 {
                    atom.top
                } else {
                    top + lines[pos.line - 1]
                };
                let end = if pos.line + 1 == self.units(pos.atom) {
                    atom.bottom
                } else {
                    top + lines[pos.line]
                };
                (start, end)
            }
            None => (atom.top, atom.bottom),
        }
    }

    fn placed_unit(&self, pos: Pos, first: Pos, shift: f32) -> (f32, f32) {
        let (top, bottom) = self.unit(pos);
        if pos.atom != first.atom || shift == 0.0 {
            return (top, bottom);
        }
        let atom = &self.flow.atoms[pos.atom];
        let end = atom.para.and_then(|p| {
            self.lines_of(pos.atom)
                .and_then(|lines| lines.get(pos.line))
                .map(|line| self.flow.paras[p].content_top + line)
        });
        (
            top + shift,
            end.map_or(bottom, |end| (end + shift).max(bottom)),
        )
    }

    fn restart(&self, pos: Pos, restart: f32, limit: f32) -> ((Pos, f32), f32) {
        let Some(p) = self.flow.atoms[pos.atom].para.map(|p| &self.flow.paras[p]) else {
            return ((pos, restart), 0.0);
        };
        if p.line_offset == 0.0 || self.lines_of(pos.atom).is_none() {
            return ((pos, restart), 0.0);
        }
        // Consume the column's unused height only while the remaining
        // lines still fit in the box, including at a class C break, which
        // consumes leading placement before any line has been taken.
        let lines = self.lines_of(pos.atom).unwrap();
        let taken = pos.line.checked_sub(1).map_or(0.0, |i| lines[i]);
        let remaining = lines[lines.len() - 1] - taken;
        let consumed = restart
            .max(limit)
            .min(self.flow.atoms[pos.atom].bottom - remaining);
        let line_top = if pos.line == 0 {
            p.content_top
        } else {
            self.unit(pos).0
        };
        ((pos, consumed), (consumed - line_top).max(0.0))
    }

    fn next(&self, pos: Pos) -> Option<Pos> {
        if pos.line + 1 < self.units(pos.atom) {
            Some(Pos {
                atom: pos.atom,
                line: pos.line + 1,
            })
        } else if pos.atom + 1 < self.flow.atoms.len() {
            Some(Pos {
                atom: pos.atom + 1,
                line: 0,
            })
        } else {
            None
        }
    }

    // The break before `pos`, in a column that began at `first`: its appeal,
    // whether it is forced, and where the next column would start (D3).
    fn candidate(&self, pos: Pos, first: Pos) -> (u8, bool, f32) {
        let atom = &self.flow.atoms[pos.atom];
        if pos.line == 0 {
            return if atom.forced {
                (PERFECT, true, atom.top - atom.margin)
            } else {
                (if atom.avoid { AVOID } else { PERFECT }, false, atom.top)
            };
        }
        let p: &Para = &self.flow.paras[atom.para.expect("a line is a paragraph's")];
        let total = self.lines_of(pos.atom).unwrap().len() as u32;
        if pos.line as u32 == total {
            return (
                if p.avoid { AVOID } else { PERFECT },
                false,
                self.unit(pos).0,
            );
        }
        let before = pos.line as u32;
        let here = if first.atom == pos.atom {
            before - first.line as u32
        } else {
            before
        };
        // Chrome 154 scores `widows` only when the paragraph has room for
        // both rules (L >= orphans + widows); `orphans` always (D4).
        let short =
            here < p.orphans || (total - before < p.widows && total >= p.orphans + p.widows);
        let mut appeal = if short { ORPHANS_WIDOWS } else { PERFECT };
        if p.avoid {
            appeal = appeal.min(AVOID);
        }
        (appeal, false, self.unit(pos).0)
    }

    /// Cut the flow thread into columns of height `h` (D4).
    pub(super) fn walk(&mut self, h: f32) -> Walk {
        #[cfg(test)]
        {
            self.walks += 1;
        }
        let mut out = Walk::default();
        if self.flow.atoms.is_empty() {
            return out;
        }
        let mut start = (Pos { atom: 0, line: 0 }, self.top);
        let mut text_shift = 0.0;
        loop {
            out.starts.push(start);
            out.text_shifts.push(text_shift);
            let (first, s) = start;
            let limit = s + h;
            let mut best: Option<(u8, Pos, f32)> = None;
            let mut pos = first;
            let next = loop {
                if pos != first {
                    let (appeal, forced, mut restart) = self.candidate(pos, first);
                    if pos.atom == first.atom && pos.line > 0 {
                        restart += text_shift;
                    }
                    if forced {
                        break Some((pos, restart));
                    }
                    if best.is_none_or(|b| appeal >= b.0) {
                        best = Some((appeal, pos, restart));
                    }
                }
                if pos.line == 0 && h > EPSILON {
                    if let Some(p) = self.flow.atoms[pos.atom].para.map(|p| &self.flow.paras[p]) {
                        if p.line_offset > 0.0
                            && self.arena.style(p.slot).display != crate::Display::Grid
                            && p.content_top
                                + if pos.atom == first.atom {
                                    text_shift
                                } else {
                                    0.0
                                }
                                > s + EPSILON
                        {
                            let appeal = if p.avoid { AVOID } else { PERFECT };
                            if best.is_none_or(|b| appeal >= b.0) {
                                // Class C: the box can consume its leading
                                // placement before its anonymous item breaks.
                                best = Some((appeal, pos, limit));
                            }
                        }
                    }
                }
                let (_, bottom) = self.placed_unit(pos, first, text_shift);
                if bottom > limit + EPSILON {
                    let atom = &self.flow.atoms[pos.atom];
                    if let (Some(para), 0, None) = (
                        atom.para,
                        pos.line,
                        atom.para.and_then(|p| self.flow.paras[p].lines.as_ref()),
                    ) {
                        self.expand(para);
                        if self.units(pos.atom) > 1 {
                            continue;
                        }
                    }
                    let atom = &self.flow.atoms[pos.atom];
                    if atom.refusal.is_some() {
                        out.refused.push(pos.atom);
                    }
                    // A better candidate, or a later one of the best
                    // appeal, may lie between the lines of a paragraph this
                    // column holds whole: ask for those lines, and walk the
                    // column again.
                    if let Some((appeal, at, _)) = best {
                        let from = if appeal < PERFECT {
                            first.atom
                        } else {
                            at.atom
                        };
                        if self.expand_between(from, pos.atom) {
                            break Some(start);
                        }
                    }
                    let over = bottom - limit;
                    out.shortage = Some(out.shortage.map_or(over, |s: f32| s.min(over)));
                    if let Some((_, at, restart)) = best {
                        break Some((at, restart));
                    }
                    // The first unit is taller than the column: it starts
                    // the column and overflows it.
                    out.unbroken = out.unbroken.max(bottom - self.unit(pos).0);
                    break self.next(pos).map(|n| (n, self.candidate(n, first).2));
                }
                match self.next(pos) {
                    Some(n) => pos = n,
                    None => break None,
                }
            };
            match next {
                // Walked again, with more paragraphs' lines.
                Some(n) if n == start => {
                    out.starts.pop();
                    out.text_shifts.pop();
                }
                Some((pos, restart)) => {
                    (start, text_shift) = self.restart(pos, restart, limit);
                }
                None => return out,
            }
        }
    }

    /// The flow thread's height below the first column's top.
    pub(super) fn height(&self) -> f32 {
        self.flow
            .atoms
            .last()
            .map_or(0.0, |a| (a.bottom - self.top).max(0.0))
    }

    /// Chrome's balancer (D5): start at the content's height over `n` (each
    /// run between forced breaks shares the columns its height asks for),
    /// clamped to `cap` and kept no lower than the tallest unbreakable piece,
    /// then stretch by the walk's shortage while it needs more than `n`
    /// columns and the height is below the cap.
    pub(super) fn balance(&mut self, n: usize, cap: f32) -> (f32, Walk) {
        let mut runs = Vec::new();
        let mut from = self.top;
        let mut tallest = 0f32;
        for (i, atom) in self.flow.atoms.iter().enumerate() {
            if i > 0 && atom.forced {
                runs.push(self.flow.atoms[i - 1].bottom - from);
                from = atom.top - atom.margin;
            }
            if atom.para.is_none() {
                tallest = tallest.max(atom.bottom - atom.top);
            }
        }
        runs.push(self.flow.atoms.last().map_or(0.0, |a| a.bottom) - from);
        let mut breaks = vec![0usize; runs.len()];
        for _ in runs.len()..n {
            let mut at = 0;
            for i in 1..runs.len() {
                if runs[i] / (breaks[i] + 1) as f32 > runs[at] / (breaks[at] + 1) as f32 {
                    at = i;
                }
            }
            breaks[at] += 1;
        }
        let guess = runs
            .iter()
            .zip(&breaks)
            .map(|(r, b)| r / (*b + 1) as f32)
            .fold(0f32, f32::max);
        let mut h = guess.max(tallest).min(cap);
        loop {
            let walk = self.walk(h);
            if walk.unbroken > h + EPSILON && h < cap - EPSILON {
                h = walk.unbroken.min(cap);
                continue;
            }
            match walk.shortage {
                Some(more) if walk.starts.len() > n && h < cap - EPSILON && more > 0.0 => {
                    h = (h + more).min(cap);
                }
                _ => return (h, walk),
            }
        }
    }

    pub(super) fn column_of(walk: &Walk, pos: Pos) -> usize {
        walk.starts.partition_point(|(p, _)| *p <= pos).max(1) - 1
    }
}

/// A paragraph's metrics and line-box bottoms at a content width, from the
/// host's engine (D6); no bottoms when it answers none.
pub(super) fn lines(
    arena: &NodeArena,
    measurer: &mut dyn TextMeasurer,
    slot: u32,
    width: f32,
) -> (f32, Vec<f32>) {
    let mut bottoms = Vec::new();
    let mut runs: Vec<TextRun<'_>> = Vec::new();
    arena.text_runs(slot, &mut runs);
    let Some(stamp) = arena.paragraph_stamp(slot) else {
        return (0.0, bottoms);
    };
    if runs.is_empty() {
        return (0.0, bottoms);
    }
    let request = TextMeasureRequest {
        atoms: arena.markup_atoms(slot),
        runs: &runs,
        paragraph: arena.paragraph(slot),
        width: AxisOffer::Definite(width.max(0.0)),
        height: AxisOffer::MaxContent,
        exclusions: &[],
    };
    if request.paragraph.markup != crate::text::Markup::Markdown {
        measurer.lines(&stamp, &request, &mut bottoms);
    }
    // The height its lines take, or the measure's when it gives none.
    let height = match bottoms.last() {
        Some(&last) => last,
        None => measurer.measure_identified(&stamp, &request).height,
    };
    (height, bottoms)
}

/// Cut `slot`, a laid-out multi-column container (D3–D7).
pub(crate) fn container(
    arena: &NodeArena,
    tree: &LayoutTree,
    measurer: &mut dyn TextMeasurer,
    slot: u32,
) -> Cut {
    let Some(node) = arena.taffy(slot) else {
        return Cut::default();
    };
    let Some(m) = super::taffy_multicol(arena, slot) else {
        return Cut::default();
    };
    let s = arena.style(slot);
    let l = tree.layout(node);
    let (p, b) = (l.padding, l.border);
    let rtl = arena.computed_style(slot, StyleMask::INHERITED).direction == Direction::Rtl;
    let gutter_left = if rtl { l.scrollbar_size.width } else { 0.0 };
    let (x0, y0) = (p.left + b.left + gutter_left, p.top + b.top);
    // The block axis outside the content box: padding, borders and a bottom gutter
    let inset_v = p.top + p.bottom + b.top + b.bottom + l.scrollbar_size.height;
    let u = (l.size.width - p.left - p.right - b.left - b.right - l.scrollbar_size.width).max(0.0);
    let (n, w) = m.columns(u);
    let n = n as usize;
    let gap = m.gap;
    let left = |k: usize| {
        let at = taffy::layout_unit::q(k as f32 * taffy::layout_unit::add(w, gap));
        if rtl {
            u - w - at
        } else {
            at
        }
    };
    let text = arena.node_type(slot) == NodeType::Text;
    let flow = if text {
        let (height, _) = lines(arena, measurer, slot, w);
        build::text(arena, slot, y0, w, height)
    } else {
        build::flow(arena, tree, slot)
    };
    let mut cutter = Cutter::new(flow, arena, measurer, y0);
    // Read the height bounds as layout resolved them, border box (Taffy
    // patch 30): only layout knows whether a percentage had a definite basis
    let (min_outer, max_outer) = tree.multicol_bounds(node);
    let definite = s.height != Dimension::Auto;
    let max = max_outer.map(|v| (v - inset_v).max(0.0));
    let content = (l.size.height - inset_v).max(0.0);
    let (h, walk, used) = match (definite, max, s.column_fill) {
        (true, _, ColumnFill::Auto) => {
            // As tall as the content while it fits one column, as Chrome
            // sizes the columns `align-content` moves.
            let walk = cutter.walk(content);
            let h = if walk.starts.len() > 1 {
                content
            } else {
                tallest_column(&cutter, &walk)
            };
            (h, walk, None)
        }
        (true, _, ColumnFill::Balance) => {
            let (h, walk) = cutter.balance(n, content);
            (h, walk, None)
        }
        (false, Some(cap), ColumnFill::Auto) => {
            // As an automatic height while the content fits the cap.
            let walk = cutter.walk(cap);
            let h = if walk.starts.len() > 1 {
                cap
            } else {
                tallest_column(&cutter, &walk)
            };
            (h, walk, None)
        }
        (false, Some(cap), ColumnFill::Balance) => {
            let (h, walk) = cutter.balance(n, cap);
            (h, walk, Some(h))
        }
        (false, None, ColumnFill::Auto) => {
            // One column as tall as the content, but for forced breaks.
            let walk = cutter.walk(f32::INFINITY);
            let tallest = tallest_column(&cutter, &walk);
            let used = (walk.starts.len() > 1).then_some(tallest);
            (tallest, walk, used)
        }
        (false, None, ColumnFill::Balance) => {
            let cap = cutter.height();
            let (h, walk) = cutter.balance(n, cap);
            (h, walk, Some(h))
        }
    };
    let h = if h.is_finite() {
        h
    } else {
        tallest_column(&cutter, &walk)
    };
    let used = if cutter.flow.atoms.is_empty() && !text {
        None
    } else {
        used
    };
    let height = match used {
        Some(columns) => {
            let mut outer = columns + inset_v;
            if let Some(v) = max_outer {
                outer = outer.min(v);
            }
            if let Some(v) = min_outer {
                outer = outer.max(v);
            }
            outer
        }
        None => l.size.height,
    };
    let free = taffy::layout_unit::sub(taffy::layout_unit::sub(height, inset_v), h);
    let align = align(arena.effective_style(slot).align_content, free);
    let pitch = match (definite, s.column_fill) {
        (true, ColumnFill::Auto) => content,
        _ => h,
    };
    publish(
        &cutter,
        &walk,
        Geometry {
            x0,
            y0,
            align,
            w,
            h,
            pitch,
            n,
            gap,
            left: &left,
        },
        slot,
        text,
        used,
        Outer {
            width: l.size.width,
            height,
            border: b,
            padding: p,
            // Taffy reserves a vertical scrollbar's gutter on the left in RTL
            gutter: (
                if rtl { 0.0 } else { l.scrollbar_size.width },
                l.scrollbar_size.height,
            ),
            scrolls: s.overflow_x != crate::Overflow::Visible
                || s.overflow_y != crate::Overflow::Visible,
        },
        tree,
    )
}

fn tallest_column(cutter: &Cutter<'_>, walk: &Walk) -> f32 {
    let mut tallest = 0f32;
    for (k, &(_, s)) in walk.starts.iter().enumerate() {
        let end = walk.starts.get(k + 1).map(|(p, _)| *p);
        let mut pos = walk.starts[k].0;
        let mut bottom = s;
        loop {
            bottom = bottom.max(
                cutter
                    .placed_unit(pos, walk.starts[k].0, walk.text_shifts[k])
                    .1,
            );
            match cutter.next(pos) {
                Some(n) if Some(n) != end => pos = n,
                _ => break,
            }
        }
        tallest = tallest.max(bottom - s);
    }
    tallest
}

/// How far `align-content` moves the columns down: they are one alignment
/// subject (CSS Box Alignment 3 §5.1), so a distribution falls back as a
/// block container's does (vendored Taffy's patch 53).
fn align(v: AlignContent, free: f32) -> f32 {
    match v {
        AlignContent::End | AlignContent::FlexEnd => free,
        AlignContent::Center => free / 2.0,
        AlignContent::SpaceAround | AlignContent::SpaceEvenly => (free / 2.0).max(0.0),
        AlignContent::Normal
        | AlignContent::Start
        | AlignContent::FlexStart
        | AlignContent::Stretch
        | AlignContent::SpaceBetween => 0.0,
    }
}

struct Geometry<'a> {
    x0: f32,
    y0: f32,
    align: f32,
    w: f32,
    h: f32,
    /// The column height the walk broke at, which an absolutely positioned
    /// box below the last column steps on by.
    pitch: f32,
    n: usize,
    gap: f32,
    left: &'a dyn Fn(usize) -> f32,
}

struct Outer {
    width: f32,
    height: f32,
    scrolls: bool,
    border: taffy::Rect<f32>,
    padding: taffy::Rect<f32>,
    /// The scrollbar gutters at the right and bottom edges, outside the client box
    gutter: (f32, f32),
}

#[allow(clippy::too_many_arguments)]
fn publish(
    cutter: &Cutter<'_>,
    walk: &Walk,
    g: Geometry<'_>,
    slot: u32,
    text: bool,
    used: Option<f32>,
    outer: Outer,
    tree: &LayoutTree,
) -> Cut {
    let mut cut = Cut {
        used_height: used,
        #[cfg(test)]
        walks: cutter.walks,
        size: (outer.width, outer.height),
        absolutes: !cutter.flow.absolutes.is_empty(),
        ..Cut::default()
    };
    let flow = &cutter.flow;
    let cols = walk.starts.len();
    let aligned_y = taffy::layout_unit::add(g.y0, g.align);
    let shift = |k: usize| ((g.left)(k), taffy::layout_unit::sub(aligned_y, walk.starts[k].1));
    let mut right = 0f32;
    let mut bottom = 0f32;
    let mut leftmost = 0f32;
    let mut extend = |x: f32, y: f32, w: f32, h: f32| {
        leftmost = leftmost.min(x);
        right = right.max(x + w);
        bottom = bottom.max(y + h);
    };
    for k in 0..cols.max(g.n) {
        let column = Column {
            x: g.x0 + (g.left)(k),
            y: aligned_y,
            width: g.w,
            height: g.h,
            holds: k < cols,
        };
        if column.holds {
            extend(column.x, column.y, column.width, column.height);
        }
        cut.columns.columns.push(column);
    }
    cut.columns.gap = g.gap;
    // Each paragraph's line range in column `k`.
    let range = |atom: usize, k: usize| -> (u32, u32) {
        let total = cutter.lines_of(atom).map_or(0, <[f32]>::len);
        if total == 0 {
            return (0, 0);
        }
        let start = match walk.starts[k].0 {
            p if p.atom == atom => p.line.min(total),
            _ => 0,
        };
        let end = match walk.starts.get(k + 1) {
            Some((p, _)) if p.atom == atom => p.line.min(total),
            _ => total,
        };
        (start as u32, end as u32)
    };
    if text && cols > 1 {
        let frags = (0..cols)
            .map(|k| {
                let (dx, dy) = shift(k);
                Fragment {
                    x: g.x0 + (g.left)(k),
                    y: aligned_y,
                    width: g.w,
                    height: g.h,
                    lines: range(0, k),
                    dx,
                    dy,
                }
            })
            .collect();
        cut.fragments.push((slot, frags));
    }
    for b in &flow.boxes {
        let first = Pos {
            atom: b.first,
            line: 0,
        };
        let mut cf = walk
            .starts
            .iter()
            .position(|(p, _)| *p == first)
            .unwrap_or_else(|| Cutter::column_of(walk, first));
        if flow.atoms[b.first]
            .para
            .is_some_and(|p| flow.paras[p].line_offset > 0.0)
        {
            cf = cf.min(walk.starts.partition_point(|(_, s)| *s <= b.top).max(1) - 1);
        }
        let last = Pos {
            atom: b.last,
            line: cutter.units(b.last) - 1,
        };
        let cl = Cutter::column_of(walk, last);
        if cf == cl {
            let (dx, dy) = shift(cf);
            extend(b.x + dx, b.top + dy, b.width, b.bottom - b.top);
            cut.placements
                .push((b.slot, Placement { dx, dy, size: None }));
            continue;
        }
        let mut rects = Vec::with_capacity(cl - cf + 1);
        for k in cf..=cl {
            let s = walk.starts[k].1;
            let top = if k == cf { b.top } else { s };
            let end = if k == cl { b.bottom } else { s + g.h };
            let (dx, dy) = shift(k);
            rects.push((b.x + dx, top + dy, (end - top).max(0.0), k));
        }
        let ux = rects.iter().map(|r| r.0).fold(f32::INFINITY, f32::min);
        let uy = rects.iter().map(|r| r.1).fold(f32::INFINITY, f32::min);
        let ur = rects
            .iter()
            .map(|r| r.0 + b.width)
            .fold(f32::NEG_INFINITY, f32::max);
        let ub = rects
            .iter()
            .map(|r| r.1 + r.2)
            .fold(f32::NEG_INFINITY, f32::max);
        extend(ux, uy, ur - ux, ub - uy);
        let para = flow.atoms[b.first].para.filter(|_| b.first == b.last);
        let frags = rects
            .iter()
            .map(|&(x, y, h, k)| {
                let (dx, dy) = shift(k);
                Fragment {
                    x: x - ux,
                    y: y - uy,
                    width: b.width,
                    height: h,
                    lines: para.map_or((0, 0), |_| range(b.first, k)),
                    dx: taffy::layout_unit::sub(taffy::layout_unit::add(b.x, dx), ux),
                    dy: taffy::layout_unit::sub(taffy::layout_unit::add(b.top, dy), uy)
                        + para.map_or(0.0, |p| {
                            flow.paras[p].line_offset
                                + if walk.starts[k].0.atom == b.first {
                                    walk.text_shifts[k]
                                } else {
                                    0.0
                                }
                        }),
                }
            })
            .collect();
        cut.placements.push((
            b.slot,
            Placement {
                dx: taffy::layout_unit::sub(ux, b.x),
                dy: taffy::layout_unit::sub(uy, b.top),
                size: Some((ur - ux, ub - uy)),
            },
        ));
        cut.fragments.push((b.slot, frags));
    }
    // D10.4: an absolutely positioned box takes the column holding its own
    // flow-thread top, past the content's last column too. Chrome adds the
    // columns' alignment to that top first, and places the box as far below
    // its column's top as the sum lies past the column's start, so
    // `align-content: end` can carry a box several columns on. With
    // `column-fill: auto` at a definite height, Chrome's columns are the
    // content box, and the alignment moves the content inside them.
    let column_top = if g.pitch > g.h { g.y0 } else { aligned_y };
    for a in &flow.absolutes {
        let (dx, dy) = if a.in_flow && cols > 0 {
            let top = a.top + g.align;
            let mut k = walk.starts.partition_point(|(_, s)| *s <= top).max(1) - 1;
            let mut s = walk.starts[k].1;
            if k + 1 == cols && g.pitch > 0.0 && top >= s + g.pitch {
                let more = ((top - s) / g.pitch).floor();
                k += more as usize;
                s += more * g.pitch;
            }
            ((g.left)(k), column_top + g.align - s)
        } else {
            (0.0, 0.0)
        };
        if let Some(node) = cutter.arena.taffy(a.slot) {
            let size = tree.layout(node).size;
            extend(a.x + dx, a.top + dy, size.width, size.height);
        }
        // Its column is part of the overflow too, as in Chrome.
        if a.in_flow && cols > 0 {
            extend(g.x0 + dx, column_top, g.w, g.pitch);
        }
        cut.placements
            .push((a.slot, Placement { dx, dy, size: None }));
    }
    for &atom in &walk.refused {
        if let Some((s, why)) = flow.atoms[atom].refusal {
            cut.refusals.push((s, why));
        }
    }
    // The scrollable overflow (D7): the columns and every translated box,
    // a scroll container's end padding (as Taffy and Chrome count it), and
    // at least the client box (inside the borders and any scrollbar
    // gutter, CSS 2.1 §11.1.1), measured from the
    // padding box's corner as Taffy measures it. Its left edge is kept but
    // only the right and bottom are published (D10.8).
    let (b, p, (gr, gb)) = (outer.border, outer.padding, outer.gutter);
    let (pr, pb) = if outer.scrolls {
        (p.right, p.bottom)
    } else {
        (0.0, 0.0)
    };
    let right = (right + pr).max(outer.width - b.right - gr) - b.left;
    let bottom = (bottom + pb).max(outer.height - b.bottom - gb) - b.top;
    cut.overflow = Some(taffy::Rect {
        left: (leftmost - b.left).min(0.0),
        right,
        top: 0.0,
        bottom,
    });
    cut
}
