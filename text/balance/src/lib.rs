//! Balanced line selection (LLP 1186 §5.5).
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::{boxed::Box, vec, vec::Vec};
use core::task::Poll;
use exact_layout::Budget;
use exact_layout_unit::LayoutUnit;

/// Indices address the caller's break opportunities, including zero and the paragraph end.
/// The measurement callback accounts for hanging spaces, tabs and discretionary hyphens.
pub struct Balance {
    greedy: Vec<usize>,
    width: f64,
    count: usize,
    previous: Vec<f64>,
    current: Vec<f64>,
    parents: Vec<Vec<usize>>,
    line: usize,
    end: usize,
    start: usize,
    chunk_remaining: usize,
    measuring: bool,
}
impl Balance {
    pub fn new(
        opportunities: usize,
        greedy: &[usize],
        width: LayoutUnit,
        max_lines: usize,
    ) -> Self {
        assert!(opportunities > 0 && greedy.windows(2).all(|p| p[0] < p[1]));
        assert_eq!(greedy.last().copied().unwrap_or(0), opportunities - 1);
        let active = !greedy.is_empty() && greedy.len() <= max_lines;
        let count = if active { opportunities } else { 0 };
        let mut previous = Vec::with_capacity(count);
        if active {
            previous.push(0.);
        }
        Self {
            greedy: greedy.to_vec(),
            width: width.to_f64(),
            count,
            previous,
            current: Vec::with_capacity(count),
            parents: vec![],
            line: 1,
            end: 1,
            start: 0,
            chunk_remaining: 0,
            measuring: false,
        }
    }
    pub fn poll(
        &mut self,
        budget: &mut Budget,
        mut measure: impl FnMut(usize, usize) -> f64,
    ) -> Poll<Vec<usize>> {
        exact_text::lines::BalanceSearch::poll(self, budget, &mut |i, j, _| {
            Poll::Ready(measure(i, j))
        })
    }
}

/// Construct the optional search used by a paragraph's checkpointed line cursor.
pub fn search(
    opportunities: usize,
    greedy: &[usize],
    width: LayoutUnit,
    max_lines: usize,
) -> Box<dyn exact_text::lines::BalanceSearch> {
    Box::new(Balance::new(opportunities, greedy, width, max_lines))
}
impl exact_text::lines::BalanceSearch for Balance {
    fn poll(
        &mut self,
        budget: &mut Budget,
        measure: &mut dyn FnMut(usize, usize, &mut Budget) -> Poll<f64>,
    ) -> Poll<Vec<usize>> {
        if self.count == 0 {
            return Poll::Ready(self.greedy.clone());
        }
        while self.line <= self.greedy.len() {
            let last = self.count - 1 - (self.greedy.len() - self.line);
            if self.parents.len() < self.line {
                self.parents.push(Vec::with_capacity(last + 1 - self.line));
            }
            while self.end <= last {
                // Row k stores the endpoints k..=last. No other cell can
                // participate in a partition with exactly k nonempty lines.
                let cell = self.end - self.line;
                if self.current.len() == cell {
                    self.current.push(f64::INFINITY);
                    self.parents[self.line - 1].push(usize::MAX);
                }
                while self.start < self.end {
                    let i = self.start;
                    let prior = i - (self.line - 1);
                    if !self.measuring {
                        if self.chunk_remaining == 0 {
                            if !budget.charge(1) {
                                return Poll::Pending;
                            }
                            self.chunk_remaining = 256;
                        }
                        self.chunk_remaining -= 1;
                        if self
                            .previous
                            .get(prior)
                            .is_none_or(|cost| !cost.is_finite())
                        {
                            self.start += 1;
                            continue;
                        }
                        self.measuring = true;
                    }
                    let Poll::Ready(used) = measure(i, self.end, budget) else {
                        return Poll::Pending;
                    };
                    self.measuring = false;
                    self.start += 1;
                    let slack = self.width - used;
                    if !exact_layout_unit::fits(used, self.width) && self.end != i + 1 {
                        continue;
                    }
                    let cost = self.previous[prior] + slack * slack;
                    if cost < self.current[cell] {
                        self.current[cell] = cost;
                        self.parents[self.line - 1][cell] = i;
                    }
                }
                self.end += 1;
                self.start = self.line - 1;
            }
            core::mem::swap(&mut self.previous, &mut self.current);
            self.current.clear();
            self.line += 1;
            self.end = self.line;
            self.start = self.line - 1;
        }
        let mut at = self.count - 1;
        if self.previous.last().is_none_or(|cost| !cost.is_finite()) {
            return Poll::Ready(self.greedy.clone());
        }
        let mut ends = Vec::with_capacity(self.greedy.len());
        for (k, row) in self.parents.iter().enumerate().rev() {
            ends.push(at);
            at = row[at - (k + 1)];
        }
        ends.reverse();
        Poll::Ready(ends)
    }
}
/// Synchronous selection boundary for callers that drive an entire paragraph at once.
pub fn select(
    opportunities: usize,
    greedy: &[usize],
    width: LayoutUnit,
    max_lines: usize,
    measure: &mut dyn FnMut(usize, usize) -> f64,
) -> Vec<usize> {
    let mut job = Balance::new(opportunities, greedy, width, max_lines);
    loop {
        if let Poll::Ready(v) = job.poll(&mut Budget::new(u32::MAX), &mut *measure) {
            return v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line 0.01 px over its 3 px offer, across two opportunities, fits
    /// here as it fits the greedy breaker: one layout unit is allowed. With
    /// a stricter cutoff no three-line balance exists and the greedy lines
    /// come back unchanged.
    #[test]
    fn a_line_within_one_layout_unit_fits_as_it_does_greedily() {
        let widths = [0., 1.5, 3.01, 4.51, 6.01, 6.51];
        let greedy = [2, 4, 5];
        assert!(exact_layout_unit::fits(widths[2] - widths[0], 3.));
        let ends = select(
            widths.len(),
            &greedy,
            LayoutUnit::from_raw(3 * 64),
            6,
            &mut |i, j| widths[j] - widths[i],
        );
        assert!(ends == [1, 3, 5] || ends == [2, 3, 5], "{ends:?}");
    }
    #[test]
    fn minimizes_squared_slack_at_fixed_count() {
        // A width below three needs four lines. At three, greedy fills 3, 3, 1.
        let widths = [0., 1., 2., 3., 4., 6., 7.];
        let mut dp = Balance::new(widths.len(), &[3, 5, 6], LayoutUnit::from_raw(3 * 64), 6);
        let Poll::Ready(ends) = dp.poll(&mut Budget::new(100), |i, j| widths[j] - widths[i]) else {
            panic!()
        };
        let cost = |ends: &[usize]| {
            if ends.len() != 3 || ends.last() != Some(&6) {
                return None;
            }
            let mut start = 0;
            let mut total = 0.;
            for &end in ends {
                if end <= start || end > 6 {
                    return None;
                }
                let slack = 3. - (widths[end] - widths[start]);
                if !exact_layout_unit::fits(widths[end] - widths[start], 3.) && end != start + 1 {
                    return None;
                }
                total += slack * slack;
                start = end;
            }
            Some(total)
        };
        let best = (1..6)
            .flat_map(|i| (i + 1..6).map(move |j| [i, j, 6]))
            .filter_map(|partition| cost(&partition))
            .reduce(f64::min)
            .expect("at least one valid partition");
        let accepts = |ends: &[usize]| cost(ends) == Some(best);
        assert!(accepts(&ends), "{ends:?}");
        assert!(!accepts(&[]), "dropping the paragraph must fail");
        assert!(!accepts(&[3, 3, 6]));
        assert!(!accepts(&[2, 4, 5]));
        assert!(!accepts(&[3, 5, 6]));
    }
    #[test]
    fn resumes_inside_row_and_honors_limit() {
        let mut dp = Balance::new(101, &[50, 100], LayoutUnit::from_raw(50 * 64), 2);
        assert_eq!(dp.previous.len(), 1, "only the zero endpoint is ready");
        assert!(dp.current.is_empty());
        assert_eq!(
            dp.poll(&mut Budget::new(1), |i, j| (j - i) as f64),
            Poll::Pending
        );
        let mut polls = 1;
        loop {
            polls += 1;
            if let Poll::Ready(v) = dp.poll(&mut Budget::new(1), |i, j| (j - i) as f64) {
                assert_eq!(v, [50, 100]);
                break;
            }
        }
        assert!(polls > 20);
        let mut empty = Balance::new(1, &[0], LayoutUnit::ZERO, 1);
        assert_eq!(
            empty.poll(&mut Budget::new(1), |_, _| panic!()),
            Poll::Ready(vec![0])
        );
        let mut skip = Balance::new(101, &[50, 100], LayoutUnit::ZERO, 1);
        assert_eq!(
            skip.poll(&mut Budget::new(0), |_, _| panic!()),
            Poll::Ready(vec![50, 100])
        );
    }
}
