//! Balanced line selection (LLP 1186 §5.5).
#![forbid(unsafe_code)]
use exact_layout::Budget;
use exact_layout_unit::LayoutUnit;
use std::task::Poll;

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
        let mut previous = vec![f64::INFINITY; count];
        if active {
            previous[0] = 0.;
        }
        Self {
            greedy: greedy.to_vec(),
            width: width.to_f64(),
            count,
            previous,
            current: vec![f64::INFINITY; count],
            parents: vec![],
            line: 1,
            end: 1,
            start: 0,
            chunk_remaining: 0,
        }
    }
    pub fn poll(
        &mut self,
        budget: &mut Budget,
        mut measure: impl FnMut(usize, usize) -> f64,
    ) -> Poll<Vec<usize>> {
        if self.count == 0 {
            return Poll::Ready(self.greedy.clone());
        }
        while self.line <= self.greedy.len() {
            if self.parents.len() < self.line {
                self.parents.push(vec![usize::MAX; self.count]);
            }
            let last = self.count - 1 - (self.greedy.len() - self.line);
            while self.end <= last {
                while self.start < self.end {
                    if self.chunk_remaining == 0 {
                        if !budget.charge(1) {
                            return Poll::Pending;
                        }
                        self.chunk_remaining = 256;
                    }
                    self.chunk_remaining -= 1;
                    let i = self.start;
                    self.start += 1;
                    if !self.previous[i].is_finite() {
                        continue;
                    }
                    let slack = self.width - measure(i, self.end);
                    if slack < -0.005 && self.end != i + 1 {
                        continue;
                    }
                    let cost = self.previous[i] + slack * slack;
                    if cost < self.current[self.end] {
                        self.current[self.end] = cost;
                        self.parents[self.line - 1][self.end] = i;
                    }
                }
                self.end += 1;
                self.start = self.line - 1;
            }
            std::mem::swap(&mut self.previous, &mut self.current);
            self.current.fill(f64::INFINITY);
            self.line += 1;
            self.end = self.line;
            self.start = self.line - 1;
        }
        let mut at = self.count - 1;
        if !self.previous[at].is_finite() {
            return Poll::Ready(self.greedy.clone());
        }
        let mut ends = Vec::with_capacity(self.greedy.len());
        for row in self.parents.iter().rev() {
            ends.push(at);
            at = row[at];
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
                if slack < -0.005 && end != start + 1 {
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
        let mut skip = Balance::new(101, &[50, 100], LayoutUnit::ZERO, 1);
        assert_eq!(
            skip.poll(&mut Budget::new(0), |_, _| panic!()),
            Poll::Ready(vec![50, 100])
        );
    }
}
