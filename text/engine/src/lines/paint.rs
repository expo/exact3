use super::*;
use crate::shaping::{Edges, IsolatedShape, LineSource};
use std::ops::Range;
#[derive(Default, Clone)]
struct Slot {
    advance: f64,
    glyphs: Vec<Glyph>,
    font: FontId,
    source_end: usize,
    above: f64,
    below: f64,
    shift: f64,
    align: VerticalAlign,
}
fn extents(m: FontMetrics, s: &TextStyle) -> (f64, f64) {
    let leading = (height(m, s) - f64::from(m.ascent) - f64::from(m.descent)) * 0.5;
    (
        f64::from(m.ascent) + leading,
        f64::from(m.descent) + leading,
    )
}
fn shift(align: VerticalAlign, above: f64, below: f64, root: (f64, f64), xheight: f64) -> f64 {
    match align {
        VerticalAlign::Sub => -xheight * 0.4,
        VerticalAlign::Super => xheight * 0.6,
        VerticalAlign::Middle => xheight * 0.5 - (above - below) * 0.5,
        VerticalAlign::TextTop => root.0 - above,
        VerticalAlign::TextBottom => below - root.1,
        VerticalAlign::Length(LengthValue::Px(v)) => f64::from(v),
        VerticalAlign::Length(LengthValue::Percent(v)) => f64::from(v) * (above + below),
        _ => 0.,
    }
}
pub(super) const STEPS_PER_CHARGE: usize = 128;

enum Phase {
    Trim,
    Slots,
    Run,
    Shape(IsolatedShape),
    Glyphs(Glyphs, usize),
    Metrics,
    InlineBox(usize),
    TopAndBottom,
    Width,
    Visual(bidi::VisualOrder),
    Emit,
    Cleanup,
    EmitGlyphs {
        glyphs: std::vec::IntoIter<Glyph>,
        source: Range<usize>,
        baseline: LayoutUnit,
        inline: f64,
        font: FontId,
    },
}

enum Glyphs {
    Cached(Range<usize>),
    Shaped(ShapedRun),
}

impl Glyphs {
    fn parts<'a>(&'a self, cache: &'a CachedRun) -> (FontId, &'a [Glyph]) {
        match self {
            Self::Cached(indices) => (cache.shaped.font, &cache.shaped.glyphs[indices.clone()]),
            Self::Shaped(run) => (run.font, &run.glyphs),
        }
    }
}

pub(super) struct PaintJob {
    phase: Phase,
    start: usize,
    end: usize,
    first: usize,
    fit_end: usize,
    ink_end: usize,
    cursor: usize,
    run: usize,
    run_start: usize,
    cluster_end: usize,
    slots: Vec<Slot>,
    root: (f64, f64),
    ascent: f64,
    descent: f64,
    x: f64,
    used: f64,
    available: f64,
    spaces: usize,
    share: f64,
    aligned: f64,
    order: std::vec::IntoIter<usize>,
    glyphs: Vec<PlacedGlyph>,
    atomics: Vec<PlacedAtomic>,
    shape_failure: Option<ShapeFailure>,
    b: CssBreak,
    block: LayoutUnit,
    origin: f64,
    #[cfg(test)]
    pub(super) steps: usize,
}

impl Prepared {
    pub(crate) fn paint(
        &self,
        start: usize,
        b: CssBreak,
        block: LayoutUnit,
        origin: f64,
        available: f64,
        shaper: &mut dyn Shaper,
    ) -> (Line, f64) {
        let mut job = PaintJob::new(self, start, b, block, origin, available);
        loop {
            if let Poll::Ready(line) = job.poll(self, shaper, &mut Budget::new(u32::MAX)) {
                return line;
            }
        }
    }
}

impl PaintJob {
    pub(super) fn new(
        p: &Prepared,
        start: usize,
        b: CssBreak,
        block: LayoutUnit,
        origin: f64,
        available: f64,
    ) -> Self {
        let end = p.flow.index(b.byte);
        let first = p.trim_start[start].min(end);
        let root = extents(p.strut, &p.styles[0]);
        Self {
            phase: Phase::Trim,
            start,
            end,
            first,
            fit_end: p.trim_end[end].max(first),
            ink_end: end,
            cursor: 0,
            run: p
                .runs
                .partition_point(|r| r.run.bytes.end <= p.flow.byte(first)),
            run_start: 0,
            cluster_end: 0,
            slots: Vec::with_capacity(end - start),
            root,
            ascent: root.0,
            descent: root.1,
            x: origin,
            used: 0.,
            available,
            spaces: 0,
            share: 0.,
            aligned: origin,
            order: Default::default(),
            glyphs: Vec::new(),
            atomics: Vec::new(),
            shape_failure: p.shape_failure,
            b,
            block,
            origin,
            #[cfg(test)]
            steps: 0,
        }
    }

    pub(super) fn poll(
        &mut self,
        p: &Prepared,
        shaper: &mut dyn Shaper,
        budget: &mut Budget,
    ) -> Poll<(Line, f64)> {
        while budget.charge(1) {
            for _ in 0..STEPS_PER_CHARGE {
                #[cfg(test)]
                {
                    self.steps += 1;
                }
                if self.step(p, shaper) {
                    return Poll::Ready(self.finish(p));
                }
            }
        }
        Poll::Pending
    }

    /// Each step visits one cell, glyph, or visual-order entry, or starts a shaping request.
    fn step(&mut self, p: &Prepared, shaper: &mut dyn Shaper) -> bool {
        match &mut self.phase {
            Phase::Trim => {
                if self.ink_end > self.fit_end {
                    let c = &p.flow.cells[self.ink_end - 1];
                    if c.kind == ItemKind::ForcedBreak
                        || whitespace::phase_two(p.styles[c.style].white_space)
                            != whitespace::Trailing::Hang
                    {
                        self.ink_end -= 1;
                        return false;
                    }
                }
                self.phase = Phase::Slots;
            }
            Phase::Slots if self.slots.len() < self.end - self.start => {
                self.slots.push(Slot::default());
            }
            Phase::Slots => self.phase = Phase::Run,
            Phase::Run => self.start_run(p, shaper),
            Phase::Shape(shape) => match shape.step(shaper, &p.flow.text) {
                Poll::Ready(Ok(run)) => self.phase = Phase::Glyphs(Glyphs::Shaped(run), 0),
                Poll::Ready(Err(error)) => {
                    self.shape_failure = Some(error);
                    self.phase = Phase::Metrics;
                }
                Poll::Pending => (),
            },
            Phase::Glyphs(source, offset) => {
                let (font, glyphs) = source.parts(&p.runs[self.run]);
                if let Some(glyph) = glyphs.get(*offset) {
                    let i = p.flow.index(glyph.cluster as usize);
                    let slot = &mut self.slots[i - self.start];
                    slot.advance += f64::from(glyph.advance);
                    slot.font = font;
                    slot.glyphs.push(glyph.clone());
                    *offset += 1;
                } else {
                    self.phase = Phase::Metrics;
                }
            }
            Phase::Metrics if self.cursor > self.run_start => {
                self.cursor -= 1;
                self.place_metrics(p);
            }
            Phase::InlineBox(index) => {
                let bx = &p.itemization.boxes[*index];
                let slot = &mut self.slots[self.cursor - self.start];
                if matches!(bx.align, VerticalAlign::Top | VerticalAlign::Bottom) {
                    slot.align = bx.align;
                } else {
                    slot.shift += shift(
                        bx.align,
                        slot.above,
                        slot.below,
                        self.root,
                        f64::from(p.strut.x_height),
                    );
                }
                if let Some(parent) = bx.parent {
                    self.phase = Phase::InlineBox(parent);
                } else {
                    self.include_metrics();
                    self.phase = Phase::Metrics;
                }
            }
            Phase::Metrics => {
                self.run += 1;
                self.phase = Phase::Run;
            }
            Phase::TopAndBottom if self.cursor < self.slots.len() => {
                let slot = &self.slots[self.cursor];
                match slot.align {
                    VerticalAlign::Top => {
                        self.descent = self.descent.max(slot.above + slot.below - self.ascent);
                    }
                    VerticalAlign::Bottom => {
                        self.ascent = self.ascent.max(slot.above + slot.below - self.descent);
                    }
                    _ => (),
                }
                self.cursor += 1;
            }
            Phase::TopAndBottom => {
                self.cursor = 0;
                self.phase = Phase::Width;
            }
            Phase::Width if self.cursor < self.slots.len() => self.place_width(p),
            Phase::Width => self.start_visual(p),
            Phase::Visual(order) => {
                if order.step(&p.bidi) {
                    self.order = std::mem::take(&mut order.result.order).into_iter();
                    self.phase = Phase::Emit;
                }
            }
            Phase::Emit => {
                if let Some(i) = self.order.next() {
                    self.start_emit(p, i);
                } else {
                    self.phase = Phase::Cleanup;
                }
            }
            Phase::Cleanup => return self.slots.pop().is_none(),
            Phase::EmitGlyphs {
                glyphs,
                source,
                baseline,
                inline,
                font,
            } => {
                if let Some(glyph) = glyphs.next() {
                    let advance = f64::from(glyph.advance);
                    self.glyphs.push(PlacedGlyph {
                        glyph,
                        source: source.clone(),
                        font: *font,
                        inline: unit(*inline, Rounding::Trunc),
                        baseline: *baseline,
                    });
                    *inline += advance;
                } else {
                    self.phase = Phase::Emit;
                }
            }
        }
        false
    }

    fn start_run(&mut self, p: &Prepared, shaper: &mut dyn Shaper) {
        let first = p.flow.byte(self.first);
        let last = p.flow.byte(self.ink_end);
        let Some(cache) = p.runs.get(self.run).filter(|r| r.run.bytes.start < last) else {
            self.phase = Phase::TopAndBottom;
            self.cursor = 0;
            return;
        };
        let range = cache.run.bytes.start.max(first)..cache.run.bytes.end.min(last);
        if range.is_empty() {
            self.run += 1;
            return;
        }
        self.run_start = p.flow.index(range.start);
        self.cursor = p.flow.index(range.end);
        self.cluster_end = self.cursor;
        if matches!(
            p.flow.cells[self.run_start].kind,
            ItemKind::AtomicInline { .. } | ItemKind::ForcedBreak | ItemKind::Tab
        ) {
            self.phase = Phase::Metrics;
            return;
        }
        let joining = shaping::joining_run(&cache.run);
        let joined = |at: usize| {
            cache.run.bytes.contains(&at)
                && at > cache.run.bytes.start
                && !p.flow.text[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_whitespace() || c == '\u{ad}')
                && !p.flow.text[at..].starts_with(char::is_whitespace)
        };
        let edges = Edges {
            join_start: joining && joined(range.start),
            join_end: joining && joined(range.end),
            hyphen: range.end == self.b.byte
                && self.b.byte < p.flow.text.len()
                && p.flow.text[..self.b.byte].ends_with('\u{ad}'),
        };
        self.phase = match cache.line_source(
            &p.styles[cache.run.style],
            range,
            p.settings.joining,
            edges,
            shaper.capabilities(),
        ) {
            LineSource::Cached(indices) => Phase::Glyphs(Glyphs::Cached(indices), 0),
            LineSource::Shape(shape) => Phase::Shape(shape),
        };
    }

    fn place_metrics(&mut self, p: &Prepared) {
        let i = self.cursor;
        let c = &p.flow.cells[i];
        let slot = &mut self.slots[i - self.start];
        if !slot.glyphs.is_empty() {
            slot.source_end = p.flow.cells[self.cluster_end - 1].source.end;
            self.cluster_end = i;
        }
        let style = &p.styles[c.style];
        let (above, below, align) = match c.kind {
            ItemKind::AtomicInline {
                width,
                height,
                baseline,
                vertical_align,
                ..
            } => {
                slot.advance = width.to_f64();
                (
                    baseline.to_f64(),
                    height.to_f64() - baseline.to_f64(),
                    vertical_align,
                )
            }
            _ => {
                let (a, d) = extents(p.metrics[self.run], style);
                (a, d, style.vertical_align)
            }
        };
        slot.above = above;
        slot.below = below;
        slot.align = align;
        let shift = |align| shift(align, above, below, self.root, f64::from(p.strut.x_height));
        slot.shift = shift(align);
        if c.kind == ItemKind::Text {
            slot.advance += style.letter_spacing.to_f64();
            if c.ch == ' ' {
                slot.advance += style.word_spacing.to_f64();
            }
        }
        if let Some(context) = p.itemization.contexts[i] {
            self.phase = Phase::InlineBox(context);
        } else {
            self.include_metrics();
        }
    }

    fn include_metrics(&mut self) {
        let slot = &self.slots[self.cursor - self.start];
        if !matches!(slot.align, VerticalAlign::Top | VerticalAlign::Bottom) {
            self.ascent = self.ascent.max(slot.above + slot.shift);
            self.descent = self.descent.max(slot.below - slot.shift);
        }
    }

    fn place_width(&mut self, p: &Prepared) {
        let slot = &mut self.slots[self.cursor];
        let i = self.start + self.cursor;
        if p.flow.cells[i].kind == ItemKind::Tab && (self.first..self.ink_end).contains(&i) {
            let t = p.tabs.binary_search_by_key(&i, |p| p.0).unwrap();
            slot.advance = tab_advance(self.x + p.edge_width[i].0, p.tabs[t].1);
        }
        slot.advance += p.edge_width[i].0 + p.edge_width[i].1;
        self.x += slot.advance;
        if i < self.fit_end {
            self.used = self.x - self.origin;
            self.spaces += usize::from(i >= self.first && p.flow.cells[i].ch == ' ');
        }
        self.cursor += 1;
    }

    fn start_visual(&mut self, p: &Prepared) {
        let base = p.bases[self.start];
        let spare = (self.available - self.used).max(0.);
        let align = p.styles[0].text_align;
        if align == TextAlign::Justify
            && matches!(self.b.kind, BreakKind::Soft | BreakKind::Emergency)
            && spare > 0.
            && self.spaces > 0
        {
            self.share = spare / self.spaces as f64;
            self.used = self.available;
        }
        self.aligned = self.origin
            + match align {
                TextAlign::Center => spare / 2.,
                TextAlign::Right => spare,
                TextAlign::End if base == 0 => spare,
                TextAlign::Start if base == 1 => spare,
                _ => 0.,
            };
        self.x = self.aligned;
        let hyphen =
            self.b.byte < p.flow.text.len() && p.flow.text[..self.b.byte].ends_with('\u{ad}');
        self.phase = Phase::Visual(bidi::VisualOrder::new(self.start..self.end, base, hyphen));
    }

    fn start_emit(&mut self, p: &Prepared, i: usize) {
        let slot = &mut self.slots[i - self.start];
        let offset = match slot.align {
            VerticalAlign::Top => slot.above,
            VerticalAlign::Bottom => self.ascent + self.descent - slot.below,
            _ => self.ascent - slot.shift,
        };
        let baseline = unit(offset, Rounding::Trunc);
        let inline = self.x + p.edge_width[i].0;
        let cell = &p.flow.cells[i];
        if let ItemKind::AtomicInline {
            node,
            width,
            height,
            baseline: atom_base,
            ..
        } = cell.kind
        {
            self.atomics.push(PlacedAtomic {
                node,
                source: cell.source.clone(),
                inline: unit(inline, Rounding::Trunc),
                top: baseline.sub(atom_base),
                size: LayoutSize { width, height },
            });
        }
        if !slot.glyphs.is_empty() {
            self.phase = Phase::EmitGlyphs {
                glyphs: std::mem::take(&mut slot.glyphs).into_iter(),
                source: cell.source.start..slot.source_end,
                baseline,
                inline,
                font: slot.font,
            };
        }
        let advance =
            if self.share != 0. && (self.first..self.fit_end).contains(&i) && cell.ch == ' ' {
                slot.advance + self.share
            } else {
                slot.advance
            };
        self.x += advance;
    }

    fn finish(&mut self, p: &Prepared) -> (Line, f64) {
        let mut typed = unit(self.used, Rounding::Ceil);
        if self.used <= self.available + FIT_ALLOWANCE {
            typed = typed.min(unit(self.available.max(0.), Rounding::Trunc));
        }
        (
            Line {
                bytes: p.flow.byte(self.start)..self.b.byte,
                source: p.flow.cells[self.start].source.start
                    ..p.flow.cells[self.end - 1].source.end,
                block: self.block,
                origin: unit(self.aligned, Rounding::Trunc),
                height: unit(self.ascent + self.descent, Rounding::Ceil),
                baseline: unit(self.ascent, Rounding::Trunc),
                used: typed,
                forced: self.b.kind == BreakKind::Forced,
                glyphs: std::mem::take(&mut self.glyphs),
                atomics: std::mem::take(&mut self.atomics),
                shape_failure: self.shape_failure,
            },
            self.used,
        )
    }
}
