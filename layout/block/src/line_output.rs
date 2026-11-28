use super::*;
use exact_text::lines::{Line, PlacedInline, Prepared};
use std::collections::HashMap;
fn range(bytes: &mut Vec<u8>, r: &std::ops::Range<usize>) {
    for n in [r.start, r.end] {
        bytes.extend((n as u64).to_le_bytes())
    }
}
pub(super) struct LineOutput {
    line: Line,
    offset: LayoutPoint,
    glyph: usize,
    atomic: usize,
    piece: usize,
    /// The line's inline content area, top and bottom from the line box's
    /// top, measured from the engine's baselines.
    block_extent: [U; 2],
    inline_extent: [U; 2],
    font_edges: Option<(usize, [U; 2])>,
    /// The next flow cell to visit, and the end of the line's cells.
    cells: [usize; 2],
    /// The last glyphless or padded cell's font area.
    cell_extent_cache: Option<(usize, [U; 2])>,
}

/// The accumulated relative offset of each inline box of a paragraph, by
/// box index and by node; empty when no inline box is relatively
/// positioned (CSS 2 §9.4.3: the box and its contents move after the line
/// is laid out, and its advance stays where it was).
#[derive(Default)]
pub(super) struct Shifts {
    by_box: Vec<LayoutPoint>,
    by_node: HashMap<NodeKey, LayoutPoint>,
}

impl Shifts {
    pub fn new(
        f: &BlockFrame,
        ctx: &StepContext<'_>,
        prepared: &Prepared,
    ) -> Result<Self, UnitDiagnostic> {
        let boxes = &prepared.itemization.boxes;
        if !boxes
            .iter()
            .any(|b| ctx.tree.style(b.node).position == Position::Relative)
        {
            return Ok(Self::default());
        }
        let basis = f.child_percent_basis();
        let writing = ctx.tree.style(ctx.node).writing;
        let calc = ctx.tree.calc_table();
        let mut by_box: Vec<LayoutPoint> = Vec::with_capacity(boxes.len());
        let mut by_node = HashMap::new();
        for b in boxes {
            let mut shift = b.parent.map_or(LayoutPoint::default(), |p| by_box[p]);
            let style = ctx.tree.style(b.node);
            if style.position == Position::Relative {
                shift = translate(shift, relative_offset(style.inset, basis, writing, calc)?);
            }
            by_box.push(shift);
            by_node.insert(b.node, shift);
        }
        Ok(Self { by_box, by_node })
    }

    fn cell(&self, prepared: &Prepared, cell: usize) -> LayoutPoint {
        match prepared.itemization.contexts.get(cell).copied().flatten() {
            Some(b) if !self.by_box.is_empty() => self.by_box[b],
            _ => LayoutPoint::default(),
        }
    }

    fn node(&self, node: NodeKey) -> LayoutPoint {
        self.by_node.get(&node).copied().unwrap_or_default()
    }
}

/// The font's content area relative to the placed baseline (CSS Inline 3 §5).
fn font_extents(style: &TextStyle, shaper: &mut impl Shaper) -> Result<[U; 2], UnitDiagnostic> {
    let metrics = shaper.metrics(style.font.font);
    Ok([
        U::saturating_from_f64(-f64::from(metrics.ascent), Rounding::Floor)?,
        U::saturating_from_f64(f64::from(metrics.descent), Rounding::Ceil)?,
    ])
}
impl LineOutput {
    pub fn new(f: &mut BlockFrame, line: Line, mut offset: LayoutPoint, inline_shift: U) -> Self {
        if !line.empty_inline_line {
            f.adjoins = false;
            f.has_content = true;
            f.pending = MarginStrut::default();
            f.cleared_end_margin = false;
        }
        // A phantom line (CSS 2 §9.4.2: only empty inline boxes) is not in
        // the flow: the cursor and the pending margin stay as they were.
        if !line.empty_inline_line {
            f.cursor = LayoutSum::ZERO
                .add_unit(offset.y)
                .add_unit(line.block)
                .add_unit(line.height);
        }
        f.width = f.width.max(line.origin + line.used + inline_shift);
        offset.x = offset.x + inline_shift;
        if !line.empty_inline_line {
            f.baseline(
                Some(line.baseline),
                Some(line.baseline),
                offset.y + line.block,
            );
        }
        let bytes = &mut f.lines;
        range(bytes, &line.bytes);
        range(bytes, &line.source);
        for (i, n) in [
            offset.x + line.origin,
            offset.y + line.block,
            line.height,
            line.baseline,
            line.used,
        ]
        .into_iter()
        .enumerate()
        {
            if i == 1 {
                f.alignment.coordinate(bytes.len());
            }
            bytes.extend(n.raw().to_le_bytes())
        }
        bytes.push(line.forced.into());
        bytes.extend((line.glyphs.len() as u64).to_le_bytes());

        let left = offset.x + line.origin;
        Self {
            block_extent: [U::MAX, U::MIN],
            inline_extent: [left, left + line.scrollable_width],
            font_edges: None,
            cells: [usize::MAX; 2],
            cell_extent_cache: None,
            line,
            offset,
            glyph: 0,
            atomic: 0,
            piece: 0,
        }
    }

    fn publish_overflow(&self, f: &mut BlockFrame, ctx: &StepContext<'_>) {
        // CSS Overflow 3 §2.2 and CSS Inline 3 §5: the line box and its
        // inline content area contribute separately. End padding follows flow.
        let top = self.offset.y + self.line.block;
        let extent = if self.block_extent[0] <= self.block_extent[1] {
            [
                self.block_extent[0].min(Z),
                self.block_extent[1].max(self.line.height),
            ]
        } else {
            [Z, self.line.height]
        };
        let start = top + extent[0];
        let padding = f
            .scroll_content
            .is_some()
            .then_some(f.metrics.padding.bottom)
            .unwrap_or(Z);
        let end = top + extent[1].max(self.line.height + padding);
        let [left, right] = self.inline_extent;
        if f.scroll_content.is_none() {
            f.include_overflow(
                LayoutRect {
                    x: left,
                    y: start,
                    width: right - left,
                    height: end - start,
                },
                LayoutPoint::default(),
            );
        }
        if let Some(scroll) = &mut f.scroll_content {
            scroll.include_flow(
                point(left, start),
                LayoutSize {
                    width: right - left,
                    height: end - start,
                },
                LayoutSides::default(),
                LayoutSides {
                    bottom: Z,
                    ..f.metrics.padding
                },
                ctx.tree.style(ctx.node).writing.reversed_physical_axes(),
            );
        }
    }

    /// At most 128 of the line's flow cells a call. Tabs emit no glyph.
    fn visit_cells(
        &mut self,
        prepared: &Prepared,
        box_edges: &HashMap<usize, Vec<(usize, [U; 2])>>,
        shaper: &mut impl Shaper,
    ) -> Result<bool, UnitDiagnostic> {
        let flow = &prepared.flow;
        if self.cells[0] == usize::MAX {
            self.cells = [
                flow.index(self.line.bytes.start),
                flow.index(self.line.bytes.end),
            ];
        }
        let [start, end] = self.cells;
        let stop = end.min(start + 128);
        for (i, cell) in flow.cells[start..stop].iter().enumerate() {
            let style = &prepared.styles[cell.style];
            if style.vertical_align != VerticalAlign::Baseline {
                continue;
            }
            let tab = cell.kind == exact_text::items::ItemKind::Tab;
            // Shifted pieces have already measured the aligned border area.
            let boxes = (!self.line.shifted_baselines)
                .then(|| box_edges.get(&cell.style))
                .flatten();
            if !tab && boxes.is_none() {
                continue;
            }
            let extent = match self.cell_extent_cache {
                Some((previous, extent)) if previous == cell.style => extent,
                _ => {
                    let mut extent = font_extents(style, shaper)?;
                    for &(font, [above, below]) in boxes.into_iter().flatten() {
                        let edges = font_extents(&prepared.styles[font], shaper)?;
                        extent = [
                            extent[0].min(edges[0] - above),
                            extent[1].max(edges[1] + below),
                        ];
                    }
                    extent
                }
            };
            self.cell_extent_cache = Some((cell.style, extent));
            // A glyphless tab sits on its box's placed baseline, which a
            // shifted box moves off the line's.
            let index = start + i;
            let baseline = match (
                tab,
                prepared.itemization.contexts.get(index).copied().flatten(),
            ) {
                (true, Some(b)) => {
                    let node = prepared.itemization.boxes[b].node;
                    self.line
                        .pieces
                        .iter()
                        .find(|p| p.node == node && p.extent_of.is_none())
                        .map_or(self.line.baseline, |p| p.baseline)
                }
                _ => self.line.baseline,
            };
            self.block_extent[0] = self.block_extent[0].min(baseline + extent[0]);
            self.block_extent[1] = self.block_extent[1].max(baseline + extent[1]);
        }
        self.cells[0] = stop;
        Ok(stop == end)
    }

    pub fn step(
        &mut self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
        fragments: &HashMap<NodeKey, FragmentId>,
        piece_indices: &mut HashMap<NodeKey, u32>,
        prepared: &Prepared,
        box_edges: &HashMap<usize, Vec<(usize, [U; 2])>>,
        shifts: &Shifts,
        shaper: &mut impl Shaper,
        _budget: &mut Budget,
    ) -> Result<bool, UnitDiagnostic> {
        if !self.visit_cells(prepared, box_edges, shaper)? {
            return Ok(false);
        }
        let bytes = &mut f.lines;
        let line = &self.line;
        let offset = self.offset;
        let end = (self.glyph + 128).min(line.glyphs.len());
        for g in &line.glyphs[self.glyph..end] {
            let cell = prepared.flow.index(g.glyph.cluster as usize);
            let style = prepared.flow.cells[cell].style;
            let edges = match self.font_edges {
                Some((previous, edges)) if previous == style => edges,
                _ => font_extents(&prepared.styles[style], shaper)?,
            };
            self.font_edges = Some((style, edges));
            self.block_extent[0] = self.block_extent[0].min(g.baseline + edges[0]);
            self.block_extent[1] = self.block_extent[1].max(g.baseline + edges[1]);
            for n in [
                g.glyph.id,
                g.glyph.cluster,
                g.font.0,
                g.glyph.advance.to_bits(),
                g.glyph.x_offset.to_bits(),
                g.glyph.y_offset.to_bits(),
            ] {
                bytes.extend(n.to_le_bytes())
            }
            range(bytes, &g.source);
            let shift = shifts.cell(prepared, cell);
            bytes.extend((offset.x + g.inline + shift.x).raw().to_le_bytes());
            f.alignment.coordinate(bytes.len());
            bytes.extend(
                (offset.y + line.block + g.baseline + shift.y)
                    .raw()
                    .to_le_bytes(),
            );
        }

        self.glyph = end;
        if end < line.glyphs.len() {
            return Ok(false);
        }
        if let Some(piece) = line.pieces.get(self.piece) {
            let style = &prepared.styles[piece.style];
            let extent = font_extents(style, shaper)?;
            let shift = shifts.node(piece.extent_of.unwrap_or(piece.node));
            if let Some(point) =
                self.publish_piece(f, ctx, piece, extent, piece_indices, fragments, shift)?
            {
                self.inline_extent[0] = self.inline_extent[0].min(point);
                self.inline_extent[1] = self.inline_extent[1].max(point);
            }
            self.piece += 1;
            #[cfg(debug_assertions)]
            {
                _budget.layout_work.inline_pieces += 1;
            }
            return Ok(false);
        }

        if self.atomic == 0 {
            // The line's scrollable inline extent, final once its pieces are
            // placed: the justified ranges and each inline box's edges.
            for n in self.inline_extent {
                bytes.extend(n.raw().to_le_bytes());
            }
            bytes.extend((line.atomics.len() as u64).to_le_bytes());
            self.publish_overflow(f, ctx);
        }
        let bytes = &mut f.lines;
        if let Some(a) = line.atomics.get(self.atomic) {
            bytes.extend(a.node.index.to_le_bytes());
            bytes.extend(a.node.generation.to_le_bytes());
            range(bytes, &a.source);
            for (i, n) in [
                a.inline + offset.x,
                line.block + a.top + offset.y,
                a.size.width,
                a.size.height,
            ]
            .into_iter()
            .enumerate()
            {
                if i == 1 {
                    f.alignment.coordinate(bytes.len());
                }
                bytes.extend(n.raw().to_le_bytes())
            }

            let pos = translate(offset, point(a.inline, line.block + a.top));
            if let Some(&id) = fragments.get(&a.node) {
                let style = ctx.tree.style(a.node);
                let calc = ctx.tree.calc_table();
                let m = sides(style.margin, f.metrics.inner(0), calc)?;
                let mut at = translate(pos, point(m.left, m.top));
                if style.position == Position::Relative {
                    // CSS 2 §9.4.3: the box moves after the line is laid
                    // out; its advance and baseline stay where they were.
                    let basis = f.child_percent_basis();
                    let writing = ctx.tree.style(ctx.node).writing;
                    at = translate(at, relative_offset(style.inset, basis, writing, calc)?);
                }
                f.place(ctx, id, at);
            } else {
                f.pending_oof.push_back(OutOfFlow {
                    node: a.node,
                    static_position: pos,
                    static_writing: ctx.tree.style(ctx.node).writing,
                    containing_block: None,
                    static_rect: None,
                });
            }
            self.atomic += 1;
        }
        Ok(self.atomic == line.atomics.len())
    }

    fn publish_piece(
        &self,
        f: &mut BlockFrame,
        ctx: &StepContext<'_>,
        piece: &PlacedInline,
        extent: [U; 2],
        indices: &mut HashMap<NodeKey, u32>,
        fragments: &HashMap<NodeKey, FragmentId>,
        shift: LayoutPoint,
    ) -> Result<Option<U>, UnitDiagnostic> {
        // A culled box's rectangle is its own text's content area, a
        // descendant box's border area or an atomic inline's border box; its
        // own padding and border are zero.
        let source = piece.extent_of.unwrap_or(piece.node);
        let style = ctx.tree.style(source);
        let calc = ctx.tree.calc_table();
        let mut padding = sides(style.padding, f.metrics.inner(0), calc)?;
        let mut border = style.border;
        if !piece.edges[0] {
            padding.left = Z;
            border.left = Z;
        }
        if !piece.edges[1] {
            padding.right = Z;
            border.right = Z;
        }
        let (mut inline, mut width) = (piece.inline, piece.width);
        let (top, height) = if self.line.empty_inline_line {
            (Z, Z)
        } else if let (Some([top, _]), Some(&id)) = (
            piece.atomic,
            piece.extent_of.and_then(|n| fragments.get(&n)),
        ) {
            let m = sides(style.margin, f.metrics.inner(0), calc)?;
            let size = ctx.arena.get(id).size;
            inline = inline + m.left;
            width = size.width;
            (padding, border) = Default::default();
            (top + m.top, size.height)
        } else {
            (
                piece.baseline + extent[0] - padding.top - border.top,
                extent[1] - extent[0] + padding.top + padding.bottom + border.top + border.bottom,
            )
        };
        if piece.extent_of.is_some() {
            (padding, border) = Default::default();
        }
        let offset = translate(
            translate(self.offset, point(inline, self.line.block + top)),
            shift,
        );
        let size = LayoutSize { width, height };
        // Hanging white space inside the piece takes no part in its
        // scrollable overflow (the pinned browser's closing-edge controls).
        let mut overflow = LayoutRect {
            width: size.width,
            height: size.height,
            ..LayoutRect::default()
        };
        if let Some([a, b]) = self.line.hanging {
            let overlap = (b.min(inline + width) - a.max(inline)).max(Z);
            if a + b > inline + inline + width {
                overflow.width = overflow.width - overlap;
            } else {
                overflow.x = overlap;
                overflow.width = overflow.width - overlap;
            }
        }
        let index = indices.entry(piece.node).or_default();
        let id = ctx.arena.insert(Fragment {
            node: piece.node,
            index: *index,
            key: (ctx.key.unwrap().0, ctx.tree.epoch(piece.node)),
            size,
            padding,
            border,
            overflow,
            ..Fragment::default()
        });
        *index += 1;
        f.refs.push(id);
        f.place(ctx, id, offset);
        // A zero-width inline can place a point beyond the line's text.
        // Hanging space does not move the line's scrollable edge.
        Ok((width == Z && height > Z && self.line.hanging.is_none()).then_some(offset.x))
    }
}

/// The byte span of each line record in published line bytes, and the
/// offsets of its block coordinates: the line box top, each glyph's
/// baseline and each atomic inline's top.
fn line_records(bytes: &[u8]) -> Vec<(std::ops::Range<usize>, Vec<usize>)> {
    let word = |at: usize, n: usize| -> usize {
        let mut raw = [0; 8];
        raw[..n].copy_from_slice(&bytes[at..at + n]);
        u64::from_le_bytes(raw) as usize
    };
    let mut records = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let begin = at;
        let mut coordinates = vec![at + 36];
        at += 32 + 20 + 1;
        let glyphs = word(at, 8);
        at += 8;
        for _ in 0..glyphs {
            coordinates.push(at + 44);
            at += 48;
        }
        at += 8;
        let atomics = word(at, 8);
        at += 8;
        for _ in 0..atomics {
            coordinates.push(at + 28);
            at += 40;
        }
        records.push((begin..at, coordinates));
    }
    records
}

fn read_unit(bytes: &[u8], at: usize) -> U {
    U::from_raw(i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()))
}

/// The line box top and height of the record at byte `at`, whether the line
/// holds both glyphs and an atomic inline, and where the next record begins;
/// none past the last record.
pub fn line_box_at(bytes: &[u8], at: usize) -> Option<((U, U), bool, usize)> {
    if at >= bytes.len() {
        return None;
    }
    let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize;
    let mut next = at + 32 + 20 + 1;
    let glyphs = word(next);
    next += 8 + 48 * glyphs;
    next += 8;
    let atomics = word(next);
    next += 8 + 40 * atomics;
    let mixed = glyphs > 0 && atomics > 0;
    Some((
        (read_unit(bytes, at + 36), read_unit(bytes, at + 40)),
        mixed,
        next,
    ))
}

/// Each line box's top and height, in record order.
pub fn line_boxes(bytes: &[u8]) -> Vec<(U, U)> {
    line_records(bytes)
        .into_iter()
        .map(|(range, _)| {
            (
                read_unit(bytes, range.start + 36),
                read_unit(bytes, range.start + 40),
            )
        })
        .collect()
}

/// The line records whose line box top lies in `[from, to)`, each block
/// coordinate moved by `dy`.
pub fn cut_lines(bytes: &[u8], from: U, to: U, dy: U) -> Vec<u8> {
    let mut out = Vec::new();
    for (range, coordinates) in line_records(bytes) {
        let top = read_unit(bytes, range.start + 36);
        if top < from || top >= to {
            continue;
        }
        let base = out.len();
        out.extend_from_slice(&bytes[range.clone()]);
        for at in coordinates {
            let moved = read_unit(bytes, at) + dy;
            let at = base + at - range.start;
            out[at..at + 4].copy_from_slice(&moved.raw().to_le_bytes());
        }
    }
    out
}

/// Each line box's inline start and used inline size, in record order.
pub fn line_inline_extents(bytes: &[u8]) -> Vec<(U, U)> {
    line_records(bytes)
        .into_iter()
        .map(|(range, _)| {
            (
                read_unit(bytes, range.start + 32),
                read_unit(bytes, range.start + 48),
            )
        })
        .collect()
}
