//! A text, field or native button as the solvers' measured leaf: the host is asked
//! through the session's text source, and each answer is kept until the leaf is replaced.
use super::DriverText;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use exact_core::{
    layout_seam::{
        font_size, native_button_size, FontSize, LayoutDriver, LayoutKind, MeasureFont,
        Measurement, OwnedTextRun, TextSource,
    },
    style_ir::{ComputedStyle, TypographyRows},
    CoreFault, SlotId,
};
use exact_layout::*;

pub(crate) struct CoreLeaf {
    kind: LayoutKind,
    text: DriverText,
    reservation: Option<Rc<str>>,
    font: FontSize,
    natural: Option<(f32, f32)>,
    measurer: Rc<RefCell<TextSource>>,
    asked: Rc<Cell<u64>>,
    at_width: Cell<Option<(i32, Measurement)>>,
    intrinsic: Cell<Option<(Measurement, Measurement)>>,
    /// The first line's baseline from the content top as the host last measured it,
    /// which the box's own baseline (held inside its height) does not state.
    pub(crate) first_line: Rc<Cell<i32>>,
}

impl CoreLeaf {
    #[cfg(test)]
    pub(crate) fn new(
        kind: LayoutKind,
        text: DriverText,
        font: FontSize,
        measurer: Rc<RefCell<TextSource>>,
        asked: Rc<Cell<u64>>,
    ) -> Self {
        Self::with_natural(kind, text, None, font, None, measurer, asked)
    }

    pub(crate) fn with_natural(
        kind: LayoutKind,
        text: DriverText,
        reservation: Option<Rc<str>>,
        font: FontSize,
        natural: Option<(f32, f32)>,
        measurer: Rc<RefCell<TextSource>>,
        asked: Rc<Cell<u64>>,
    ) -> Self {
        Self {
            kind,
            text,
            reservation,
            font,
            natural,
            measurer,
            asked,
            at_width: Cell::new(None),
            intrinsic: Cell::new(None),
            first_line: Rc::default(),
        }
    }

    fn reservation_bounds(
        &self,
        measurer: &TextSource,
        font: MeasureFont<'_>,
    ) -> Result<Option<(i32, i32)>, LeafFailure> {
        let Some(res) = self.reservation.as_deref() else {
            return Ok(None);
        };
        let mut max_w = 0i32;
        let mut max_h = 0i32;
        for line in res.lines() {
            let (mut cand, pts) = measurer
                .unwrapped(line, font, i32::MAX)
                .map_err(|_| LeafFailure::InvalidReply)?;
            if let Some(p) = pts {
                if p[0] >= 0. {
                    if let Ok(u) = LayoutUnit::from_f64(f64::from(p[0]), Rounding::Ceil) {
                        cand.width = cand.width.max(u.raw());
                    }
                }
            }
            if cand.width < 0 || cand.height < 0 {
                return Err(LeafFailure::InvalidReply);
            }
            max_w = max_w.max(cand.width);
            max_h = max_h.max(cand.height);
        }
        Ok(Some((max_w, max_h)))
    }

    fn measure_with(
        &self,
        known: [Option<LayoutUnit>; 2],
        typography: Option<&TypographyRows>,
        runs: Option<&[OwnedTextRun]>,
    ) -> Result<LeafMetrics, LeafFailure> {
        let font = MeasureFont {
            size: self.font,
            typography,
            runs,
        };
        let u = LayoutUnit::from_raw;
        match self.kind {
            LayoutKind::Button => {
                let [w, h] = native_button_size();
                let mut m =
                    LeafMetrics::fixed([known[0].unwrap_or(u(w)), known[1].unwrap_or(u(h))]);
                m.baseline = Some(u(h).min(m.size[1]));
                m.contributions[0] = MinMaxSizes {
                    min_content: u(w),
                    max_content: u(w),
                };
                m.contributions[1] = MinMaxSizes {
                    min_content: u(h),
                    max_content: u(h),
                };
                return Ok(m);
            }
            LayoutKind::Progress => {
                // Indeterminate progress indicator: 20 × 20 points in every column.
                let [w, h] = [20 * 64, 20 * 64];
                let mut m =
                    LeafMetrics::fixed([known[0].unwrap_or(u(w)), known[1].unwrap_or(u(h))]);
                m.baseline = Some(u(h).min(m.size[1]));
                m.contributions[0] = MinMaxSizes {
                    min_content: u(w),
                    max_content: u(w),
                };
                m.contributions[1] = MinMaxSizes {
                    min_content: u(h),
                    max_content: u(h),
                };
                return Ok(m);
            }
            LayoutKind::ProgressBar => {
                // Determinate progress bar: 10em × 1em of the node's own font size.
                let h = self.font.units.max(0);
                let w = h.saturating_mul(10);
                let mut m =
                    LeafMetrics::fixed([known[0].unwrap_or(u(w)), known[1].unwrap_or(u(h))]);
                m.baseline = Some(u(h).min(m.size[1]));
                m.contributions[0] = MinMaxSizes {
                    min_content: u(w),
                    max_content: u(w),
                };
                m.contributions[1] = MinMaxSizes {
                    min_content: u(h),
                    max_content: u(h),
                };
                return Ok(m);
            }
            LayoutKind::Svg | LayoutKind::WebView => {
                let iw = u(300 * 64);
                let ih = u(150 * 64);
                let mut m = LeafMetrics::fixed([known[0].unwrap_or(iw), known[1].unwrap_or(ih)]);
                m.has_natural_size = false;
                m.contributions[0] = MinMaxSizes {
                    min_content: LayoutUnit::ZERO,
                    max_content: iw,
                };
                m.contributions[1] = MinMaxSizes {
                    min_content: ih,
                    max_content: ih,
                };
                m.ratio = self.natural.map(|(w, h)| f64::from(w) / f64::from(h));
                return Ok(m);
            }
            LayoutKind::Image => {
                let Some((w, h)) = self.natural else {
                    let mut m = LeafMetrics::fixed([
                        known[0].unwrap_or(LayoutUnit::ZERO),
                        known[1].unwrap_or(LayoutUnit::ZERO),
                    ]);
                    m.has_natural_size = false;
                    m.contributions = [MinMaxSizes {
                        min_content: LayoutUnit::ZERO,
                        max_content: LayoutUnit::ZERO,
                    }; 2];
                    return Ok(m);
                };
                let iw = LayoutUnit::saturating_from_f64(f64::from(w), Rounding::NearestAway)
                    .map_err(|_| LeafFailure::InvalidReply)?;
                let ih = LayoutUnit::saturating_from_f64(f64::from(h), Rounding::NearestAway)
                    .map_err(|_| LeafFailure::InvalidReply)?;
                let mut m = LeafMetrics::fixed([iw, ih]);
                m.ratio = Some(f64::from(w) / f64::from(h));
                return m.measure(known);
            }
            LayoutKind::AbsentText if runs.is_none() => {
                let measurer = self.measurer.borrow();
                if measurer.point_geometry() {
                    let mut m = LeafMetrics::fixed([
                        known[0].unwrap_or(LayoutUnit::ZERO),
                        known[1].unwrap_or(LayoutUnit::ZERO),
                    ]);
                    m.baseline = Some(LayoutUnit::ZERO);
                    m.contributions[0] = MinMaxSizes {
                        min_content: LayoutUnit::ZERO,
                        max_content: LayoutUnit::ZERO,
                    };
                    m.contributions[1] = MinMaxSizes {
                        min_content: LayoutUnit::ZERO,
                        max_content: LayoutUnit::ZERO,
                    };
                    return Ok(m);
                }
            }
            LayoutKind::Field | LayoutKind::TextArea => {
                // The sample is measured at the width offered, and its answer kept
                // under that width: unoffered in the intrinsic slot, offered in the other.
                let multiline = self.kind == LayoutKind::TextArea;
                let w = known[0].map_or(i32::MAX, LayoutUnit::raw);
                let kept = match known[0] {
                    None => self.intrinsic.get().map(|(m, _)| m),
                    Some(_) => self
                        .at_width
                        .get()
                        .filter(|(at, _)| *at == w)
                        .map(|(_, m)| m),
                };
                let nat = if let Some(m) = kept {
                    m
                } else {
                    self.asked.set(self.asked.get() + 1);
                    let measurer = self.measurer.borrow();
                    let m = measurer
                        .field_receipt(multiline, font, w)
                        .map_err(|_| LeafFailure::InvalidReply)?
                        .0;
                    if m.width < 0 || m.height < 0 || m.baseline < 0 || m.baseline > m.height {
                        return Err(LeafFailure::InvalidReply);
                    }
                    match known[0] {
                        None => self.intrinsic.set(Some((m, m))),
                        Some(_) => self.at_width.set(Some((w, m))),
                    }
                    m
                };
                let size = [
                    known[0].unwrap_or(u(nat.width)),
                    known[1].unwrap_or(u(nat.height)),
                ];
                let mut out = LeafMetrics::fixed(size);
                out.baseline = Some(u(nat.baseline).min(size[1]));
                self.first_line.set(nat.baseline);
                out.contributions[0] = MinMaxSizes {
                    min_content: u(nat.width),
                    max_content: u(nat.width),
                };
                out.contributions[1] = MinMaxSizes {
                    min_content: u(nat.height),
                    max_content: u(nat.height),
                };
                return Ok(out);
            }
            _ => {}
        }

        // Plain Text (or hostless AbsentText): fast path when inline width is already known.
        if let Some(w) = known[0] {
            let m = if let Some((_, cached)) = self.at_width.get().filter(|(cw, _)| *cw == w.raw())
            {
                cached
            } else {
                self.asked.set(self.asked.get() + 1);
                let measurer = self.measurer.borrow();
                // A line within one layout unit of its offer fits (LLP 1186, the
                // solvers' `exact_layout_unit::fits`): the host is asked at the offer
                // and that allowance, and the box keeps the offered width.
                // The hostless grid answers from the text's retained summary.
                let offer = w.raw().saturating_add(1);
                let mut m = if runs.is_none() {
                    self.text
                        .measure(&measurer, font, offer)
                        .unwrap_or_else(|| measurer.receipt(&self.text, font, offer).map(|r| r.0))
                } else {
                    measurer.receipt(&self.text, font, offer).map(|r| r.0)
                }
                .map_err(|_| LeafFailure::InvalidReply)?;
                if let Some((_, res_h)) = self.reservation_bounds(&measurer, font)? {
                    m.height = m.height.max(res_h);
                }
                if m.width < 0 || m.height < 0 || m.baseline < 0 || m.baseline > m.height {
                    return Err(LeafFailure::InvalidReply);
                }
                self.at_width.set(Some((w.raw(), m)));
                m
            };
            let size = [w, known[1].unwrap_or(u(m.height))];
            let mut out = LeafMetrics::fixed(size);
            out.baseline = Some(u(m.baseline).min(size[1]));
            self.first_line.set(m.baseline);
            out.contributions[0] = MinMaxSizes {
                min_content: w,
                max_content: w,
            };
            out.contributions[1] = MinMaxSizes {
                min_content: u(m.height),
                max_content: u(m.height),
            };
            return Ok(out);
        }

        // Unconstrained / intrinsic query: measure unwrapped + min_content once and cache.
        let (nat, min) = if let Some(pair) = self.intrinsic.get() {
            pair
        } else {
            self.asked.set(self.asked.get() + 2);
            let measurer = self.measurer.borrow();
            let summary = |width| {
                runs.is_none()
                    .then(|| self.text.measure(&measurer, font, width))
                    .flatten()
            };
            let (mut nat, pts) = summary(i32::MAX)
                .map(|r| r.map(|m| (m, None)))
                .unwrap_or_else(|| measurer.unwrapped(&self.text, font, i32::MAX))
                .map_err(|_| LeafFailure::InvalidReply)?;
            if let Some(p) = pts {
                // Ceil float unwrapped width onto the 1/64 px grid so a fit-content
                // container never offers a rounded-down width that forces an extra wrap.
                if p[0] >= 0. {
                    if let Ok(u) = LayoutUnit::from_f64(f64::from(p[0]), Rounding::Ceil) {
                        nat.width = nat.width.max(u.raw());
                    }
                }
            }
            let mut min = summary(0)
                .unwrap_or_else(|| measurer.min_content(&self.text, font))
                .map_err(|_| LeafFailure::InvalidReply)?;
            if let Some((res_w, res_h)) = self.reservation_bounds(&measurer, font)? {
                nat.width = nat.width.max(res_w);
                nat.height = nat.height.max(res_h);
                min.width = min.width.max(res_w);
                min.height = min.height.max(res_h);
            }
            if nat.width < 0
                || nat.height < 0
                || nat.baseline < 0
                || nat.baseline > nat.height
                || min.width < 0
                || min.height < 0
            {
                return Err(LeafFailure::InvalidReply);
            }
            self.intrinsic.set(Some((nat, min)));
            (nat, min)
        };
        let min_w = min.width.min(nat.width);
        let size = [u(nat.width), known[1].unwrap_or(u(nat.height))];
        let mut out = LeafMetrics::fixed(size);
        out.baseline = Some(u(nat.baseline).min(size[1]));
        self.first_line.set(nat.baseline);
        out.contributions[0] = MinMaxSizes {
            min_content: u(min_w),
            max_content: u(nat.width),
        };
        out.contributions[1] = MinMaxSizes {
            min_content: u(nat.height),
            max_content: u(nat.height),
        };
        Ok(out)
    }
}

impl MeasureLeaf for CoreLeaf {
    fn natural_block_is_final(&self) -> bool {
        !matches!(
            self.kind,
            LayoutKind::Image | LayoutKind::Svg | LayoutKind::WebView
        ) && !self.measurer.borrow().uses_custom_measurer()
    }

    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        self.measure_with(known, None, None)
    }
}

impl super::CoreLayoutDriver {
    pub(crate) fn keeps_line_lengths(&self, kind: LayoutKind) -> bool {
        !self.is_tier2_text(kind)
            && matches!(kind, LayoutKind::Text | LayoutKind::AbsentText)
            && self.measurer.borrow().uses_default_grid()
    }

    pub(crate) fn is_measured_leaf(kind: LayoutKind) -> bool {
        kind.is_text()
            || matches!(
                kind,
                LayoutKind::Button
                    | LayoutKind::Progress
                    | LayoutKind::ProgressBar
                    | LayoutKind::Image
                    | LayoutKind::Svg
                    | LayoutKind::WebView
            )
    }

    pub(crate) fn make_leaf(
        &self,
        id: SlotId,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &DriverText,
    ) -> (Rc<dyn MeasureLeaf>, Rc<Cell<i32>>) {
        let natural = self.intrinsic.get(&id).copied();
        let reservation = self.reservations.get(&id).cloned();
        let leaf = CoreLeaf::with_natural(
            kind,
            text.clone(),
            reservation,
            font_size(kind, style),
            natural,
            self.measurer.clone(),
            self.asked.clone(),
        );
        let first_line = leaf.first_line.clone();
        let leaf: Rc<dyn MeasureLeaf> = if let Some(runs) = self
            .text_runs
            .get(&id)
            .filter(|_| matches!(kind, LayoutKind::Text | LayoutKind::AbsentText))
        {
            let typography = self
                .typography
                .is_some()
                .then(|| style.measurement_typography())
                .flatten();
            Rc::new(MultiRunLeaf {
                base: leaf,
                typography,
                runs: runs.clone(),
            })
        } else {
            match self.typography {
                Some(attach) => attach(leaf, style),
                None => Rc::new(leaf),
            }
        };
        (leaf, first_line)
    }

    pub(crate) fn clear_text_runs(&mut self, id: SlotId) {
        if self.text_runs.contains_key(&id) {
            if self.txn_active && self.text_runs_before.is_none() {
                self.text_runs_before = Some(self.text_runs.clone());
            }
            self.text_runs.remove(&id);
        }
    }

    pub(crate) fn set_slot_text_runs(
        &mut self,
        id: SlotId,
        runs: Option<alloc::boxed::Box<[OwnedTextRun]>>,
    ) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.find(&super::slot_key(id)) else {
            return Ok(());
        };
        let kind = meta.kind;
        if !matches!(kind, LayoutKind::Text | LayoutKind::AbsentText) {
            return Err(CoreFault::TypeMismatch);
        }
        let next: Option<Rc<[OwnedTextRun]>> = match runs {
            Some(boxed) => {
                if boxed.is_empty() {
                    None
                } else {
                    for run in boxed.iter() {
                        if !run.size.is_finite()
                            || run.size <= 0.
                            || run.leading.is_some_and(|l| !l.is_finite() || l < 0.)
                            || !run.letter_spacing.is_finite()
                        {
                            return Err(CoreFault::MalformedStyle);
                        }
                    }
                    Some(Rc::from(boxed))
                }
            }
            None => None,
        };
        if self.text_runs.get(&id).map(|r| r.as_ref()) == next.as_deref() {
            return Ok(());
        }
        let rebuild = if !meta.is_caption {
            let key = meta.key.ok_or(CoreFault::StaleSlot)?;
            Some((key, meta.style.clone(), meta.text.clone()))
        } else {
            None
        };
        if self.txn_active && self.text_runs_before.is_none() {
            self.text_runs_before = Some(self.text_runs.clone());
        }
        match next {
            Some(runs) => {
                self.text_runs.insert(id, runs);
            }
            None => {
                self.text_runs.remove(&id);
            }
        }
        if let Some((key, style, text)) = rebuild {
            if self.is_tier2_text(kind) {
                self.sync_inline_text_runs(id, key, kind, &style, &text);
            } else {
                self.save_meta(id);
                let (leaf, cell) = self.make_leaf(id, kind, &style, &text);
                self.job.txn_set_leaf(key, Some(leaf));
                self.nodes
                    .find_mut(&super::slot_key(id))
                    .unwrap()
                    .first_line = Some(cell);
                self.releafed.push(id);
            }
        }
        Ok(())
    }

    pub(crate) fn clear_intrinsic(&mut self, id: SlotId) {
        if self.intrinsic.contains_key(&id) {
            if self.txn_active && self.intrinsic_before.is_none() {
                self.intrinsic_before = Some(self.intrinsic.clone());
            }
            self.intrinsic.remove(&id);
        }
    }

    pub(crate) fn clear_reservation(&mut self, id: SlotId) {
        if self.reservations.contains_key(&id) {
            if self.txn_active && self.reservations_before.is_none() {
                self.reservations_before = Some(self.reservations.clone());
            }
            self.reservations.remove(&id);
        }
    }

    pub(crate) fn set_leaf_reservation(
        &mut self,
        id: SlotId,
        reservation: Option<&str>,
    ) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.find(&super::slot_key(id)) else {
            return Ok(());
        };
        let kind = meta.kind;
        if !matches!(kind, LayoutKind::Text | LayoutKind::AbsentText) {
            return Ok(());
        }
        if self.reservations.get(&id).map(|s| s.as_ref()) == reservation {
            return Ok(());
        }
        let rebuild = if !meta.is_caption {
            let key = meta.key.ok_or(CoreFault::StaleSlot)?;
            Some((key, meta.style.clone(), meta.text.clone()))
        } else {
            None
        };
        if self.txn_active && self.reservations_before.is_none() {
            self.reservations_before = Some(self.reservations.clone());
        }
        match reservation {
            Some(text) => {
                self.reservations.insert(id, Rc::from(text));
            }
            None => {
                self.reservations.remove(&id);
            }
        }
        if let Some((key, style, text)) = rebuild {
            if !self.is_tier2_text(kind) {
                self.save_meta(id);
                let (leaf, cell) = self.make_leaf(id, kind, &style, &text);
                self.job.txn_set_leaf(key, Some(leaf));
                self.nodes
                    .find_mut(&super::slot_key(id))
                    .unwrap()
                    .first_line = Some(cell);
                self.releafed.push(id);
            }
        }
        Ok(())
    }

    pub(crate) fn set_image_intrinsic(
        &mut self,
        id: SlotId,
        size: Option<(f32, f32)>,
    ) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.find(&super::slot_key(id)) else {
            return Ok(());
        };
        let kind = meta.kind;
        if !matches!(kind, LayoutKind::Image | LayoutKind::Svg) {
            return Err(CoreFault::TypeMismatch);
        }
        if let Some((w, h)) = size {
            if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
                return Err(CoreFault::MalformedStyle);
            }
        }
        if self.intrinsic.get(&id).copied() == size {
            return Ok(());
        }
        let rebuild = if !meta.is_caption {
            let key = meta.key.ok_or(CoreFault::StaleSlot)?;
            Some((key, meta.style.clone(), meta.text.clone()))
        } else {
            None
        };
        if self.txn_active && self.intrinsic_before.is_none() {
            self.intrinsic_before = Some(self.intrinsic.clone());
        }
        match size {
            Some(pair) => {
                self.intrinsic.insert(id, pair);
            }
            None => {
                self.intrinsic.remove(&id);
            }
        }
        if let Some((key, style, text)) = rebuild {
            if self.is_tier2_text(kind) {
                self.sync_inline_text_runs(id, key, kind, &style, &text);
            } else {
                self.save_meta(id);
                let (leaf, cell) = self.make_leaf(id, kind, &style, &text);
                self.job.txn_set_leaf(key, Some(leaf));
                self.nodes
                    .find_mut(&super::slot_key(id))
                    .unwrap()
                    .first_line = Some(cell);
                self.releafed.push(id);
            }
        }
        Ok(())
    }
}

pub(crate) type Typography = fn(CoreLeaf, &ComputedStyle) -> Rc<dyn MeasureLeaf>;

pub(crate) fn enable_typography(driver: &mut super::CoreLayoutDriver) {
    driver.typography = Some(|base, style| match style.measurement_typography() {
        Some(typography) => Rc::new(TypographicLeaf { base, typography }),
        None => Rc::new(base),
    });
}

/// Select the extended measurement payload for a product with typography declarations.
pub fn with_typography(driver: Box<dyn LayoutDriver>) -> Result<Box<dyn LayoutDriver>, String> {
    let mut driver = (driver as Box<dyn core::any::Any>)
        .downcast::<super::CoreLayoutDriver>()
        .map_err(|_| "typography requires the core layout driver")?;
    enable_typography(&mut driver);
    Ok(driver)
}

struct TypographicLeaf {
    base: CoreLeaf,
    typography: TypographyRows,
}

/// The leaf a node with these measurement typography rows is given.
#[cfg(test)]
pub(crate) fn styled(base: CoreLeaf, typography: TypographyRows) -> Rc<dyn MeasureLeaf> {
    Rc::new(TypographicLeaf { base, typography })
}

impl MeasureLeaf for TypographicLeaf {
    fn natural_block_is_final(&self) -> bool {
        self.base.natural_block_is_final()
    }

    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        self.base.measure_with(known, Some(&self.typography), None)
    }
}

struct MultiRunLeaf {
    base: CoreLeaf,
    typography: Option<TypographyRows>,
    runs: Rc<[OwnedTextRun]>,
}

impl MeasureLeaf for MultiRunLeaf {
    fn natural_block_is_final(&self) -> bool {
        self.base.natural_block_is_final()
    }

    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        self.base
            .measure_with(known, self.typography.as_ref(), Some(&self.runs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_core::{
        layout_seam::{Constraints, SessionInputs, TextRequest},
        style_ir::{StyleOperand, StylePropId, StyleValue},
    };

    #[test]
    fn plain_text_leaf_attaches_only_measurement_typography() {
        assert_eq!(std::mem::size_of::<FontSize>(), 24);
        assert!(std::mem::size_of::<CoreLeaf>() < std::mem::size_of::<TypographicLeaf>());
        let measure = |declaration| {
            let seen = Rc::new(RefCell::new(Vec::new()));
            let captured = seen.clone();
            let measure = Rc::new(move |r: &TextRequest<'_>| {
                captured.borrow_mut().push(r.typography);
                [10., 20., 15.]
            });
            let mut session = SessionInputs {
                measure: Some(measure),
                ..SessionInputs::from(1)
            }
            .session();
            session.set_layout_driver(Some(
                with_typography(crate::driver_block_without_inline()).unwrap(),
            ));
            session
                .turn(|turn| {
                    let id = turn.layout_node(
                        "text",
                        None,
                        LayoutKind::Text,
                        Constraints::new(100 * 64, 100 * 64),
                        Default::default(),
                    )?;
                    if let Some((property, value)) = declaration {
                        turn.set_style_value(id, property, Some(StyleOperand::Value(value)))?;
                    }
                    Ok(())
                })
                .unwrap();
            let requests = seen.borrow();
            assert!(!requests.is_empty());
            assert!(requests.iter().all(|r| *r == requests[0]));
            requests[0]
        };
        let plain = measure(None);
        assert_eq!(plain, TypographyRows::default());
        let decorated = measure(Some((StylePropId::TEXT_DECORATION, StyleValue::Keyword(1))));
        assert_eq!(plain, decorated);
        let spaced = measure(Some((
            StylePropId::LETTER_SPACING,
            StyleValue::Factor(2.0f32.to_bits()),
        )));
        assert_eq!(
            spaced,
            TypographyRows {
                spacing: 2.0f32.to_bits(),
                ..plain
            }
        );
    }

    #[test]
    fn multi_run_tier1_leaf_measures_distinct_runs_and_rolls_back() {
        use exact_core::style_ir::TextFace;
        let seen: Rc<RefCell<Vec<Vec<(String, f32, u16, f32)>>>> = Rc::new(RefCell::new(vec![]));
        let cap = seen.clone();
        let measure = Rc::new(move |r: &TextRequest<'_>| {
            if r.runs.is_empty() {
                cap.borrow_mut().push(vec![(
                    r.text.to_string(),
                    r.size,
                    r.weight,
                    f32::from_bits(r.typography.spacing),
                )]);
                [r.text.len() as f32 * r.size * 0.5, r.size * 1.2, r.size]
            } else {
                let mut rows = Vec::with_capacity(r.runs.len());
                let mut w = 0.0f32;
                let mut max_s = 0.0f32;
                for run in r.runs {
                    rows.push((
                        run.text.to_string(),
                        run.size,
                        run.weight,
                        run.letter_spacing,
                    ));
                    w += run.text.len() as f32 * (run.size * 0.5 + run.letter_spacing);
                    max_s = max_s.max(run.size);
                }
                cap.borrow_mut().push(rows);
                [w, max_s * 1.2, max_s]
            }
        });
        let mut session = SessionInputs {
            measure: Some(measure),
            ..SessionInputs::from(1)
        }
        .session();
        session.set_layout_driver(Some(
            with_typography(crate::driver_block_without_inline()).unwrap(),
        ));
        let mut text_id = SlotId::initial(0);
        session
            .turn(|turn| {
                text_id = turn.layout_node(
                    "Hello bold link",
                    None,
                    LayoutKind::Text,
                    Constraints::new(400 * 64, 400 * 64),
                    Default::default(),
                )?;
                Ok(())
            })
            .unwrap();
        let plain_out = session.layout_output(text_id).unwrap();
        seen.borrow_mut().clear();

        let runs = vec![
            OwnedTextRun {
                text: "Hello ".into(),
                size: 16.,
                weight: 400,
                face: TextFace::default(),
                leading: None,
                letter_spacing: 0.,
                ..Default::default()
            },
            OwnedTextRun {
                text: "bold ".into(),
                size: 24.,
                weight: 700,
                face: TextFace::default(),
                leading: None,
                letter_spacing: 1.5,
                ..Default::default()
            },
            OwnedTextRun {
                text: "link".into(),
                size: 16.,
                weight: 500,
                face: TextFace::default(),
                leading: None,
                letter_spacing: 0.,
                ..Default::default()
            },
        ];
        session
            .turn(|turn| turn.set_text_runs(text_id, Some(runs.clone().into_boxed_slice())))
            .unwrap();
        let multi_out = session.layout_output(text_id).unwrap();
        assert!(multi_out.rect.height > plain_out.rect.height);
        let calls = seen.borrow().clone();
        assert!(!calls.is_empty());
        assert_eq!(calls.last().unwrap().len(), 3);
        assert_eq!(calls.last().unwrap()[1].1, 24.);
        assert_eq!(calls.last().unwrap()[1].2, 700);
        assert_eq!(calls.last().unwrap()[1].3, 1.5);

        // Seeded refusal: invalid run size fails loudly and rolls back cleanly to prior runs.
        let bad_runs = vec![OwnedTextRun {
            text: "bad".into(),
            size: 0.,
            weight: 400,
            face: TextFace::default(),
            leading: None,
            letter_spacing: 0.,
            ..Default::default()
        }];
        let err = session.turn(|turn| {
            turn.set_text_runs(text_id, None)?;
            turn.set_text_runs(text_id, Some(bad_runs.into_boxed_slice()))
        });
        assert_eq!(
            err,
            Err(exact_core::CoreVerdict::Refused(
                exact_core::RefusalCause::Fault(CoreFault::MalformedStyle)
            ))
        );
        assert_eq!(session.layout_output(text_id).unwrap(), multi_out);

        // Clearing runs returns to exact single-run geometry.
        session
            .turn(|turn| turn.set_text_runs(text_id, None))
            .unwrap();
        assert_eq!(session.layout_output(text_id).unwrap(), plain_out);
    }
}
