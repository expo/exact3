//! Direct single-run LTR line emission for plain cached lines without
//! inline boxes, tabs, soft hyphens, justification, or custom spacing.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl PaintJob {
    pub(super) fn try_paint_simple_ltr(
        &mut self,
        p: &Prepared,
        shaper: &mut dyn Shaper,
        budget: &mut Budget,
    ) -> Option<Poll<(Line, f64)>> {
        if !self.synchronous && (self.end - self.start) > STEPS_PER_CHARGE {
            return None;
        }
        #[cfg(test)]
        if self.lookup_every_cell || self.whole_walk.is_some() {
            return None;
        }
        let [cache] = p.runs.as_slice() else {
            return None;
        };
        let [style] = p.styles.as_slice() else {
            return None;
        };
        if cache.run.level.0 != 0
            || p.bases.get(self.start) != Some(&0)
            || !p.itemization.boxes.is_empty()
            || !p.tabs.is_empty()
            || !p.edge_prefix.is_empty()
            || !p.spaced_hyphens.is_empty()
            || p.flow.has_place
            || p.flow.has_paint_positions
            || p.shape_failure.is_some()
            || style.vertical_align != VerticalAlign::Baseline
            || style.white_space == WhiteSpace::BreakSpaces
            || style.letter_spacing != LayoutUnit::ZERO
            || style.word_spacing != LayoutUnit::ZERO
        {
            return None;
        }
        if style.text_align == TextAlign::Justify
            && matches!(self.b.kind, BreakKind::Soft | BreakKind::Emergency)
        {
            return None;
        }
        if self.b.byte < p.flow.text.len()
            && self.end > self.start
            && p.flow.cells[self.end - 1].ch == '\u{ad}'
        {
            return None;
        }
        let mut ink_end = self.end;
        while ink_end > self.fit_end {
            let c = &p.flow.cells[ink_end - 1];
            if c.kind == ItemKind::ForcedBreak
                || whitespace::phase_two(style.white_space) != whitespace::Trailing::Hang
            {
                ink_end -= 1;
            } else {
                break;
            }
        }
        if ink_end != self.fit_end || self.first >= ink_end {
            return None;
        }
        let cells = &p.flow.cells;
        for cell in &cells[self.start..self.first] {
            if !matches!(cell.kind, ItemKind::Text | ItemKind::ForcedBreak)
                || has_text_range(cell, &p.settings)
            {
                return None;
            }
        }
        for cell in &cells[self.first..ink_end] {
            if cell.kind != ItemKind::Text {
                return None;
            }
        }
        for cell in &cells[ink_end..self.end] {
            if !matches!(cell.kind, ItemKind::Text | ItemKind::ForcedBreak)
                || has_text_range(cell, &p.settings)
            {
                return None;
            }
        }
        let first_byte = p.flow.byte(self.first);
        let last_byte = p.flow.byte(ink_end);
        if first_byte < cache.run.bytes.start || last_byte > cache.run.bytes.end {
            return None;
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
            join_start: joining && joined(first_byte),
            join_end: joining && joined(last_byte),
            hyphen: false,
        };
        let LineSource::Cached(indices) = cache.line_source(
            style,
            first_byte..last_byte,
            p.settings.joining,
            edges,
            shaper.capabilities(),
        ) else {
            return None;
        };
        if !budget.charge(1) {
            return Some(Poll::Pending);
        }
        self.ends = None;
        #[cfg(test)]
        {
            self.steps += (self.end - self.start).min(STEPS_PER_CHARGE).max(1);
        }
        let run_glyphs = &cache.shaped.glyphs[indices];
        let font = cache.shaped.font;
        let run_ext = extents(p.metrics[0], style);
        let ascent = self.ascent.max(run_ext.above);
        let descent = self.descent.max(run_ext.below);
        let baseline = unit(ascent, Rounding::Trunc);
        let needs_align_offset = matches!(
            style.text_align,
            TextAlign::Center | TextAlign::Right | TextAlign::End
        );
        let (aligned, precomputed_used) = if needs_align_offset {
            let mut x = self.origin;
            let mut gi = 0usize;
            while gi < run_glyphs.len() {
                let cl = run_glyphs[gi].cluster;
                let mut adv = f64::from(run_glyphs[gi].advance);
                gi += 1;
                while gi < run_glyphs.len() && run_glyphs[gi].cluster == cl {
                    adv += f64::from(run_glyphs[gi].advance);
                    gi += 1;
                }
                x += adv;
            }
            let used = x - self.origin;
            let spare = self.available - used;
            let spare = if spare < -FIT_ALLOWANCE { 0. } else { spare };
            let aligned = self.origin
                + match style.text_align {
                    TextAlign::Center => spare / 2.,
                    TextAlign::Right | TextAlign::End => spare,
                    _ => 0.,
                };
            (aligned, Some(used))
        } else {
            (self.origin, None)
        };
        let mut glyphs = Vec::with_capacity(run_glyphs.len());
        let mut pen = aligned;
        let mut ci = self.first;
        let mut gi = 0usize;
        while gi < run_glyphs.len() {
            let cl = run_glyphs[gi].cluster;
            let cl_byte = cl as usize;
            while ci < ink_end && cells[ci].byte < cl_byte {
                ci += 1;
            }
            let mut g_end = gi + 1;
            while g_end < run_glyphs.len() && run_glyphs[g_end].cluster == cl {
                g_end += 1;
            }
            let source_end = if g_end < run_glyphs.len() {
                let next_byte = run_glyphs[g_end].cluster as usize;
                let mut next_ci = ci + 1;
                while next_ci < ink_end && cells[next_ci].byte < next_byte {
                    next_ci += 1;
                }
                cells[next_ci - 1].source.end
            } else {
                cells[ink_end - 1].source.end
            };
            let source = cells[ci].source.start..source_end;
            let mut cluster_adv = 0.;
            let mut g_inline = pen;
            for glyph in &run_glyphs[gi..g_end] {
                let advance = f64::from(glyph.advance);
                glyphs.push(PlacedGlyph {
                    glyph: glyph.clone(),
                    source: source.clone(),
                    font,
                    inline: unit(g_inline, Rounding::Trunc),
                    baseline,
                });
                g_inline += advance;
                cluster_adv += advance;
            }
            pen += cluster_adv;
            gi = g_end;
        }
        let used = precomputed_used.unwrap_or(pen - self.origin);
        let mut typed = unit(used, Rounding::Ceil);
        if fits(used, self.available) {
            typed = typed.min(unit(self.available.max(0.), Rounding::Trunc));
        }
        let line = Line {
            bytes: p.flow.byte(self.start)..self.b.byte,
            source: cells[self.start].source.start..cells[self.end - 1].source.end,
            block: self.block,
            origin: unit(aligned, Rounding::Trunc),
            height: unit(ascent + descent, Rounding::Ceil),
            baseline,
            used: typed,
            available: unit(self.available, Rounding::NearestAway),
            scrollable_width: typed,
            selection_extension: None,
            discretionary: None,
            forced: self.b.kind == BreakKind::Forced,
            empty_inline_line: false,
            hanging: None,
            shifted_baselines: false,
            glyphs,
            text_ranges: Vec::new(),
            atomics: Vec::new(),
            pieces: Vec::new(),
            shape_failure: None,
        };
        Some(Poll::Ready((line, used)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint_slow(
        p: &Prepared,
        start: usize,
        b: CssBreak,
        origin: f64,
        available: f64,
        shaper: &mut dyn Shaper,
    ) -> (Line, f64) {
        let mut job = PaintJob::new(p, start, b, LayoutUnit::ZERO, origin, available);
        job.synchronous = true;
        // Bypass fast path by stepping the state machine directly.
        while job.find_ends(p) {}
        loop {
            if job.step(p, shaper) == Poll::Ready(true) {
                return job.finish(p);
            }
        }
    }

    #[test]
    fn fast_ltr_paint_and_intrinsic_match_full_state_machine() {
        let samples = [
            "The quick brown fox jumps over the lazy dog near the river bank.",
            "SingleWord",
            "Tabs? No, plain punctuation: (hello), [world], {123.45}!",
            "Mixed LTR with Arabic مرحبا بالعالم and back to English 2026.",
        ];
        for text in samples {
            for align in [
                TextAlign::Left,
                TextAlign::Start,
                TextAlign::Center,
                TextAlign::Right,
                TextAlign::End,
                TextAlign::Justify,
            ] {
                for indent in [LayoutUnit::ZERO, LayoutUnit::from_raw(12 * 64)] {
                    let mut shaper = DeterministicShaper { em: 14. };
                    let style = TextStyle {
                        text_align: align,
                        ..Default::default()
                    };
                    let settings = Settings {
                        width: LayoutUnit::from_raw(180 * 64),
                        indent,
                        ..Default::default()
                    };
                    let p = Prepared::new(&Items::plain(text), &[style], settings, &mut shaper)
                        .unwrap();
                    // Verify fast `layout` lines match slow `paint_slow` bit-for-bit.
                    let lines = p.layout(&mut shaper, None);
                    for line in &lines {
                        let start = p.flow.index(line.bytes.start);
                        let b = *p.breaks.iter().find(|b| b.byte == line.bytes.end).unwrap();
                        let line_indent = if start == 0 { indent.to_f64() } else { 0. };
                        let avail = p.settings.width.to_f64() - line_indent;
                        let (mut slow, _) =
                            paint_slow(&p, start, b, line_indent, avail, &mut shaper);
                        slow.block = line.block;
                        assert_eq!(line, &slow, "align={align:?} indent={indent:?} text={text}");
                    }
                    // Verify fast `min_content_width` & `max_content_width` match slow `paint_slow`.
                    for is_min in [false, true] {
                        let fast_w = if is_min {
                            p.min_content_width(&mut shaper)
                        } else {
                            p.max_content_width(&mut shaper)
                        };
                        let mut slow_max: f64 = 0.;
                        let mut start = 0;
                        for &b in &p.breaks {
                            let end = p.flow.index(b.byte);
                            let st = &p.styles[p.flow.cells[end - 1].style];
                            let ordinary = b.kind != BreakKind::Emergency
                                || st.overflow_wrap == OverflowWrap::Anywhere
                                || st.word_break == WordBreak::BreakWord;
                            if !(matches!(b.kind, BreakKind::Forced | BreakKind::End)
                                || is_min && ordinary)
                            {
                                continue;
                            }
                            let seg_indent = if start == 0 { indent.to_f64() } else { 0. };
                            let (ln, used) = paint_slow(&p, start, b, seg_indent, 0., &mut shaper);
                            let contrib = if is_min && unit(used, Rounding::Ceil) == ln.used {
                                p.minimum_line_width(&ln).to_f64()
                            } else {
                                used
                            };
                            slow_max = slow_max.max(seg_indent + contrib);
                            start = end;
                        }
                        assert_eq!(
                            fast_w,
                            unit(slow_max, Rounding::Ceil),
                            "intrinsic min={is_min} align={align:?} text={text}"
                        );
                    }
                }
            }
        }
    }
}
