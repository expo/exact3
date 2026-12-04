use super::*;

impl PaintJob {
    pub(super) fn start_emit(&mut self, p: &Prepared, i: usize) {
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
        if (self.fit_end..self.ink_end).contains(&i)
            && (cell.ch == ' '
                || cell.kind == ItemKind::Tab && p.settings.applies(PlaceRule::TabRange))
        {
            let [a, b] = self.hanging.get_or_insert([inline, end]);
            *a = a.min(inline);
            *b = b.max(end);
        }
        if is_placed_text_range(cell, &p.settings) {
            let left = unit(inline, Rounding::Trunc);
            self.text_ranges.push(PlacedTextRange {
                byte: cell.byte,
                glyphs_before: self.glyphs.len(),
                gap: unit(self.pen_gap + slot.visual_edges[0], Rounding::NearestAway),
                advance: unit(content, Rounding::NearestAway),
                range: LineTextRange {
                    character: cell.ch,
                    source: cell.source.clone(),
                    position: LayoutPoint {
                        x: left,
                        y: baseline,
                    },
                    width: unit(end, Rounding::Trunc) - left,
                },
            });
            self.pen_gap = slot.visual_edges[1];
        } else if !slot.has_glyphs() {
            self.pen_gap += slot.visual_edges[0] + content + slot.visual_edges[1];
        }
        self.x = end + slot.visual_edges[1];
        if let Some(index) = p.itemization.contexts[i] {
            let extra = self
                .selection_extension
                .as_ref()
                .filter(|(extent, _)| {
                    cell.source.end == extent.source.end && cell.kind == ItemKind::Text
                })
                .map_or(0., |(extent, _)| extent.advance.to_f64());
            let bounds = [inline + extra.min(0.), end + extra.max(0.)];
            self.phase = Phase::EmitBox {
                cell: i,
                index,
                baseline,
                interval: bounds,
                inline,
                content: bounds,
                visual: self.visual_cursor,
                up: None,
                piece_level: self.piece_level(p, i, p.itemization.boxes[index].cells.end),
                range_end,
            };
        } else {
            self.emit_glyphs(p, i, baseline, inline, range_end);
        }
    }

    /// Each culled ancestor exposes the text fragment of the innermost
    /// inline that owns the character, including its hanging-space split.
    fn piece_level(&self, p: &Prepared, cell: usize, owner_end: usize) -> Option<u8> {
        let style = p.flow.cells[cell].style;
        // A space hanging at a soft wrap is a rectangle of its
        // own, like a run at another bidi level.
        let continues = p.flow.cells[cell].ch == ' '
            && owner_end > self.end
            && p.flow.same_text_item(cell, self.end);
        let hanging = matches!(self.b.kind, BreakKind::Soft | BreakKind::Emergency)
            && (self.fit_end..self.ink_end).contains(&cell)
            && (!p.settings.applies(PlaceRule::SpaceAfterPlace)
                || continues
                || self.content_fits
                    && !self.slots[owner_end.min(self.end) - 1 - self.start].fits_line);
        // Leading preserved spaces form a separate shaping item.
        let leading = self.prefix_spaces.contains(&cell)
            || self.justification_edges.is_some() && (self.first..self.leading_end).contains(&cell);
        if leading {
            Some(u8::MAX - 1)
        } else if hanging && self.selection_extension.is_some() {
            self.order_levels[cell - self.start]
        } else if hanging {
            Some(u8::MAX)
        } else if p.flow.cells[cell].ch == ' '
            && match p.styles[style].white_space {
                WhiteSpace::BreakSpaces => p.settings.applies(PlaceRule::BreakSpacesLevel),
                WhiteSpace::PreWrap => !continues && p.settings.applies(PlaceRule::SpaceAfterPlace),
                _ => false,
            }
        {
            self.order_levels[cell - self.start]
        } else {
            p.bidi.levels.get(cell).copied().flatten()
        }
    }

    /// Emits one cell when the paragraph has no inline boxes and the cell has at most one glyph.
    /// Returns the exact number of `step()` iterations replaced (1 if glyphless, 3 if 1 glyph).
    #[inline]
    pub(super) fn emit_plain_cell(&mut self, p: &Prepared, i: usize) -> usize {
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
        if (self.fit_end..self.ink_end).contains(&i)
            && (cell.ch == ' '
                || cell.kind == ItemKind::Tab && p.settings.applies(PlaceRule::TabRange))
        {
            let [a, b] = self.hanging.get_or_insert([inline, end]);
            *a = a.min(inline);
            *b = b.max(end);
        }
        if is_placed_text_range(cell, &p.settings) {
            let left = unit(inline, Rounding::Trunc);
            self.text_ranges.push(PlacedTextRange {
                byte: cell.byte,
                glyphs_before: self.glyphs.len(),
                gap: unit(self.pen_gap + slot.visual_edges[0], Rounding::NearestAway),
                advance: unit(content, Rounding::NearestAway),
                range: LineTextRange {
                    character: cell.ch,
                    source: cell.source.clone(),
                    position: LayoutPoint {
                        x: left,
                        y: baseline,
                    },
                    width: unit(end, Rounding::Trunc) - left,
                },
            });
            self.pen_gap = slot.visual_edges[1];
        } else if !slot.has_glyphs() {
            self.pen_gap += slot.visual_edges[0] + content + slot.visual_edges[1];
        }
        self.x = end + slot.visual_edges[1];
        let Some(mut glyph) = slot.first_glyph.take() else {
            return 1;
        };
        if let Some(h_end) = self.hyphen_end {
            let hyphen = &p.flow.cells[p.flow.index(h_end) - 1];
            if cell.byte < hyphen.byte {
                slot.source_end = slot.source_end.min(hyphen.source.start);
            }
        }
        let origin = unit(inline, Rounding::Trunc);
        if expansion != 0. || range_end.is_some() {
            let g_end = range_end.unwrap_or(inline + f64::from(glyph.advance) + expansion);
            glyph.advance = (unit(g_end, Rounding::Trunc) - origin).to_f64() as f32;
        }
        let g_advance = f64::from(glyph.advance);
        self.glyphs.push(PlacedGlyph {
            glyph,
            source: cell.source.start..slot.source_end,
            font: slot.font,
            inline: origin,
            baseline,
        });
        self.pen_gap = self.x - origin.to_f64() - g_advance;
        3
    }

    pub(super) fn emit_glyphs(
        &mut self,
        p: &Prepared,
        i: usize,
        baseline: LayoutUnit,
        inline: f64,
        range_end: Option<f64>,
    ) {
        let expansion = self.expansion(p, i);
        let slot = &mut self.slots[i - self.start];
        self.phase = if !slot.has_glyphs() {
            Phase::Emit
        } else {
            // The chosen hyphen owns its source even when it was invisible
            // during shaping and the preceding cluster originally covered it.
            if let Some(end) = self.hyphen_end {
                let hyphen = &p.flow.cells[p.flow.index(end) - 1];
                if p.flow.cells[i].byte < hyphen.byte {
                    slot.source_end = slot.source_end.min(hyphen.source.start);
                }
            }
            let first = slot.first_glyph.take();
            let next_glyph = slot.extra_glyphs.head;
            slot.extra_glyphs.clear();
            Phase::EmitGlyphs {
                first,
                next_glyph,
                source: p.flow.cells[i].source.start..slot.source_end,
                baseline,
                inline,
                font: slot.font,
                expansion,
                range_end,
            }
        };
    }

    pub(super) fn expansion(&self, p: &Prepared, i: usize) -> f64 {
        if self.justifiable_space(p, i) {
            self.share
        } else {
            0.
        }
    }

    pub(super) fn justifiable_space(&self, p: &Prepared, i: usize) -> bool {
        (self.first..self.fit_end).contains(&i)
            && i != self.skipped_space
            && p.flow.cells[i].ch == ' '
    }

    pub(super) fn justification_end(&self, cell: usize) -> Option<f64> {
        let edges = self.justification_edges?;
        match self.order.get(self.visual_cursor) {
            None => Some(edges[1]),
            Some(&next) if (cell < self.leading_end) != (next < self.leading_end) => Some(edges[0]),
            _ => None,
        }
    }

    pub(super) fn finish(&mut self, p: &Prepared) -> (Line, f64) {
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
                available: unit(self.available, Rounding::NearestAway),
                scrollable_width,
                selection_extension: self.selection_extension.take(),
                discretionary: self.hyphen_end.map(|end| end - '\u{ad}'.len_utf8()),
                forced: self.b.kind == BreakKind::Forced,
                empty_inline_line,
                hanging: self
                    .hanging
                    .map(|[a, b]| [unit(a, Rounding::Trunc), unit(b, Rounding::Trunc)]),
                shifted_baselines: self.alignment.as_ref().is_some_and(|a| a.shifted),
                glyphs: core::mem::take(&mut self.glyphs),
                text_ranges: core::mem::take(&mut self.text_ranges),
                atomics: core::mem::take(&mut self.atomics),
                pieces: core::mem::take(&mut self.placed_pieces),
                shape_failure: self.shape_failure,
            },
            self.used - self.fit_excess,
        )
    }
}

#[inline]
pub(super) fn is_placed_text_range(cell: &Cell, settings: &Settings) -> bool {
    !cell.source.is_empty()
        && match cell.kind {
            ItemKind::ForcedBreak => settings.applies(PlaceRule::NewlineRange),
            ItemKind::Tab => settings.applies(PlaceRule::TabRange),
            ItemKind::BidiControl('\u{200e}' | '\u{200f}' | '\u{61c}') => {
                settings.applies(PlaceRule::DirectionalMark)
            }
            _ => false,
        }
}
