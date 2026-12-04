//! A text, field or native button as the solvers' measured leaf: the host is asked
//! through the session's text source, and each answer is kept until the leaf is replaced.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::rc::Rc;
use core::{
    cell::{Cell, RefCell},
    task::Poll,
};
use exact_core::layout_seam::{
    native_button_size, FontSize, LayoutKind, Measurement, MonospaceScan, TextSource,
};
use exact_layout::*;

pub(crate) struct CoreLeaf {
    kind: LayoutKind,
    text: Rc<str>,
    font: FontSize,
    measurer: Rc<RefCell<TextSource>>,
    asked: Rc<Cell<u64>>,
    at_width: Cell<Option<(i32, Result<Measurement, LeafFailure>)>>,
    intrinsic: Cell<Option<Result<(Measurement, Measurement), LeafFailure>>>,
    scan: Cell<Option<(Option<i32>, MonospaceScan)>>,
    /// The first line's baseline from the content top as the host last measured it,
    /// which the box's own baseline (held inside its height) does not state.
    pub(crate) first_line: Rc<Cell<i32>>,
}

impl CoreLeaf {
    pub(crate) fn new(
        kind: LayoutKind,
        text: Rc<str>,
        font: FontSize,
        measurer: Rc<RefCell<TextSource>>,
        asked: Rc<Cell<u64>>,
    ) -> Self {
        Self {
            kind,
            text,
            font,
            measurer,
            asked,
            at_width: Cell::new(None),
            intrinsic: Cell::new(None),
            scan: Cell::new(None),
            first_line: Rc::default(),
        }
    }
}

impl MeasureLeaf for CoreLeaf {
    fn natural_block_is_final(&self) -> bool {
        true
    }
    fn prepare_measure(&self, known: [Option<LayoutUnit>; 2]) -> bool {
        if !matches!(self.kind, LayoutKind::Text | LayoutKind::AbsentText) {
            return true;
        }
        if !self.measurer.borrow().is_monospace() {
            return true;
        }
        let target = known[0].map(LayoutUnit::raw);
        match target {
            Some(w) if self.at_width.get().is_some_and(|(cw, _)| cw == w) => return true,
            None if self.intrinsic.get().is_some() => return true,
            _ => {}
        }
        let mut scan = match self.scan.get() {
            Some((cur, s)) if cur == target => s,
            _ => MonospaceScan::new(),
        };
        let offer = target.map(|w| w.saturating_add(1));
        match scan.step(&self.text, self.font.units, offer) {
            Poll::Pending => {
                self.scan.set(Some((target, scan)));
                false
            }
            Poll::Ready(res) => {
                self.scan.set(None);
                match target {
                    Some(w) => {
                        self.asked.set(self.asked.get() + 1);
                        let checked =
                            res.map_err(|_| LeafFailure::InvalidReply)
                                .and_then(|(m, _)| {
                                    if m.width < 0
                                        || m.height < 0
                                        || m.baseline < 0
                                        || m.baseline > m.height
                                    {
                                        Err(LeafFailure::InvalidReply)
                                    } else {
                                        Ok(m)
                                    }
                                });
                        self.at_width.set(Some((w, checked)));
                    }
                    None => {
                        self.asked.set(self.asked.get() + 2);
                        let checked =
                            res.map_err(|_| LeafFailure::InvalidReply)
                                .and_then(|(nat, min)| {
                                    let min = min.unwrap();
                                    if nat.width < 0
                                        || nat.height < 0
                                        || nat.baseline < 0
                                        || nat.baseline > nat.height
                                        || min.width < 0
                                        || min.height < 0
                                    {
                                        Err(LeafFailure::InvalidReply)
                                    } else {
                                        Ok((nat, min))
                                    }
                                });
                        self.intrinsic.set(Some(checked));
                    }
                }
                true
            }
        }
    }
    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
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
            LayoutKind::AbsentText => {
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
                    None => self.intrinsic.get().and_then(|r| r.ok()).map(|(m, _)| m),
                    Some(_) => self
                        .at_width
                        .get()
                        .filter(|(at, _)| *at == w)
                        .and_then(|(_, r)| r.ok()),
                };
                let nat = if let Some(m) = kept {
                    m
                } else {
                    self.asked.set(self.asked.get() + 1);
                    let measurer = self.measurer.borrow();
                    let m = measurer
                        .field_receipt(multiline, self.font, w)
                        .map_err(|_| LeafFailure::InvalidReply)?
                        .0;
                    if m.width < 0 || m.height < 0 || m.baseline < 0 || m.baseline > m.height {
                        return Err(LeafFailure::InvalidReply);
                    }
                    match known[0] {
                        None => self.intrinsic.set(Some(Ok((m, m)))),
                        Some(_) => self.at_width.set(Some((w, Ok(m)))),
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
                cached?
            } else {
                self.asked.set(self.asked.get() + 1);
                let measurer = self.measurer.borrow();
                // A line within one layout unit of its offer fits (LLP 1186, the
                // solvers' `exact_layout_unit::fits`): the host is asked at the offer
                // and that allowance, and the box keeps the offered width.
                let m = measurer
                    .receipt(&self.text, self.font, w.raw().saturating_add(1))
                    .map_err(|_| LeafFailure::InvalidReply)?
                    .0;
                if m.width < 0 || m.height < 0 || m.baseline < 0 || m.baseline > m.height {
                    return Err(LeafFailure::InvalidReply);
                }
                self.at_width.set(Some((w.raw(), Ok(m))));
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
            pair?
        } else {
            self.asked.set(self.asked.get() + 2);
            let measurer = self.measurer.borrow();
            let (mut nat, pts) = measurer
                .unwrapped(&self.text, self.font, i32::MAX)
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
            let min = measurer
                .min_content(&self.text, self.font)
                .map_err(|_| LeafFailure::InvalidReply)?;
            if nat.width < 0
                || nat.height < 0
                || nat.baseline < 0
                || nat.baseline > nat.height
                || min.width < 0
                || min.height < 0
            {
                return Err(LeafFailure::InvalidReply);
            }
            self.intrinsic.set(Some(Ok((nat, min))));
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
