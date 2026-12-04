use super::pieces::{Leaf, Pieces};
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::shaping::{Edges, IsolatedShape, LineSource};
use core::ops::Range;
mod alignment;
mod emit;
mod ends;
mod slots;
use alignment::{Alignment, Extent};
use emit::is_placed_text_range;
use ends::Ends;
use slots::{Slot, SlotGlyphs, NO_GLYPH};
fn extents(m: FontMetrics, s: &TextStyle) -> Extent {
    let leading = s.used_line_height().map_or(f64::from(m.line_gap), |h| {
        h.to_f64() - f64::from(m.ascent + m.descent)
    });
    #[cfg(not(exact_core_no_std))]
    let half = (leading * 0.5).floor();
    #[cfg(exact_core_no_std)]
    let half = libm::floor(leading * 0.5);
    let above = f64::from(m.ascent) + half;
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
    Shape(Box<IsolatedShape>),
    Glyphs(Glyphs, usize),
    Metrics,
    Align,
    Width,
    Visual(Box<bidi::VisualOrder>),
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
        piece_level: Option<u8>,
        /// The snapped end of a justified range that this cell closes.
        range_end: Option<f64>,
    },
    EmitPieces,
    Cleanup,
    EmitGlyphs {
        first: Option<Glyph>,
        next_glyph: u32,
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
    selection_extension: Option<(LineSelectionExtension, LayoutUnit)>,
    cursor: usize,
    run: usize,
    run_start: usize,
    cluster_end: usize,
    slots: Vec<Slot>,
    slot_glyphs: SlotGlyphs,
    glyph_count: usize,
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
    text_ends: Option<(usize, usize)>,
    prefix_spaces: Range<usize>,
    content_fits: bool,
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
    text_ranges: Vec<PlacedTextRange>,
    text_range_count: usize,
    pen_gap: f64,
    atomics: Vec<PlacedAtomic>,
    atomic_count: usize,
    shape_failure: Option<ShapeFailure>,
    b: CssBreak,
    block: LayoutUnit,
    origin: f64,
    pub(super) tab_offset: f64,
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
    pub(super) fn retire(&mut self, arena: &FragmentArena) {
        self.pieces.retire(arena);
    }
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
            selection_extension: None,
            ink_end: end,
            cursor: 0,
            run: p
                .runs
                .partition_point(|r| r.run.bytes.end <= p.flow.byte(first)),
            run_start: 0,
            cluster_end: 0,
            slots: Vec::with_capacity(end - start),
            slot_glyphs: SlotGlyphs::default(),
            glyph_count: 0,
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
            text_ends: None,
            content_fits: false,
            prefix_spaces: if start == 0 || p.flow.cells[start - 1].kind == ItemKind::ForcedBreak {
                start..start
            } else {
                end..end
            },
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
            text_ranges: Vec::new(),
            text_range_count: 0,
            pen_gap: 0.,
            atomics: Vec::new(),
            atomic_count: 0,
            shape_failure: p.shape_failure,
            b,
            block,
            origin,
            tab_offset: 0.,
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
            let mut rem = STEPS_PER_CHARGE;
            while rem > 0 {
                if self.ends.is_some() {
                    #[cfg(test)]
                    {
                        self.steps += 1;
                    }
                    rem -= 1;
                    if self.find_ends(p) {
                        continue;
                    }
                    if self.step(p, shaper) {
                        return Poll::Ready(self.finish(p));
                    }
                    continue;
                }
                match &mut self.phase {
                    Phase::Slots if p.itemization.boxes.is_empty() => {
                        let target = self.end - self.start;
                        let avail = target - self.slots.len();
                        let take = avail.min(rem);
                        if take > 0 {
                            let base = self.start + self.slots.len();
                            for k in 0..take {
                                let i = base + k;
                                if let ItemKind::EmptyInline { decorated } = p.flow.cells[i].kind {
                                    self.has_empty_inline = true;
                                    self.has_line_content |= decorated;
                                }
                                self.slots.push(Slot {
                                    text_item: i,
                                    ..Default::default()
                                });
                            }
                            #[cfg(test)]
                            {
                                self.steps += take;
                            }
                            rem -= take;
                            continue;
                        }
                        #[cfg(test)]
                        {
                            self.steps += 1;
                        }
                        rem -= 1;
                        self.phase = Phase::Run;
                    }
                    Phase::Glyphs(source, offset) => {
                        let (font, glyphs) = source.parts(&p.runs[self.run]);
                        let avail = glyphs.len().saturating_sub(*offset);
                        let take = avail.min(rem);
                        if take > 0 {
                            let start_off = *offset;
                            for glyph in &glyphs[start_off..start_off + take] {
                                let i = p.flow.index(glyph.cluster as usize);
                                let slot = &mut self.slots[i - self.start];
                                slot.advance += f64::from(glyph.advance);
                                slot.font = font;
                                slot.push_glyph(&mut self.slot_glyphs, *glyph);
                            }
                            self.glyph_count += take;
                            *offset = start_off + take;
                            #[cfg(test)]
                            {
                                self.steps += take;
                            }
                            rem -= take;
                            continue;
                        }
                        #[cfg(test)]
                        {
                            self.steps += 1;
                        }
                        rem -= 1;
                        self.phase = Phase::Metrics;
                    }
                    Phase::Metrics => {
                        let avail = self.cursor - self.run_start;
                        let take = avail.min(rem);
                        if take > 0 {
                            let fm = p.metrics[self.run];
                            let mut cached_style = usize::MAX;
                            let mut cached_extent = Extent::default();
                            let mut cached_lh = 0.;
                            let mut cached_align = VerticalAlign::Baseline;
                            let mut cached_ls = 0.;
                            let mut cached_ws = 0.;
                            for _ in 0..take {
                                self.cursor -= 1;
                                let i = self.cursor;
                                let c = &p.flow.cells[i];
                                if c.kind == ItemKind::Text {
                                    self.has_line_content = true;
                                    let slot = &mut self.slots[i - self.start];
                                    if slot.has_glyphs() {
                                        slot.source_end =
                                            p.flow.cells[self.cluster_end - 1].source.end;
                                        self.cluster_end = i;
                                    }
                                    if c.style != cached_style {
                                        cached_style = c.style;
                                        let style = &p.styles[c.style];
                                        cached_extent = extents(fm, style);
                                        cached_lh = height(fm, style);
                                        cached_align = style.vertical_align;
                                        cached_ls = style.letter_spacing.to_f64();
                                        cached_ws = style.word_spacing.to_f64();
                                    }
                                    slot.extent = cached_extent;
                                    slot.line_height = cached_lh;
                                    slot.align = cached_align;
                                    slot.measured = true;
                                    self.needs_alignment |= cached_align != VerticalAlign::Baseline;
                                    self.ascent = self.ascent.max(cached_extent.above);
                                    self.descent = self.descent.max(cached_extent.below);
                                    if cached_ls != 0. {
                                        slot.advance += cached_ls;
                                    }
                                    if c.ch == ' ' && cached_ws != 0. {
                                        slot.advance += cached_ws;
                                    }
                                } else {
                                    self.place_metrics(p);
                                }
                            }
                            #[cfg(test)]
                            {
                                self.steps += take;
                            }
                            rem -= take;
                            continue;
                        }
                        #[cfg(test)]
                        {
                            self.steps += 1;
                        }
                        rem -= 1;
                        self.run += 1;
                        self.phase = Phase::Run;
                    }
                    Phase::Width => {
                        let avail = self.slots.len() - self.cursor;
                        let take = avail.min(rem);
                        if take > 0 {
                            let plain = p.itemization.edges.is_empty()
                                && p.itemization.boxes.is_empty()
                                && !self.break_spaces_text;
                            for _ in 0..take {
                                let i = self.start + self.cursor;
                                if plain
                                    && i < self.fit_end
                                    && i != self.prefix_spaces.end
                                    && p.flow.cells[i].kind == ItemKind::Text
                                {
                                    self.text_ends.get_or_insert((i, i)).1 = i;
                                    let advance = self.slots[self.cursor].advance;
                                    self.x += advance;
                                    self.used = self.x - self.origin;
                                    if i >= self.first
                                        && i != self.skipped_space
                                        && p.flow.cells[i].ch == ' '
                                    {
                                        self.spaces += 1;
                                    }
                                    self.cursor += 1;
                                } else {
                                    self.place_width(p);
                                }
                            }
                            #[cfg(test)]
                            {
                                self.steps += take;
                            }
                            rem -= take;
                            continue;
                        }
                        #[cfg(test)]
                        {
                            self.steps += 1;
                        }
                        rem -= 1;
                        self.start_visual(p);
                    }
                    Phase::Visual(order) => {
                        let (taken, done) = order.step_batch(&p.bidi, rem);
                        #[cfg(test)]
                        {
                            self.steps += taken;
                        }
                        rem -= taken;
                        if done {
                            self.order = core::mem::take(&mut order.result.order);
                            self.phase = if p.itemization.boxes.is_empty() {
                                Phase::Emit
                            } else {
                                self.order_levels = core::mem::take(&mut order.result.levels);
                                Phase::Observe
                            };
                        }
                        continue;
                    }
                    Phase::Emit if p.itemization.boxes.is_empty() && rem >= 3 => {
                        let mut steps = 0;
                        while rem - steps >= 3 {
                            let Some(&i) = self.order.get(self.visual_cursor) else {
                                self.visual_cursor = 0;
                                self.phase = Phase::EmitPieces;
                                steps += 1;
                                break;
                            };
                            if !self.slots[i - self.start].extra_glyphs.is_empty() {
                                break;
                            }
                            self.visual_cursor += 1;
                            steps += self.emit_plain_cell(p, i);
                        }
                        if steps > 0 {
                            #[cfg(test)]
                            {
                                self.steps += steps;
                            }
                            rem -= steps;
                            continue;
                        }
                        #[cfg(test)]
                        {
                            self.steps += 1;
                        }
                        rem -= 1;
                        if self.step(p, shaper) {
                            return Poll::Ready(self.finish(p));
                        }
                    }
                    _ => {
                        #[cfg(test)]
                        {
                            self.steps += 1;
                        }
                        rem -= 1;
                        if self.step(p, shaper) {
                            return Poll::Ready(self.finish(p));
                        }
                    }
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
                let i = self.start + self.slots.len();
                let cell = &p.flow.cells[i];
                if let ItemKind::EmptyInline { decorated } = cell.kind {
                    self.has_empty_inline = true;
                    self.has_line_content |= decorated;
                }
                let separate = |kind: &ItemKind| {
                    matches!(
                        kind,
                        ItemKind::AtomicInline { .. } | ItemKind::EmptyInline { .. }
                    )
                };
                let text_item = self
                    .slots
                    .last()
                    .filter(|_| {
                        let before = &p.flow.cells[i - 1];
                        p.itemization.contexts[i].is_some()
                            && p.itemization.contexts[i] == p.itemization.contexts[i - 1]
                            && before.style == cell.style
                            && !separate(&before.kind)
                            && !separate(&cell.kind)
                    })
                    .map_or(i, |previous| previous.text_item);
                self.slots.push(Slot {
                    text_item,
                    ..Default::default()
                });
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
                    slot.push_glyph(&mut self.slot_glyphs, *glyph);
                    self.glyph_count += 1;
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
                    self.order = core::mem::take(&mut order.result.order);
                    self.phase = if p.itemization.boxes.is_empty() {
                        Phase::Emit
                    } else {
                        self.order_levels = core::mem::take(&mut order.result.levels);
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
                let bx = &p.itemization.boxes[*index];
                let kind = &p.flow.cells[*cell].kind;
                let has_content = if *kind == ItemKind::ForcedBreak {
                    *cell + 1 == bx.cells.end && bx.edges[1].advance() != 0.
                } else {
                    (self.first..self.ink_end).contains(cell)
                        && !matches!(kind, ItemKind::BidiControl(_))
                };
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
                piece_level,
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
                    let level = *piece_level;
                    let item = self.slots[*cell - self.start].text_item;
                    let discretionary = *kind == ItemKind::SoftHyphen
                        && matches!(leaf, Some(Leaf::Text(_)))
                        && p.settings.applies(PlaceRule::DiscretionaryPiece);
                    if discretionary && self.hyphen_end == Some(p.flow.byte(*cell + 1)) {
                        let level = self.order_levels[*cell - self.start];
                        let rtl = level.is_some_and(|level| level % 2 != 0);
                        let position = content[usize::from(rtl)];
                        let mut parts = [(leaf, [position; 2]), (Some(Leaf::Hyphen), *content)];
                        if rtl {
                            parts.reverse();
                        }
                        for (leaf, interval) in parts {
                            self.pieces.leaf(
                                *index, leaf, item, level, interval, *visual, *baseline, style,
                            );
                        }
                    } else {
                        // An untaken soft hyphen has a zero-width position in
                        // its text fragment, including at a change of level.
                        let spaced = discretionary
                            && self.b.kind == BreakKind::Soft
                            && hyphen::hidden_piece(p, *cell, self.start, self.end);
                        let leaf = if spaced { None } else { leaf };
                        let level = if discretionary {
                            self.order_levels[*cell - self.start]
                        } else {
                            level
                        };
                        self.pieces.leaf(
                            *index, leaf, item, level, *content, *visual, *baseline, style,
                        );
                    }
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
            Phase::Cleanup => {
                self.slots.clear();
                return true;
            }
            Phase::EmitGlyphs {
                first,
                next_glyph,
                source,
                baseline,
                inline,
                font,
                expansion,
                range_end,
            } => {
                let next = if let Some(glyph) = first.take() {
                    Some((glyph, *next_glyph == NO_GLYPH))
                } else if *next_glyph != NO_GLYPH {
                    let (g, after) = self.slot_glyphs.get(*next_glyph);
                    let after = *after;
                    *next_glyph = after;
                    Some((*g, after == NO_GLYPH))
                } else {
                    None
                };
                if let Some((mut glyph, is_last)) = next {
                    let advance = f64::from(glyph.advance);
                    let origin = unit(*inline, Rounding::Trunc);
                    let end = *inline + advance + *expansion;
                    if is_last && (*expansion != 0. || range_end.is_some()) {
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
                    let last = self.glyphs.last().expect("emitted glyph");
                    self.pen_gap = self.x - last.inline.to_f64() - f64::from(last.glyph.advance);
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
        // The text run can contain trailing paint positions after the break.
        let range = range.start
            ..self
                .hyphen_end
                .filter(|&end| range.start < end && end < range.end)
                .unwrap_or(range.end);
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
            LineSource::Shape(shape) => Phase::Shape(Box::new(shape)),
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
        if slot.has_glyphs() {
            slot.source_end = p.flow.cells[self.cluster_end - 1].source.end;
        }
        if slot.has_glyphs() || c.kind.glyphless_interval() && !c.source.is_empty() {
            self.cluster_end = i;
        } else if !c.source.is_empty()
            && matches!(
                c.kind,
                ItemKind::BidiControl('\u{200e}' | '\u{200f}' | '\u{61c}')
            )
        {
            // An authored mark is a glyphless interval of its own, though a
            // shaper may set no glyph for it: it ends the cluster before it.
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
        if cell.kind == ItemKind::SoftHyphen
            && self.hyphen_end == Some(p.flow.byte(i + 1))
            && hyphen::decoration_displaces(
                p,
                i,
                self.end,
                self.x - self.origin + slot.advance,
                self.available,
            )
        {
            self.hyphen_end = None;
            slot.clear_glyphs();
            slot.advance = 0.;
        }
        if cell.kind == ItemKind::SoftHyphen && self.b.kind == BreakKind::Soft {
            if let Some(h) = p
                .spaced_hyphen(self.start, self.end)
                .filter(|h| h.cell == i)
            {
                if h.end == self.end {
                    self.selection_extension = h.selection_extension(
                        p,
                        slot.text_item,
                        self.x - self.origin,
                        self.available,
                    );
                }
                let through_spaces = self.x - self.origin + (p.prefix[h.end] - p.prefix[i]);
                if h.shows(through_spaces, self.available) {
                    for g in &h.glyphs.glyphs {
                        slot.push_glyph(&mut self.slot_glyphs, *g);
                    }
                    self.glyph_count += h.glyphs.glyphs.len();
                    slot.font = h.glyphs.font;
                    slot.advance += h.width;
                    slot.source_end = cell.source.end;
                    self.hyphen_end = Some(p.flow.byte(i + 1));
                }
            }
        }
        if !cell.kind.outside_line_breaking() {
            self.text_ends.get_or_insert((i, i)).1 = i;
        }
        if i == self.prefix_spaces.end && p.settings.applies(PlaceRule::LeadingSpaceRun) {
            if self.prefix_spaces.is_empty() && cell.kind.outside_line_breaking() {
                self.prefix_spaces = i + 1..i + 1;
            } else if cell.ch == ' '
                && matches!(
                    p.styles[cell.style].white_space,
                    WhiteSpace::PreWrap | WhiteSpace::BreakSpaces
                )
                && (self.prefix_spaces.is_empty() || p.flow.cells[i - 1].style == cell.style)
            {
                self.prefix_spaces.end += 1;
            }
        }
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
            slot.advance = p.tabs[t]
                .1
                .advance(self.x + self.tab_offset + p.edge_width[i].0);
        }
        slot.advance += p.edge_width[i].0 + p.edge_width[i].1;
        let advance = slot.advance;
        self.x += advance;
        if i >= self.fit_end && !p.itemization.boxes.is_empty() {
            slot.fits_line = fits(self.x - self.origin, self.available);
        }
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
        if matches!(cell.kind, ItemKind::AtomicInline { .. }) {
            self.atomic_count += 1;
        }
        if is_placed_text_range(cell, &p.settings) {
            self.text_range_count += 1;
        }
        self.cursor += 1;
    }

    fn start_visual(&mut self, p: &Prepared) {
        self.glyphs.reserve_exact(self.glyph_count);
        self.text_ranges.reserve_exact(self.text_range_count);
        self.atomics.reserve_exact(self.atomic_count);
        let base = p.bases[self.start];
        let keep_spaces = self.text_ends.is_some_and(|(first, i)| {
            let cell = &p.flow.cells[i];
            if !matches!(self.b.kind, BreakKind::Soft | BreakKind::Emergency)
                || cell.kind != ItemKind::Text
                || cell.ch != ' '
                || p.styles[cell.style].white_space != WhiteSpace::BreakSpaces
                || !p.settings.applies(PlaceRule::BreakSpacesLevel)
            {
                return false;
            }
            // Keep the shaped run when breaking inside the first text item,
            // or at a fitting prefix of a later item. Rewinding across an
            // item boundary leaves trailing space at the paragraph level.
            let at = p.break_space_items.partition_point(|item| item.end <= i);
            let item = &p.break_space_items[at];
            let through = self.used + (p.prefix[item.end] - p.prefix[i + 1]);
            if item.end <= i + 1 || fits(through, self.available) {
                return false;
            }
            if item.start <= first || fits(self.used, self.available) {
                return true;
            }
            // Only a fitting preceding word can rewind the overflowing
            // prefix to the paragraph level. Offer its discretionary glyph
            // with the word even when the kept space itself paints none.
            let before = self.used - (p.prefix[i + 1] - p.prefix[item.start]);
            let hyphen = p
                .spaced_hyphens
                .binary_search_by_key(&(item.start - 1), |h| h.cell)
                .map_or(0., |at| p.spaced_hyphens[at].width);
            !fits(before + hyphen, self.available)
        });
        // A fitting soft continuation consisting entirely of hanging spaces
        // exposes the first space separately if its text item continues.
        if self.b.kind == BreakKind::Soft
            && self.start > 0
            && p.flow.cells[self.start - 1].kind != ItemKind::ForcedBreak
            && p.settings.applies(PlaceRule::SpaceAfterPlace)
            && fits(self.x - self.origin, self.available)
        {
            if let Some((first, last)) = self.text_ends {
                if self.fit_end <= first
                    && last < self.ink_end
                    && p.flow.cells[first].ch == ' '
                    && p.flow
                        .cells
                        .get(self.end)
                        .is_some_and(|next| next.kind == ItemKind::Text)
                    && p.flow.same_text_item(last, self.end)
                {
                    self.prefix_spaces = first..first + 1;
                }
            }
        }
        self.content_fits = fits(self.used, self.available);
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
        self.pen_gap = self.x - self.aligned;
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
        self.phase = Phase::Visual(Box::new(
            bidi::VisualOrder::new(
                self.start..self.end,
                base,
                self.hyphen_end.map(|end| {
                    let run = p.runs.partition_point(|r| r.run.bytes.end < end);
                    (p.flow.index(end) - 1, p.runs[run].run.level.0)
                }),
            )
            .with_paint_positions(p.settings.applies(PlaceRule::RemovedBesideNext))
            .with_kept_spaces(keep_spaces)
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
        ));
    }
}

#[cfg(test)]
mod tests;

/// The shaping run that holds cell `i`.
fn run_of(p: &Prepared, i: usize) -> usize {
    let byte = p.flow.byte(i);
    p.runs.partition_point(|r| r.run.bytes.end <= byte)
}
