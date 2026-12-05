//! A text, field or native button as the solvers' measured leaf: the host is asked
//! through the session's text source, and each answer is kept until the leaf is replaced.
use crate::prelude::*;
use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use exact_core::layout_seam::{native_button_size, FontSize, LayoutKind, Measurement, TextSource};
use exact_layout::*;

pub(crate) struct CoreLeaf {
    kind: LayoutKind,
    text: String,
    font: FontSize,
    measurer: Rc<RefCell<TextSource>>,
    asked: Rc<Cell<u64>>,
    at_width: Cell<Option<(i32, Measurement)>>,
    intrinsic: Cell<Option<(Measurement, Measurement)>>,
    /// The first line's baseline from the content top as the host last measured it,
    /// which the box's own baseline (held inside its height) does not state.
    pub(crate) first_line: Rc<Cell<i32>>,
}

impl CoreLeaf {
    pub(crate) fn new(
        kind: LayoutKind,
        text: String,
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
            first_line: Rc::default(),
        }
    }
}

impl MeasureLeaf for CoreLeaf {
    fn natural_block_is_final(&self) -> bool {
        true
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
            LayoutKind::Control => {
                // Standard intrinsic control mark (e.g. progress spinner 20x20 pt).
                let side = u(20 * 64);
                let size = [known[0].unwrap_or(side), known[1].unwrap_or(side)];
                let mut m = LeafMetrics::fixed(size);
                m.baseline = Some(size[1]);
                m.contributions[0] = MinMaxSizes {
                    min_content: side,
                    max_content: side,
                };
                m.contributions[1] = MinMaxSizes {
                    min_content: side,
                    max_content: side,
                };
                return Ok(m);
            }
            LayoutKind::Image => {
                // Replaced image leaf: honors definite/percentage/aspect-ratio sizes.
                let size = [
                    known[0].unwrap_or(LayoutUnit::ZERO),
                    known[1].unwrap_or(LayoutUnit::ZERO),
                ];
                let mut m = LeafMetrics::fixed(size);
                m.baseline = Some(size[1]);
                m.contributions[0] = MinMaxSizes {
                    min_content: LayoutUnit::ZERO,
                    max_content: size[0],
                };
                m.contributions[1] = MinMaxSizes {
                    min_content: LayoutUnit::ZERO,
                    max_content: size[1],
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
                        .field_receipt(multiline, self.font, w)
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
                let m = measurer
                    .receipt(&self.text, self.font, w.raw().saturating_add(1))
                    .map_err(|_| LeafFailure::InvalidReply)?
                    .0;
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
            let (mut nat, pts) = measurer
                .unwrapped(&self.text, self.font, i32::MAX)
                .map_err(|_| LeafFailure::InvalidReply)?;
            if let Some(p) = pts {
                // Ceil float unwrapped width onto the 1/64 px grid so a fit-content
                // container never offers a rounded-down width that forces an extra wrap.
                if p[0] >= 0. {
                    let scaled = f64::from(p[0]) * 64.;
                    if scaled < f64::from(i32::MAX) + 1. {
                        let trunc = scaled as i64 as f64;
                        let ceiled = if scaled > trunc { trunc + 1. } else { trunc };
                        if ceiled < f64::from(i32::MAX) + 1. {
                            nat.width = nat.width.max(ceiled as i32);
                        }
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
