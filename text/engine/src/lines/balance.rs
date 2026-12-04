//! Optional link boundary for balanced line selection (LLP 1186 E4).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::task::Poll;
use paint::PaintJob;

/// A pending measurement resumes the same pair of break opportunities.
pub trait BalanceSearch {
    fn poll(
        &mut self,
        budget: &mut Budget,
        measure: &mut dyn FnMut(usize, usize, &mut Budget) -> Poll<f64>,
    ) -> Poll<Vec<usize>>;
}
pub type BalanceSelector = fn(usize, &[usize], LayoutUnit, usize) -> Box<dyn BalanceSearch>;
#[derive(Clone, Copy)]
pub struct BalancePolicy {
    pub select: BalanceSelector,
    pub max_lines: usize,
}

#[derive(Default)]
pub struct BalancedLines {
    greedy_job: LineJob,
    greedy: Vec<Line>,
    breaks_read: usize,
    candidates: Vec<CssBreak>,
    forced: Vec<usize>,
    search: Option<Box<dyn BalanceSearch>>,
    paint: Option<PaintJob>,
    output: Option<alloc::vec::IntoIter<usize>>,
    chosen: Option<usize>,
    start: usize,
    block: LayoutUnit,
    fallback: Option<alloc::vec::IntoIter<Line>>,
}

impl BalancedLines {
    pub fn retire(&mut self, arena: &FragmentArena) {
        self.greedy_job.retire(arena);
        if let Some(paint) = &mut self.paint {
            paint.retire(arena);
        }
    }
    pub fn next(
        &mut self,
        p: &Prepared,
        shaper: &mut dyn Shaper,
        policy: BalancePolicy,
        budget: &mut Budget,
    ) -> Poll<Option<Line>> {
        if self.forced.is_empty() {
            while self.fallback.is_none() {
                match self.greedy_job.next(p, shaper, None, budget) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Some(line)) => {
                        self.greedy.push(line);
                        if self.greedy.len() > policy.max_lines {
                            self.fallback = Some(core::mem::take(&mut self.greedy).into_iter());
                        }
                    }
                    Poll::Ready(None) if self.greedy.len() < 2 => {
                        self.fallback = Some(core::mem::take(&mut self.greedy).into_iter());
                    }
                    Poll::Ready(None) => {
                        self.forced.push(0);
                        break;
                    }
                }
            }
            if let Some(lines) = &mut self.fallback {
                if let Some(line) = lines.next() {
                    return Poll::Ready(Some(line));
                }
                return self.greedy_job.next(p, shaper, None, budget);
            }
        }
        if self.output.is_none() {
            while self.breaks_read < p.breaks.len() {
                if !budget.charge(1) {
                    return Poll::Pending;
                }
                let end = (self.breaks_read + 128).min(p.breaks.len());
                for &b in &p.breaks[self.breaks_read..end] {
                    if p.allowed(&b)
                        && (b.kind != BreakKind::Emergency
                            || self
                                .greedy
                                .binary_search_by_key(&b.byte, |l| l.bytes.end)
                                .is_ok())
                    {
                        self.candidates.push(b);
                        self.forced.push(
                            self.forced.last().unwrap() + usize::from(b.kind == BreakKind::Forced),
                        );
                    }
                }
                self.breaks_read = end;
            }
            let candidates = &self.candidates;
            let forced = &self.forced;
            let search = self.search.get_or_insert_with(|| {
                let ends: Vec<_> = self
                    .greedy
                    .iter()
                    .map(|l| {
                        candidates
                            .binary_search_by_key(&l.bytes.end, |b| b.byte)
                            .unwrap()
                            + 1
                    })
                    .collect();
                (policy.select)(
                    candidates.len() + 1,
                    &ends,
                    p.settings.width,
                    policy.max_lines,
                )
            });
            let paint = &mut self.paint;
            let caps = shaper.capabilities();
            let chosen = search.poll(budget, &mut |i, j, budget| {
                if forced[i] != forced[j - 1] {
                    return Poll::Ready(f64::INFINITY);
                }
                let indent = if i == 0 {
                    p.settings.indent.to_f64()
                } else {
                    0.
                };
                let start = if i == 0 {
                    0
                } else {
                    p.flow.index(candidates[i - 1].byte)
                };
                let b = candidates[j - 1];
                if paint.is_none() {
                    if let Some(used) = fast_measure(p, caps, start, b) {
                        return Poll::Ready(indent + used);
                    }
                }
                let job = paint.get_or_insert_with(|| {
                    PaintJob::new(p, start, b, LayoutUnit::ZERO, indent, 0.)
                });
                let Poll::Ready((_, used)) = job.poll(p, shaper, budget) else {
                    return Poll::Pending;
                };
                *paint = None;
                Poll::Ready(indent + used)
            });
            let Poll::Ready(chosen) = chosen else {
                return Poll::Pending;
            };
            assert!(
                chosen.len() == self.greedy.len()
                    && chosen.last() == Some(&candidates.len())
                    && chosen.first() != Some(&0)
                    && chosen.windows(2).all(|p| p[0] < p[1]),
                "invalid balanced line selection"
            );
            self.search = None;
            self.greedy.clear();
            self.output = Some(chosen.into_iter());
        }
        let Some(j) = self.chosen.or_else(|| self.output.as_mut().unwrap().next()) else {
            return Poll::Ready(None);
        };
        self.chosen = Some(j);
        let b = self.candidates[j - 1];
        let job = self.paint.get_or_insert_with(|| {
            let indent = if self.start == 0 {
                p.settings.indent.to_f64()
            } else {
                0.
            };
            PaintJob::new(
                p,
                self.start,
                b,
                self.block,
                indent,
                p.settings.width.to_f64() - indent,
            )
        });
        let Poll::Ready((line, _)) = job.poll(p, shaper, budget) else {
            return Poll::Pending;
        };
        self.block = self.block.add(line.height);
        self.start = p.flow.index(b.byte);
        self.paint = None;
        self.chosen = None;
        Poll::Ready(Some(line))
    }
}
impl Prepared {
    pub fn balanced(&self, shaper: &mut dyn Shaper, policy: BalancePolicy) -> Vec<Line> {
        let mut job = BalancedLines::default();
        let mut lines = Vec::new();
        loop {
            match job.next(self, shaper, policy, &mut Budget::new(u32::MAX)) {
                Poll::Ready(Some(line)) => lines.push(line),
                Poll::Ready(None) => return lines,
                Poll::Pending => (),
            }
        }
    }
}

/// Exact O(1) candidate-line width when no tabs, hyphens, edges, paint positions, or
/// boundary reshapes can alter the cached prefix sum.
fn fast_measure(p: &Prepared, caps: ShaperCapabilities, start: usize, b: CssBreak) -> Option<f64> {
    if !p.tabs.is_empty()
        || !p.spaced_hyphens.is_empty()
        || p.flow.has_paint_positions
        || !p.itemization.edges.is_empty()
    {
        return None;
    }
    let end = p.flow.index(b.byte);
    let first = p.trim_start[start].min(end);
    let fit_end = p.trim_end[end].max(first);
    if b.byte < p.flow.text.len() && end > start && p.flow.cells[end - 1].ch == '\u{ad}' {
        return None;
    }
    if first == fit_end {
        return Some(0.);
    }
    if end - fit_end > 4 {
        return None;
    }
    let mut ink_end = end;
    while ink_end > fit_end {
        let c = &p.flow.cells[ink_end - 1];
        if c.kind == ItemKind::ForcedBreak
            || whitespace::phase_two(p.styles[c.style].white_space) != whitespace::Trailing::Hang
        {
            ink_end -= 1;
        } else {
            break;
        }
    }
    let first_byte = p.flow.byte(first);
    let last_byte = p.flow.byte(ink_end);
    if first_byte < last_byte {
        let r0 = p.runs.partition_point(|r| r.run.bytes.end <= first_byte);
        let run0 = p.runs.get(r0)?;
        if first_byte > run0.run.bytes.start
            && (shaping::joining_run(&run0.run)
                || !(caps.unsafe_to_break && caps.unsafe_to_concat && run0.safe_at(first_byte)))
        {
            return None;
        }
        let r1 = if last_byte <= run0.run.bytes.end {
            r0
        } else {
            p.runs.partition_point(|r| r.run.bytes.end < last_byte)
        };
        let run1 = p.runs.get(r1)?;
        if last_byte < run1.run.bytes.end
            && (shaping::joining_run(&run1.run)
                || !(caps.unsafe_to_break && caps.unsafe_to_concat && run1.safe_at(last_byte)))
        {
            return None;
        }
    }
    Some(p.prefix[fit_end] - p.prefix[first])
}
