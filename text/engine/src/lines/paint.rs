use super::pieces::{Leaf, Pieces};
use super::*;
use crate::shaping::{Edges, IsolatedShape, LineSource};
use std::ops::Range;
mod alignment;
mod ends;
use alignment::{Alignment, Attachment, Extent};
use ends::Ends;

#[derive(Default, Clone)]
struct Slot {
    advance: f64,
    visual_edges: [f64; 2],
    opening_box: Option<usize>,
    glyphs: Vec<Glyph>,
    font: FontId,
    source_end: usize,
    extent: Extent,
    line_height: f64,
    align: VerticalAlign,
    attachment: Attachment,
    measured: bool,
}
fn extents(m: FontMetrics, s: &TextStyle) -> Extent {
    let leading = s.used_line_height().map_or(f64::from(m.line_gap), |h| {
        h.to_f64() - f64::from(m.ascent + m.descent)
    });
    let above = f64::from(m.ascent) + (leading * 0.5).floor();
    Extent {
        above,
        below: height(m, s) - above,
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
    Align,
    Width,
    Visual(bidi::VisualOrder),
    Observe,
    ObserveBox {
        cell: usize,
        index: usize,
    },
    Attach,
    Emit,
    EmitBox {
        cell: usize,
        index: usize,
        baseline: LayoutUnit,
        interval: [f64; 2],
        inline: f64,
        /// The cell's content interval and visual position, and what it is
        /// to the box at `index` if that box is culled; `None` at the cell's
        /// own box, where it is decided.
        content: [f64; 2],
        visual: usize,
        up: Option<Option<Leaf>>,
        /// The snapped end of a justified range that this cell closes.
        range_end: Option<f64>,
    },
    EmitPieces,
    Cleanup,
    EmitGlyphs {
        glyphs: std::vec::IntoIter<Glyph>,
        source: Range<usize>,
        baseline: LayoutUnit,
        inline: f64,
        font: FontId,
        expansion: f64,
        range_end: Option<f64>,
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
    /// Where the line's trailing white space, and the out-of-flow places
    /// among it, begin.
    places: usize,
    /// The byte after the soft hyphen the line ends at, when it takes one.
    hyphen_end: Option<usize>,
    cursor: usize,
    run: usize,
    run_start: usize,
    cluster_end: usize,
    slots: Vec<Slot>,
    alignment: Option<Alignment>,
    needs_alignment: bool,
    ascent: f64,
    descent: f64,
    x: f64,
    used: f64,
    available: f64,
    spaces: usize,
    skipped_space: usize,
    share: f64,
    break_spaces_text: bool,
    leading_end: usize,
    leading_width: f64,
    justification_edges: Option<[f64; 2]>,
    aligned: f64,
    order: Vec<usize>,
    order_levels: Vec<Option<u8>>,
    visual_cursor: usize,
    pieces: Pieces,
    placed_pieces: Vec<PlacedInline>,
    has_empty_inline: bool,
    has_line_content: bool,
    hanging: Option<[f64; 2]>,
    /// Edges on removed collapsible spaces at a soft wrap: in the line's
    /// used width, not in its fit.
    fit_excess: f64,
    glyphs: Vec<PlacedGlyph>,
    atomics: Vec<PlacedAtomic>,
    shape_failure: Option<ShapeFailure>,
    b: CssBreak,
    block: LayoutUnit,
    origin: f64,
    #[cfg(test)]
    pub(super) steps: usize,
    #[cfg(test)]
    piece_steps: usize,
    #[cfg(test)]
    alignment_lookups: usize,
    #[cfg(test)]
    justification_corrections: usize,
    /// The walk in progress of the three that find where the line's
    /// content, its trailing white space and its last places end, in a
    /// paragraph that has a place: each reads one cell a step, before the
    /// line's own steps.
    ends: Option<Ends>,
    /// White space trails before the places that end the line.
    space: bool,
    /// Cells each of the three walks has read.
    #[cfg(test)]
    end_reads: [usize; 3],
    /// The seed for the slice bound: a walk run to its end in one step.
    #[cfg(test)]
    whole_walk: Option<usize>,
    /// The seed for the lookup count: a lookup at every cell of every box.
    #[cfg(test)]
    lookup_every_cell: bool,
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
        // An out-of-flow box's place is no content of its line: white space
        // that would trail without it trails before it (CSS Text 3 §4.1.3).
        // The place stays on the line only where that space fits, so the
        // measure counts the space and the painted line does not. The line's
        // content ends before the last run of trailing white space and
        // places, however they alternate.
        // In a paragraph with no place the line's content ends where its
        // trailing white space is trimmed, and no cell is read to find it.
        // With one, three walks back from the line's end find it, a cell a
        // step (`find_ends`).
        let fit_end = p.trim_end[end].max(first);
        let space = fit_end < end;
        let root = extents(p.strut, &p.styles[0]);
        Self {
            phase: Phase::Trim,
            start,
            end,
            first,
            fit_end,
            places: fit_end,
            hyphen_end: None,
            ink_end: end,
            cursor: 0,
            run: p
                .runs
                .partition_point(|r| r.run.bytes.end <= p.flow.byte(first)),
            run_start: 0,
            cluster_end: 0,
            slots: Vec::with_capacity(end - start),
            alignment: None,
            needs_alignment: !p.itemization.boxes.is_empty(),
            ascent: root.above,
            descent: root.below,
            x: origin,
            used: 0.,
            available,
            spaces: 0,
            skipped_space: 0,
            share: 0.,
            break_spaces_text: p.styles[0].white_space == WhiteSpace::BreakSpaces,
            leading_end: first,
            leading_width: 0.,
            justification_edges: None,
            aligned: origin,
            order: Default::default(),
            order_levels: Vec::new(),
            visual_cursor: 0,
            pieces: Pieces::default(),
            placed_pieces: Vec::new(),
            has_empty_inline: false,
            has_line_content: false,
            hanging: None,
            fit_excess: 0.,
            glyphs: Vec::new(),
            atomics: Vec::new(),
            shape_failure: p.shape_failure,
            b,
            block,
            origin,
            #[cfg(test)]
            steps: 0,
            #[cfg(test)]
            piece_steps: 0,
            #[cfg(test)]
            alignment_lookups: 0,
            #[cfg(test)]
            justification_corrections: 0,
            ends: Some(Ends::Content { stepped: false }),
            space,
            #[cfg(test)]
            end_reads: [0; 3],
            #[cfg(test)]
            whole_walk: None,
            #[cfg(test)]
            lookup_every_cell: false,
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
                if self.find_ends(p) {
                    continue;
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
        #[cfg(test)]
        if matches!(
            self.phase,
            Phase::Observe
                | Phase::ObserveBox { .. }
                | Phase::Attach
                | Phase::EmitBox { .. }
                | Phase::EmitPieces
        ) {
            self.piece_steps += 1;
        }
        match &mut self.phase {
            Phase::Trim => {
                if self.ink_end > self.fit_end {
                    let c = &p.flow.cells[self.ink_end - 1];
                    // A place is passed whatever its own `white-space`.
                    if c.kind == ItemKind::ForcedBreak
                        || (c.kind.place() && p.settings.applies(PlaceRule::TrailingTrim))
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
                let cell = &p.flow.cells[self.start + self.slots.len()];
                if let ItemKind::EmptyInline { decorated } = cell.kind {
                    self.has_empty_inline = true;
                    self.has_line_content |= decorated;
                }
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
            Phase::Metrics => {
                self.run += 1;
                self.phase = Phase::Run;
            }
            Phase::Align => {
                let alignment = self.alignment.as_mut().unwrap();
                if alignment.step(p, self.start, &mut self.slots) {
                    let extent = alignment.extent();
                    self.ascent = extent.above;
                    self.descent = extent.below;
                    self.phase = Phase::Width;
                }
            }
            Phase::Width if self.cursor < self.slots.len() => self.place_width(p),
            Phase::Width => self.start_visual(p),
            Phase::Visual(order) => {
                if order.step(&p.bidi) {
                    self.order = std::mem::take(&mut order.result.order);
                    self.phase = if p.itemization.boxes.is_empty() {
                        Phase::Emit
                    } else {
                        self.order_levels = std::mem::take(&mut order.result.levels);
                        Phase::Observe
                    };
                }
            }
            Phase::Observe => {
                if let Some(&cell) = self.order.get(self.visual_cursor) {
                    self.visual_cursor += 1;
                    if let Some(index) = p.itemization.contexts[cell] {
                        self.phase = Phase::ObserveBox { cell, index };
                    }
                } else {
                    self.visual_cursor = 0;
                    self.phase = Phase::Attach;
                }
            }
            Phase::ObserveBox { cell, index } => {
                let has_content = (self.first..self.ink_end).contains(cell)
                    && !matches!(
                        p.flow.cells[*cell].kind,
                        ItemKind::BidiControl(_) | ItemKind::ForcedBreak
                    );
                let bx = &p.itemization.boxes[*index];
                if !bx.culled && bx.cells.start.max(self.start) == *cell {
                    self.slots[*cell - self.start].opening_box = Some(*index);
                }
                self.pieces
                    .observe(p, *index, *cell, self.start..self.end, has_content);
                if let Some(parent) = bx.parent {
                    *index = parent;
                } else {
                    self.phase = Phase::Observe;
                }
            }
            Phase::Attach => {
                if let Some(edges) = self.pieces.attachment(self.visual_cursor) {
                    for (side, (cell, advance)) in edges.into_iter().enumerate() {
                        self.slots[cell - self.start].visual_edges[side] += advance;
                    }
                    self.visual_cursor += 1;
                } else {
                    self.visual_cursor = 0;
                    self.phase = Phase::Emit;
                }
            }
            Phase::Emit => {
                if let Some(&i) = self.order.get(self.visual_cursor) {
                    self.visual_cursor += 1;
                    self.start_emit(p, i);
                } else {
                    self.visual_cursor = 0;
                    self.phase = Phase::EmitPieces;
                }
            }
            Phase::EmitBox {
                cell,
                index,
                baseline,
                ref mut interval,
                inline,
                content,
                visual,
                up,
                range_end,
            } => {
                let bx = &p.itemization.boxes[*index];
                let kind = &p.flow.cells[*cell].kind;
                let empty = up.is_none() && matches!(kind, ItemKind::EmptyInline { .. });
                let trimmed = !(self.first..self.ink_end).contains(cell);
                let leaf = *up.get_or_insert(match *kind {
                    // A preserved newline is a zero-width rectangle of its own.
                    ItemKind::ForcedBreak => Some(Leaf::Tab(*index)),
                    _ if trimmed => None,
                    ItemKind::AtomicInline { node, .. } => Some(Leaf::Atomic(node)),
                    ItemKind::Tab => Some(Leaf::Tab(*index)),
                    ItemKind::BidiControl(_) | ItemKind::EmptyInline { .. } => None,
                    _ => Some(Leaf::Text(*index)),
                });
                let sets = self.pieces.sets_baseline(*index, *cell);
                #[cfg(test)]
                let sets = sets || self.lookup_every_cell;
                let piece_baseline = sets.then(|| {
                    #[cfg(test)]
                    {
                        self.alignment_lookups += 1;
                    }
                    self.alignment.as_ref().map_or(*baseline, |a| {
                        unit(self.ascent + a.box_offset(*index), Rounding::Trunc)
                    })
                });
                self.pieces.place(*index, *cell, piece_baseline, interval);
                if !bx.culled
                    && !trimmed
                    && !matches!(kind, ItemKind::BidiControl(_) | ItemKind::ForcedBreak)
                {
                    let i = *cell - self.start;
                    // The opener travels beside the next cell. Its level
                    // puts it on that cell's visual left or right.
                    let opening = self.slots[i]
                        .opening_box
                        .is_some_and(|box_index| box_index < *index);
                    let rtl = self.order_levels[i].is_some_and(|level| level % 2 != 0);
                    let boundary = [opening && !rtl, opening && rtl];
                    self.pieces
                        .fragment(*index, *cell, *visual, boundary, *interval);
                }
                if bx.culled && !empty {
                    let style = p.flow.cells[*cell].style;
                    // A space hanging at a soft wrap is a rectangle of its
                    // own, like a run at another bidi level.
                    let hanging = matches!(self.b.kind, BreakKind::Soft | BreakKind::Emergency)
                        && (self.fit_end..self.ink_end).contains(cell);
                    // The leading spaces of justified break-spaces text are
                    // their own shaping item, and so their own rectangle.
                    let leading = self.justification_edges.is_some()
                        && (self.first..self.leading_end).contains(cell);
                    let level = if hanging {
                        Some(u8::MAX)
                    } else if leading {
                        Some(u8::MAX - 1)
                    } else {
                        p.bidi.levels.get(*cell).copied().flatten()
                    };
                    self.pieces
                        .leaf(*index, leaf, level, *content, *visual, *baseline, style);
                }
                // Each owned fragment is also a rectangle of each culled
                // box around it. An empty box has one rectangle of its own.
                if empty || !bx.culled {
                    *up = Some(Some(self.pieces.descendant(*index)));
                }
                if let Some(parent) = bx.parent {
                    *index = parent;
                } else {
                    let (cell, baseline, inline, range_end) =
                        (*cell, *baseline, *inline, *range_end);
                    self.emit_glyphs(p, cell, baseline, inline, range_end);
                }
            }
            Phase::EmitPieces => {
                if let Some(piece) = self.pieces.next(&p.itemization.boxes, &self.atomics) {
                    self.placed_pieces.push(piece);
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
                expansion,
                range_end,
            } => {
                if let Some(mut glyph) = glyphs.next() {
                    let advance = f64::from(glyph.advance);
                    let origin = unit(*inline, Rounding::Trunc);
                    let end = *inline + advance + *expansion;
                    if glyphs.len() == 0 && (*expansion != 0. || range_end.is_some()) {
                        let end = range_end.unwrap_or(end);
                        glyph.advance = (unit(end, Rounding::Trunc) - origin).to_f64() as f32;
                    }
                    self.glyphs.push(PlacedGlyph {
                        glyph,
                        source: source.clone(),
                        font: *font,
                        inline: origin,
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
            self.cursor = 0;
            if self.needs_alignment {
                self.alignment = Some(Alignment::new(p, self.start..self.end));
                self.phase = Phase::Align;
            } else {
                self.phase = Phase::Width;
            }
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
        let alone = self.cursor == self.run_start + 1;
        if matches!(
            p.flow.cells[self.run_start].kind,
            ItemKind::AtomicInline { .. } | ItemKind::ForcedBreak | ItemKind::Tab
        ) || alone
            && matches!(
                p.flow.cells[self.run_start].kind,
                ItemKind::EmptyInline { .. }
            )
        {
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
            hyphen: Some(range.end) == self.hyphen_end,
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
        match c.kind {
            ItemKind::EmptyInline { .. } | ItemKind::BidiControl(_) => (),
            _ => self.has_line_content = true,
        }
        let slot = &mut self.slots[i - self.start];
        if !slot.glyphs.is_empty() {
            slot.source_end = p.flow.cells[self.cluster_end - 1].source.end;
            self.cluster_end = i;
        }
        let style = &p.styles[c.style];
        let (extent, align) = match c.kind {
            ItemKind::AtomicInline {
                width,
                height,
                baseline,
                vertical_align,
                ..
            } => {
                slot.advance = width.to_f64();
                (
                    Extent {
                        above: baseline.to_f64(),
                        below: height.to_f64() - baseline.to_f64(),
                    },
                    vertical_align,
                )
            }
            _ => (extents(p.metrics[self.run], style), style.vertical_align),
        };
        slot.extent = extent;
        slot.line_height = height(p.metrics[self.run], style);
        slot.align = align;
        slot.measured = true;
        self.needs_alignment |= align != VerticalAlign::Baseline;
        self.ascent = self.ascent.max(extent.above);
        self.descent = self.descent.max(extent.below);
        if c.kind == ItemKind::Text {
            slot.advance += style.letter_spacing.to_f64();
            if c.ch == ' ' {
                slot.advance += style.word_spacing.to_f64();
            }
        }
    }

    fn place_width(&mut self, p: &Prepared) {
        let slot = &mut self.slots[self.cursor];
        let i = self.start + self.cursor;
        let cell = &p.flow.cells[i];
        // The two ranges are shaping items: the line's text may cross an
        // undecorated inline box's edge, which does not split shaping, but no
        // other shaping boundary than the one after the leading spaces.
        self.break_spaces_text = self.break_spaces_text
            && cell.kind == ItemKind::Text
            && (i <= self.first
                || i >= self.fit_end
                || i == self.leading_end
                || run_of(p, i) == run_of(p, i - 1));
        if p.flow.cells[i].kind == ItemKind::Tab && (self.first..self.ink_end).contains(&i) {
            let t = p.tabs.binary_search_by_key(&i, |p| p.0).unwrap();
            slot.advance = p.tabs[t].1.advance(self.x + p.edge_width[i].0);
        }
        slot.advance += p.edge_width[i].0 + p.edge_width[i].1;
        let advance = slot.advance;
        self.x += advance;
        if i < self.fit_end {
            self.used = self.x - self.origin;
            self.spaces += usize::from(self.justifiable_space(p, i));
            if i == self.leading_end && cell.ch == ' ' && self.break_spaces_text {
                self.leading_end += 1;
                self.leading_width += advance;
            }
        } else {
            let edges = p.edge_width[i].0 + p.edge_width[i].1;
            self.used += edges;
            let c = &p.flow.cells[i];
            if matches!(self.b.kind, BreakKind::Soft | BreakKind::Emergency)
                && c.ch == ' '
                && whitespace::phase_two(p.styles[c.style].white_space)
                    == whitespace::Trailing::Remove
            {
                self.fit_excess += edges;
            }
        }
        self.cursor += 1;
    }

    fn start_visual(&mut self, p: &Prepared) {
        let base = p.bases[self.start];
        let hanging = (self.x - self.origin - self.used).max(0.);
        let retained = if matches!(self.b.kind, BreakKind::Forced | BreakKind::End) {
            hanging.min((self.available - self.used).max(0.))
        } else {
            0.
        };
        let spare = self.available - self.used - retained;
        let spare = if spare < -FIT_ALLOWANCE { 0. } else { spare };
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
                TextAlign::Justify if base == 1 && self.share == 0. => spare,
                _ => 0.,
            };
        self.x = if base == 1 {
            self.aligned - (hanging - retained)
        } else {
            self.aligned
        };
        if self.share > 0. && self.break_spaces_text {
            // Separate the leading spaces into their own shaping item. Snap
            // the sum of each item's advances, before moving to the next.
            // The leading spaces that expand, by the predicate that expands
            // them: a skipped space takes no share.
            let leading_count = (self.first..self.leading_end)
                .filter(|&i| self.justifiable_space(p, i))
                .count();
            let leading = if self.leading_end < self.fit_end {
                self.leading_width + self.share * leading_count as f64
            } else {
                0.
            };
            let other = self.available - leading;
            let widths = if base == 1 {
                [other, leading]
            } else {
                [leading, other]
            };
            let [first, last] = widths.map(|v| unit(v, Rounding::Ceil).to_f64());
            self.justification_edges = Some([self.x + first, self.x + first + last]);
        }
        self.phase = Phase::Visual(
            bidi::VisualOrder::new(self.start..self.end, base, self.hyphen_end.is_some())
                .with_paint_positions(p.settings.applies(PlaceRule::RemovedBesideNext))
                // White space the line keeps before or among the places
                // that end it is the line's trailing white space (UAX #9
                // L1). Where the line removed it, a place stays beside the
                // run it follows.
                .with_trailing_places(
                    if p.settings.applies(PlaceRule::Reset)
                        && (self.places < self.fit_end || self.ink_end > self.fit_end)
                    {
                        self.places
                    } else {
                        self.end
                    },
                ),
        );
    }

    fn start_emit(&mut self, p: &Prepared, i: usize) {
        let expansion = self.expansion(p, i);
        let range_end = self.justification_end(i);
        #[cfg(test)]
        {
            self.justification_corrections += usize::from(range_end.is_some());
        }
        let slot = &mut self.slots[i - self.start];
        let offset = self.ascent
            + self
                .alignment
                .as_ref()
                .map_or(0., |a| a.offset(slot.attachment));
        let baseline = unit(offset, Rounding::Trunc);
        let inline = self.x + slot.visual_edges[0];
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
        let advance = slot.advance + expansion;
        let content = advance - p.edge_width[i].0 - p.edge_width[i].1;
        let end = range_end.unwrap_or(inline + content);
        if (self.fit_end..self.ink_end).contains(&i) && cell.ch == ' ' {
            let [a, b] = self.hanging.get_or_insert([inline, end]);
            *a = a.min(inline);
            *b = b.max(end);
        }
        self.x = end + slot.visual_edges[1];
        if let Some(index) = p.itemization.contexts[i] {
            self.phase = Phase::EmitBox {
                cell: i,
                index,
                baseline,
                interval: [inline, end],
                inline,
                content: [inline, end],
                visual: self.visual_cursor,
                up: None,
                range_end,
            };
        } else {
            self.emit_glyphs(p, i, baseline, inline, range_end);
        }
    }

    fn emit_glyphs(
        &mut self,
        p: &Prepared,
        i: usize,
        baseline: LayoutUnit,
        inline: f64,
        range_end: Option<f64>,
    ) {
        let expansion = self.expansion(p, i);
        let slot = &mut self.slots[i - self.start];
        self.phase = if slot.glyphs.is_empty() {
            Phase::Emit
        } else {
            Phase::EmitGlyphs {
                glyphs: std::mem::take(&mut slot.glyphs).into_iter(),
                source: p.flow.cells[i].source.start..slot.source_end,
                baseline,
                inline,
                font: slot.font,
                expansion,
                range_end,
            }
        };
    }

    fn expansion(&self, p: &Prepared, i: usize) -> f64 {
        if self.justifiable_space(p, i) {
            self.share
        } else {
            0.
        }
    }

    fn justifiable_space(&self, p: &Prepared, i: usize) -> bool {
        (self.first..self.fit_end).contains(&i)
            && i != self.skipped_space
            && p.flow.cells[i].ch == ' '
    }

    fn justification_end(&self, cell: usize) -> Option<f64> {
        let edges = self.justification_edges?;
        match self.order.get(self.visual_cursor) {
            None => Some(edges[1]),
            Some(&next) if (cell < self.leading_end) != (next < self.leading_end) => Some(edges[0]),
            _ => None,
        }
    }

    fn finish(&mut self, p: &Prepared) -> (Line, f64) {
        // A forced break ends a line box with its strut, whatever it holds
        // (CSS Text 3 §4.1.2: a preserved segment break is a forced break).
        let empty_inline_line =
            self.has_empty_inline && !self.has_line_content && self.b.kind != BreakKind::Forced;
        let mut typed = unit(self.used, Rounding::Ceil);
        if fits(self.used, self.available) {
            typed = typed.min(unit(self.available.max(0.), Rounding::Trunc));
        }
        let scrollable_width = self
            .justification_edges
            .map_or(typed, |[_, end]| unit(end - self.aligned, Rounding::Trunc));
        (
            Line {
                bytes: p.flow.byte(self.start)..self.b.byte,
                source: p.flow.cells[self.start].source.start
                    ..p.flow.cells[self.end - 1].source.end,
                block: self.block,
                origin: unit(self.aligned, Rounding::Trunc),
                height: if empty_inline_line {
                    LayoutUnit::ZERO
                } else {
                    unit(self.ascent + self.descent, Rounding::Ceil)
                },
                baseline: if empty_inline_line {
                    LayoutUnit::ZERO
                } else {
                    unit(self.ascent, Rounding::Trunc)
                },
                used: typed,
                scrollable_width,
                forced: self.b.kind == BreakKind::Forced,
                empty_inline_line,
                hanging: self
                    .hanging
                    .map(|[a, b]| [unit(a, Rounding::Trunc), unit(b, Rounding::Trunc)]),
                shifted_baselines: self.alignment.as_ref().is_some_and(|a| a.shifted),
                glyphs: std::mem::take(&mut self.glyphs),
                atomics: std::mem::take(&mut self.atomics),
                pieces: std::mem::take(&mut self.placed_pieces),
                shape_failure: self.shape_failure,
            },
            self.used - self.fit_excess,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn justified_text_snaps_at_most_two_ranges_per_candidate() {
        for cells in [64usize, 512] {
            for direction in [Direction::Ltr, Direction::Rtl] {
                for justify in [false, true] {
                    let text = " ".repeat(cells / 4) + "X" + &" ".repeat(3 * cells / 4 - 1) + "XXX";
                    let mut items = Items::default();
                    items.push_text(&text, 0, 0);
                    let style = TextStyle {
                        white_space: WhiteSpace::BreakSpaces,
                        text_align: if justify {
                            TextAlign::Justify
                        } else {
                            TextAlign::Start
                        },
                        ..TextStyle::default()
                    };
                    let mut shaper = DeterministicShaper { em: 1. };
                    let p = Prepared::new(
                        &items,
                        &[style],
                        Settings {
                            direction,
                            ..Settings::default()
                        },
                        &mut shaper,
                    )
                    .unwrap();
                    let b = *p
                        .breaks
                        .iter()
                        .find(|b| b.byte == cells && b.kind == BreakKind::Soft)
                        .unwrap();
                    for seed in [false, true] {
                        let mut job =
                            PaintJob::new(&p, 0, b, LayoutUnit::ZERO, 0., cells as f64 + 0.125);
                        let began = std::time::Instant::now();
                        loop {
                            if seed && matches!(job.phase, Phase::Emit) {
                                if let Some(&cell) = job.order.get(job.visual_cursor) {
                                    job.visual_cursor += 1;
                                    job.justification_corrections +=
                                        usize::from(job.justification_end(cell).is_some());
                                    job.visual_cursor -= 1;
                                }
                            }
                            if job.step(&p, &mut shaper) {
                                break;
                            }
                        }
                        let corrections = job.justification_corrections;
                        assert_eq!(
                            corrections,
                            if justify {
                                2 * (1 + usize::from(seed))
                            } else {
                                0
                            }
                        );
                        assert_eq!(corrections <= 2, !(justify && seed));
                        println!("{cells} {direction:?} justify {justify}, seed {seed}: {corrections} range edges, {:?}", began.elapsed());
                    }
                }
            }
        }
    }

    #[test]
    fn bidi_fragment_work_follows_the_painted_line() {
        for count in [64usize, 526] {
            for depth in [0, 2] {
                let mut items = Items::default();
                let direction = Direction::Rtl;
                for index in 0..depth {
                    items.push(
                        ItemKind::InlineBoxStart {
                            node: NodeKey {
                                index,
                                generation: 0,
                            },
                            direction,
                            continuation: false,
                            padding_start: LayoutUnit::ZERO,
                            border_start: LayoutUnit::ZERO,
                            margin_start: LayoutUnit::ZERO,
                            vertical_align: VerticalAlign::Baseline,
                            paint_only: false,
                        },
                        0..0,
                        0,
                    );
                }
                items.push_text(&("X".repeat(count) + " "), 0, 0);
                for index in (0..depth).rev() {
                    items.push(
                        ItemKind::InlineBoxEnd {
                            node: NodeKey {
                                index,
                                generation: 0,
                            },
                            padding_end: LayoutUnit::ZERO,
                            border_end: LayoutUnit::ZERO,
                            margin_end: LayoutUnit::ZERO,
                        },
                        count + 1..count + 1,
                        0,
                    );
                }
                items.push(
                    ItemKind::AtomicInline {
                        node: NodeKey {
                            index: depth,
                            generation: 0,
                        },
                        width: LayoutUnit::ZERO,
                        height: LayoutUnit::ZERO,
                        baseline: LayoutUnit::ZERO,
                        vertical_align: VerticalAlign::Baseline,
                        out_of_flow: false,
                    },
                    count + 1..count + 2,
                    0,
                );
                let mut shaper = DeterministicShaper { em: 1. };
                let p = Prepared::new(
                    &items,
                    &[TextStyle::default()],
                    Settings {
                        direction,
                        ..Settings::default()
                    },
                    &mut shaper,
                )
                .unwrap();
                let cells = count + 2;
                let ancestry = (count + 1) * depth as usize;
                let pieces = if depth == 0 { 0 } else { 3 };
                let bound = cells + 2 * ancestry + depth as usize + pieces + 3;
                for seed in [false, true] {
                    let mut job =
                        PaintJob::new(&p, 0, *p.breaks.last().unwrap(), LayoutUnit::ZERO, 0., 1e6);
                    let started = std::time::Instant::now();
                    loop {
                        if seed {
                            if let Phase::ObserveBox { cell, index } = job.phase {
                                assert!(!job.step(&p, &mut shaper));
                                job.phase = Phase::ObserveBox { cell, index };
                            }
                        }
                        if job.step(&p, &mut shaper) {
                            break;
                        }
                    }
                    assert_eq!(job.placed_pieces.len(), pieces);
                    assert_eq!(job.piece_steps <= bound, !seed || depth == 0);
                    println!(
                        "{cells} cells, {depth} boxes, seed {seed}: {} of {bound} steps in {:?}",
                        job.piece_steps,
                        started.elapsed()
                    );
                }
            }
        }
    }

    #[test]
    fn inline_piece_work_counts_each_cell_ancestry_visit_and_piece() {
        for (cells, depth) in [(64, 2), (512, 16)] {
            let mut items = Items::default();
            for index in 0..depth {
                items.push(
                    ItemKind::InlineBoxStart {
                        node: NodeKey {
                            index,
                            generation: 0,
                        },
                        direction: Direction::Ltr,
                        continuation: false,
                        padding_start: LayoutUnit::ZERO,
                        border_start: LayoutUnit::ZERO,
                        margin_start: LayoutUnit::ZERO,
                        vertical_align: VerticalAlign::Baseline,
                        paint_only: true,
                    },
                    0..0,
                    0,
                );
            }
            items.push_text(&"x".repeat(cells), 0, 0);
            for index in (0..depth).rev() {
                items.push(
                    ItemKind::InlineBoxEnd {
                        node: NodeKey {
                            index,
                            generation: 0,
                        },
                        padding_end: LayoutUnit::ZERO,
                        border_end: LayoutUnit::ZERO,
                        margin_end: LayoutUnit::ZERO,
                    },
                    cells..cells,
                    0,
                );
            }
            let mut shaper = DeterministicShaper { em: 1. };
            let p = Prepared::new(
                &items,
                &[TextStyle::default()],
                Settings::default(),
                &mut shaper,
            )
            .unwrap();
            let limit = cells + 2 * cells * depth as usize + 2 * depth as usize + 3;
            let mut paint = |duplicate_observation| {
                let mut job =
                    PaintJob::new(&p, 0, *p.breaks.last().unwrap(), LayoutUnit::ZERO, 0., 1e6);
                job.lookup_every_cell = duplicate_observation;
                let started = std::time::Instant::now();
                if duplicate_observation {
                    // Repeat the real observation at every ancestry link.
                    while !matches!(job.phase, Phase::Attach) {
                        if let Phase::ObserveBox { cell, index } = job.phase {
                            assert!(!job.step(&p, &mut shaper));
                            job.phase = Phase::ObserveBox { cell, index };
                        }
                        assert!(!job.step(&p, &mut shaper));
                    }
                }
                loop {
                    let before = job.steps;
                    if let Poll::Ready((line, _)) = job.poll(&p, &mut shaper, &mut Budget::new(1)) {
                        assert_eq!(line.pieces.len(), depth as usize);
                        // One alignment lookup a piece; the seed looks up at
                        // every cell of every box and is refused.
                        let lookups = if duplicate_observation {
                            cells * depth as usize
                        } else {
                            depth as usize
                        };
                        assert_eq!(job.alignment_lookups, lookups);
                        assert_eq!(
                            job.alignment_lookups <= depth as usize,
                            !duplicate_observation
                        );
                        println!(
                            "{cells} cells at depth {depth}: {} piece steps, {:?}",
                            job.piece_steps,
                            started.elapsed()
                        );
                        return (job.piece_steps, job.piece_steps <= limit);
                    }
                    assert_eq!(job.steps - before, STEPS_PER_CHARGE);
                }
            };
            assert_eq!(paint(false), (limit, true));
            assert_eq!(paint(true), (limit + cells * depth as usize, false));
        }
    }
}

/// The shaping run that holds cell `i`.
fn run_of(p: &Prepared, i: usize) -> usize {
    let byte = p.flow.byte(i);
    p.runs.partition_point(|r| r.run.bytes.end <= byte)
}
