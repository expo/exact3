//! Optional link boundary for a line selection policy (LLP 1186 E4).
use super::*;

pub type BalanceSelector =
    fn(usize, &[usize], LayoutUnit, usize, &mut dyn FnMut(usize, usize) -> f64) -> Vec<usize>;
#[derive(Clone, Copy)]
pub struct BalancePolicy {
    pub select: BalanceSelector,
    pub max_lines: usize,
}
impl Prepared {
    /// Select indices into the same opportunities greedy used. Forced breaks partition the
    /// search, and each measured candidate uses the reference line-shaping operation.
    pub fn balanced(&self, shaper: &mut dyn Shaper, policy: BalancePolicy) -> Vec<Line> {
        let greedy = self.layout(shaper, None);
        if greedy.len() < 2 || greedy.len() > policy.max_lines {
            return greedy;
        }
        let candidates: Vec<_> = self
            .breaks
            .iter()
            .copied()
            .filter(|b| {
                self.allowed(b)
                    && (b.kind != BreakKind::Emergency
                        || greedy
                            .binary_search_by_key(&b.byte, |l| l.bytes.end)
                            .is_ok())
            })
            .collect();
        let ends: Vec<_> = greedy
            .iter()
            .map(|l| {
                candidates
                    .binary_search_by_key(&l.bytes.end, |b| b.byte)
                    .unwrap()
                    + 1
            })
            .collect();
        let mut forced = vec![0];
        for b in &candidates {
            forced.push(forced.last().unwrap() + usize::from(b.kind == BreakKind::Forced));
        }
        let mut measure = |i: usize, j: usize| {
            if forced[i] != forced[j - 1] {
                return f64::INFINITY;
            }
            let (start, indent) = if i == 0 {
                (0, self.settings.indent.to_f64())
            } else {
                (self.flow.index(candidates[i - 1].byte), 0.)
            };
            indent
                + self
                    .paint(
                        start,
                        candidates[j - 1],
                        LayoutUnit::ZERO,
                        indent,
                        0.,
                        shaper,
                    )
                    .1
        };
        let chosen = (policy.select)(
            candidates.len() + 1,
            &ends,
            self.settings.width,
            policy.max_lines,
            &mut measure,
        );
        assert!(
            chosen.len() == ends.len()
                && chosen.last() == ends.last()
                && chosen.first() != Some(&0)
                && chosen.windows(2).all(|p| p[0] < p[1]),
            "invalid balanced line selection"
        );
        let mut lines = vec![];
        let mut start = 0;
        let mut block = LayoutUnit::ZERO;
        for j in chosen {
            let b = candidates[j - 1];
            let indent = if start == 0 {
                self.settings.indent.to_f64()
            } else {
                0.
            };
            let line = self
                .paint(
                    start,
                    b,
                    block,
                    indent,
                    self.settings.width.to_f64() - indent,
                    shaper,
                )
                .0;
            block = block.add(line.height);
            start = self.flow.index(b.byte);
            lines.push(line)
        }
        lines
    }
}
