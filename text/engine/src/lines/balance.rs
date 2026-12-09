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
    candidates: Vec<BreakPoint>,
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
    pub fn next(
        &mut self,
        p: &Prepared,
        shaper: &mut dyn Shaper,
        policy: BalancePolicy,
        budget: &mut Budget,
    ) -> Poll<Option<Line>> {
        let synchronous = self.greedy_job.synchronous;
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
                for &raw_b in &p.breaks[self.breaks_read..end] {
                    let Some(b) = p.filter_break(raw_b, p.filter) else {
                        continue;
                    };
                    if p.allowed(&b)
                        && (b.kind != BreakKind::Emergency
                            || self
                                .greedy
                                .binary_search_by_key(&b.byte(), |l| l.bytes.end)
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
                            .binary_search_by_key(&l.bytes.end, |b| b.byte())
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
            let chosen = search.poll(budget, &mut |i, j, budget| {
                if forced[i] != forced[j - 1] {
                    return Poll::Ready(f64::INFINITY);
                }
                let indent = if i == 0 {
                    p.settings.indent.to_f64()
                } else {
                    0.
                };
                let job = paint.get_or_insert_with(|| {
                    let start = if i == 0 {
                        0
                    } else {
                        p.flow.index(candidates[i - 1].byte())
                    };
                    let mut job = PaintJob::new(
                        p.as_ref(),
                        start,
                        candidates[j - 1],
                        LayoutUnit::ZERO,
                        indent,
                        0.,
                    );
                    job.synchronous = synchronous;
                    job
                });
                let Poll::Ready((_, used)) = job.poll(p.as_ref(), shaper, budget) else {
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
            let mut job = PaintJob::new(
                p.as_ref(),
                self.start,
                b,
                self.block,
                indent,
                p.settings.width.to_f64() - indent,
            );
            job.synchronous = synchronous;
            job
        });
        let Poll::Ready((line, _)) = job.poll(p.as_ref(), shaper, budget) else {
            return Poll::Pending;
        };
        self.block = self.block.add(line.height);
        self.start = p.flow.index(b.byte());
        self.paint = None;
        self.chosen = None;
        Poll::Ready(Some(line))
    }
}
impl Prepared {
    pub fn balanced(&self, shaper: &mut dyn Shaper, policy: BalancePolicy) -> Vec<Line> {
        let mut job = BalancedLines {
            greedy_job: self.synchronous_job(),
            ..Default::default()
        };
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
