//! Single-breaker glyphless line walking and exact shrink-wrap width solver
//! (`LLP 1186.004` D2 & D4).
//!
//! Shares `Measure::through`, `classify_candidate`, and `simple_ltr_line_range`
//! directly with `LineJob` and `PaintJob::try_paint_simple_ltr` (`P11`).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// Position of a glyphless line walk inside a `PreparedCore`'s cell flow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineCursor {
    pub cell: usize,
}

/// Metrics and byte/source bounds of one broken line without materializing
/// `Vec<PlacedGlyph>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineRange {
    pub cells: (usize, usize),
    pub bytes: (usize, usize),
    pub source: (usize, usize),
    pub used: LayoutUnit,
    pub height: LayoutUnit,
    pub baseline: LayoutUnit,
    pub forced: bool,
    pub next: LineCursor,
}

/// Aggregate vertical and inline dimensions of a walked paragraph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextBlockMetrics {
    pub line_count: usize,
    pub height: LayoutUnit,
    pub max_line_width: LayoutUnit,
}

/// Statically distinguishes authoritative exact walks from shaper-free
/// non-authoritative estimates (`P13`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkOutcome<T> {
    Exact(T),
    Estimated(T),
}

impl<T> WalkOutcome<T> {
    #[inline(always)]
    pub fn is_exact(&self) -> bool {
        matches!(self, Self::Exact(_))
    }

    #[inline(always)]
    pub fn into_inner(self) -> T {
        match self {
            Self::Exact(v) | Self::Estimated(v) => v,
        }
    }
}

/// Returned by `PreparedCore::tight_width_exact` when no shaper was provided
/// and a probed line cannot be proven exact from cached prefix advances (`P13`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TightWidthNeedsShaper;

struct ScanSummary {
    last_idx: usize,
    last_used: f64,
    choice_count: usize,
    has_earlier: bool,
    wrap_newline: bool,
}

/// Zero-alloc single-pass candidate scan sharing `Measure::through` and
/// `classify_candidate` with `LineJob::candidate` (`P11`).
fn scan_summary(p: PreparedRef<'_>, start: usize, origin: f64, width: f64) -> ScanSummary {
    let byte = p.flow.byte(start);
    let mut next = p.next_filtered_break(p.breaks.partition_point(|b| b.byte() <= byte), p.filter);
    let leading = p.leading(start);
    let mut measure = Measure::new(p, start, origin);
    let mut budget = Budget::new(u32::MAX);
    let mut first_reg = None;
    let mut last_reg = None;
    let mut reg_count = 0usize;
    let mut last_reg_used = 0.0f64;
    let mut first_emg = None;
    let mut last_emg = None;
    let mut emg_count = 0usize;
    let mut last_emg_used = 0.0f64;
    let wrap_newline = loop {
        let raw_b = p.breaks[next];
        let Some(b) = p.filter_break(raw_b, p.filter) else {
            next += 1;
            continue;
        };
        let end = p.flow.index(b.byte());
        let i = next;
        if (end <= leading && matches!(b.kind, BreakKind::Emergency | BreakKind::Soft))
            || !p.allowed_with(&b, p.settings.joining)
        {
            next += 1;
            continue;
        }
        let soft = matches!(b.kind, BreakKind::Soft | BreakKind::Emergency);
        let used = measure
            .through(p, end, soft, &mut budget)
            .expect("unlimited budget");
        next += 1;
        let mut fits_line = fits(used, width);
        if fits_line && soft {
            fits_line = !closing_edge_overflows_before_atomic(p, end, used, width + FIT_ALLOWANCE);
        }
        let has_any = reg_count > 0 || emg_count > 0;
        match classify_candidate(p, start, end, b, used, width, has_any, fits_line) {
            CandidateAction::Stop => break false,
            CandidateAction::Skip => continue,
            CandidateAction::Push {
                emergency,
                stop,
                wrap_newline,
            } => {
                if emergency {
                    first_emg.get_or_insert(i);
                    last_emg = Some(i);
                    emg_count += 1;
                    last_emg_used = used;
                } else {
                    first_reg.get_or_insert(i);
                    last_reg = Some(i);
                    reg_count += 1;
                    last_reg_used = used;
                }
                if stop {
                    break wrap_newline;
                }
            }
        }
    };
    if let Some(last_idx) = last_reg {
        let has_earlier = first_emg.is_some_and(|e| e < first_reg.unwrap());
        ScanSummary {
            last_idx,
            last_used: last_reg_used,
            choice_count: reg_count,
            has_earlier,
            wrap_newline,
        }
    } else {
        ScanSummary {
            last_idx: last_emg.expect("at least one break candidate"),
            last_used: last_emg_used,
            choice_count: emg_count,
            has_earlier: false,
            wrap_newline,
        }
    }
}

fn line_to_range(flow: &Flow, line: &Line) -> LineRange {
    let start = flow.index(line.bytes.start);
    let end = flow.index(line.bytes.end);
    LineRange {
        cells: (start, end),
        bytes: (line.bytes.start, line.bytes.end),
        source: (line.source.start, line.source.end),
        used: line.used,
        height: line.height,
        baseline: line.baseline,
        forced: line.forced,
        next: LineCursor { cell: end },
    }
}

impl PreparedCore {
    fn query_settings(&self, offer: LineOffer) -> Settings {
        Settings {
            width: offer.width,
            indent: offer.indent,
            tab_size: self.tab_size,
            direction: self.direction,
            joining: self.joining,
            vertical_calc: self.vertical_calc(),
            #[cfg(debug_assertions)]
            omitted: None,
        }
    }

    /// Walks one exact line starting at `cursor` using the single authoritative
    /// break-selection core (`P11`).
    ///
    /// Fires the zero-allocation, zero-shaper fast path strictly on the proven
    /// Wave 9 simple-LTR cached subset (`paint/fast.rs`); all other lines run
    /// `LineJob`'s exact `PaintJob` / `Attempt::Probe` refit without double
    /// shaping.
    pub fn next_line_exact(
        &self,
        cursor: &mut LineCursor,
        offer: LineOffer,
        shaper: &mut dyn Shaper,
    ) -> Option<LineRange> {
        let start = cursor.cell;
        if start >= self.flow.cells.len() {
            return None;
        }
        let settings = self.query_settings(offer);
        let p = PreparedRef {
            core: self,
            settings: &settings,
            filter: offer.filter,
        };
        let indent = if start == 0 {
            offer.indent.to_f64()
        } else {
            0.
        };
        let width = offer.width.to_f64() - indent;
        let summary = scan_summary(p, start, indent, width);
        let mut b = self
            .filter_break(self.breaks[summary.last_idx], offer.filter)
            .unwrap();
        if summary.wrap_newline {
            b = BreakPoint::new(
                self.flow.byte(self.flow.index(b.byte()) - 1),
                BreakKind::Soft,
            );
        }
        if let Some((range, used)) =
            paint::fast::simple_ltr_line_range(p, start, b, indent, width, shaper.capabilities())
        {
            if fits(used, width) || (summary.choice_count == 1 && !summary.has_earlier) {
                *cursor = range.next;
                return Some(range);
            }
        }
        // Outside the simple-LTR cached subset (or refit triggered): run the
        // exact `LineJob` core (`Attempt::Probe` + `best_line` reuse).
        let mut job = LineJob {
            start,
            continuation: start > 0,
            synchronous: true,
            ..LineJob::default()
        };
        let line = loop {
            match job.next_ref(p, shaper, None, &mut Budget::new(u32::MAX)) {
                Poll::Ready(Some(line)) => break line,
                Poll::Ready(None) => return None,
                Poll::Pending => continue,
            }
        };
        let range = line_to_range(&self.flow, &line);
        *cursor = range.next;
        Some(range)
    }

    /// Walks one line without a `Shaper`. Returns `WalkOutcome::Exact` strictly
    /// when the line is proven exact under the Wave 9 simple-LTR cached subset
    /// (`self.shaper_caps`); otherwise returns `WalkOutcome::Estimated` (`P13`).
    pub fn next_line_fast(
        &self,
        cursor: &mut LineCursor,
        offer: LineOffer,
    ) -> Option<WalkOutcome<LineRange>> {
        let start = cursor.cell;
        if start >= self.flow.cells.len() {
            return None;
        }
        let settings = self.query_settings(offer);
        let p = PreparedRef {
            core: self,
            settings: &settings,
            filter: offer.filter,
        };
        let indent = if start == 0 {
            offer.indent.to_f64()
        } else {
            0.
        };
        let width = offer.width.to_f64() - indent;
        let summary = scan_summary(p, start, indent, width);
        let mut b = self
            .filter_break(self.breaks[summary.last_idx], offer.filter)
            .unwrap();
        if summary.wrap_newline {
            b = BreakPoint::new(
                self.flow.byte(self.flow.index(b.byte()) - 1),
                BreakKind::Soft,
            );
        }
        if let Some((range, used)) =
            paint::fast::simple_ltr_line_range(p, start, b, indent, width, self.shaper_caps)
        {
            if fits(used, width) || (summary.choice_count == 1 && !summary.has_earlier) {
                *cursor = range.next;
                return Some(WalkOutcome::Exact(range));
            }
        }
        let end = self.flow.index(b.byte());
        let mut typed = unit(summary.last_used, Rounding::Ceil);
        if fits(summary.last_used, width) {
            typed = typed.min(unit(width.max(0.), Rounding::Trunc));
        }
        let root = paint::extents(self.strut, &self.styles[0]);
        let range = LineRange {
            cells: (start, end),
            bytes: (self.flow.byte(start), b.byte()),
            source: (self.flow.source_start(start), self.flow.source_end(end - 1)),
            used: typed,
            height: unit(root.above + root.below, Rounding::Ceil),
            baseline: unit(root.above, Rounding::Trunc),
            forced: b.kind == BreakKind::Forced,
            next: LineCursor { cell: end },
        };
        *cursor = range.next;
        Some(WalkOutcome::Estimated(range))
    }

    /// Walks all lines of the paragraph at `offer`, invoking `on_line` for each
    /// line and returning aggregate block metrics.
    ///
    /// With `shaper = Some(_)`, always returns `WalkOutcome::Exact`.
    /// With `shaper = None`, returns `WalkOutcome::Exact` iff every line was
    /// proven exact without shaping, and `WalkOutcome::Estimated` otherwise.
    pub fn walk_line_ranges(
        &self,
        offer: LineOffer,
        mut shaper: Option<&mut (dyn Shaper + '_)>,
        mut on_line: impl FnMut(LineRange),
    ) -> WalkOutcome<TextBlockMetrics> {
        let mut cursor = LineCursor::default();
        let mut metrics = TextBlockMetrics::default();
        let mut all_exact = true;
        loop {
            let next = match shaper.as_mut() {
                Some(sh) => self
                    .next_line_exact(&mut cursor, offer, &mut **sh)
                    .map(WalkOutcome::Exact),
                None => self.next_line_fast(&mut cursor, offer),
            };
            let Some(outcome) = next else {
                break;
            };
            let range = match outcome {
                WalkOutcome::Exact(r) => r,
                WalkOutcome::Estimated(r) => {
                    all_exact = false;
                    r
                }
            };
            metrics.line_count += 1;
            metrics.height = metrics.height.add(range.height);
            metrics.max_line_width = metrics.max_line_width.max(range.used);
            on_line(range);
        }
        if all_exact {
            WalkOutcome::Exact(metrics)
        } else {
            WalkOutcome::Estimated(metrics)
        }
    }

    /// Measures total line count, block height, and widest line width at `offer`.
    #[inline]
    pub fn measure_block(
        &self,
        offer: LineOffer,
        shaper: Option<&mut (dyn Shaper + '_)>,
    ) -> WalkOutcome<TextBlockMetrics> {
        self.walk_line_ranges(offer, shaper, |_| {})
    }

    fn probe_exact(
        &self,
        w: LayoutUnit,
        shaper: Option<&mut (dyn Shaper + '_)>,
    ) -> Result<TextBlockMetrics, TightWidthNeedsShaper> {
        match self.measure_block(LineOffer::width(w), shaper) {
            WalkOutcome::Exact(m) => Ok(m),
            WalkOutcome::Estimated(_) => Err(TightWidthNeedsShaper),
        }
    }

    /// Exact shrink-wrap width solver (`LLP 1186.004` D4): finds the minimum
    /// width `w <= max_width` (to within `precision`) that preserves the line
    /// count at `max_width` without introducing overflow.
    ///
    /// Returns `Err(TightWidthNeedsShaper)` when `shaper` is `None` and any
    /// probed width cannot be proven exact from cached prefix advances (`P13`).
    pub fn tight_width_exact(
        &self,
        max_width: LayoutUnit,
        precision: LayoutUnit,
        mut shaper: Option<&mut (dyn Shaper + '_)>,
    ) -> Result<LayoutUnit, TightWidthNeedsShaper> {
        if self.flow.cells.is_empty() {
            return Ok(LayoutUnit::ZERO);
        }
        let precision = precision.max(LayoutUnit::from_raw(1));
        let max_width = max_width.max(LayoutUnit::ZERO);
        let base = self.probe_exact(max_width, shaper.as_mut().map(|s| &mut **s))?;
        let no_base_overflow = base.max_line_width <= max_width;
        let accepts = |w: LayoutUnit, m: TextBlockMetrics| -> bool {
            if no_base_overflow {
                m.line_count <= base.line_count && m.max_line_width <= w
            } else {
                m.line_count <= base.line_count && m.max_line_width <= base.max_line_width
            }
        };
        if base.line_count <= 1 {
            if !no_base_overflow {
                return Ok(max_width);
            }
            let cand = base.max_line_width;
            let mut hi = if cand == max_width
                || accepts(
                    cand,
                    self.probe_exact(cand, shaper.as_mut().map(|s| &mut **s))?,
                ) {
                cand
            } else {
                max_width
            };
            // Account for `FIT_ALLOWANCE` when `precision` is sub-pixel: probe
            // one pixel below `hi` so `hi - precision` is guaranteed to wrap or
            // overflow under the authoritative breaker.
            let mut lo = LayoutUnit::from_raw(hi.raw().saturating_sub(LayoutUnit::SCALE));
            if accepts(lo, self.probe_exact(lo, shaper.as_mut().map(|s| &mut **s))?) {
                lo = LayoutUnit::ZERO;
                if accepts(lo, self.probe_exact(lo, shaper.as_mut().map(|s| &mut **s))?) {
                    return Ok(lo);
                }
            }
            while hi.raw() - lo.raw() > precision.raw() {
                let mid = LayoutUnit::from_raw(lo.raw() + (hi.raw() - lo.raw()) / 2);
                if accepts(
                    mid,
                    self.probe_exact(mid, shaper.as_mut().map(|s| &mut **s))?,
                ) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            return Ok(hi);
        }
        let cand_hi = base.max_line_width.min(max_width);
        let mut hi = if cand_hi < max_width
            && accepts(
                cand_hi,
                self.probe_exact(cand_hi, shaper.as_mut().map(|s| &mut **s))?,
            ) {
            cand_hi
        } else {
            max_width
        };
        let mut lo = LayoutUnit::ZERO;
        if accepts(lo, self.probe_exact(lo, shaper.as_mut().map(|s| &mut **s))?) {
            return Ok(lo);
        }
        while hi.raw() - lo.raw() > precision.raw() {
            let mid = LayoutUnit::from_raw(lo.raw() + (hi.raw() - lo.raw()) / 2);
            if accepts(
                mid,
                self.probe_exact(mid, shaper.as_mut().map(|s| &mut **s))?,
            ) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        Ok(hi)
    }
}
