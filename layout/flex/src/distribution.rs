//! CSS §9.7. Round and item cursors survive a budget boundary.
use crate::geometry::{unit, U, ZERO};
use exact_layout_unit::{distribute_phase, resolve_flexible_lengths, DistributionRule, FlexItem};

pub(crate) const RULE: DistributionRule = DistributionRule::CumulativeFloor;
pub(crate) const ONE: i128 = 1 << 43;
pub(crate) fn factor(v: f32) -> i128 {
    if v > 0. {
        (f64::from(v.clamp(1. / 1048576., 1048576.)) * ONE as f64) as i128
    } else {
        0
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Target {
    pub css: FlexItem,
    pub size: U,
    frozen: bool,
    weight: i128,
    violation: i128,
}

impl Target {
    pub fn new(css: FlexItem) -> Self {
        Self {
            size: css.base,
            css,
            frozen: false,
            weight: 0,
            violation: 0,
        }
    }
    pub fn hypothetical(&self) -> U {
        self.css.base.min(self.css.max).max(self.css.min).max(ZERO)
    }
}

// The wide product occurs for long shrink lines. Divide its high and low
// contributions by doubling a remainder bounded by the weight sum.
fn prefix_share(total: i128, prefix: i128, sum: i128, denominator: i128) -> i128 {
    if sum == 0 {
        return 0;
    }
    if let Some(p) = total.checked_mul(prefix) {
        return p.div_euclid(sum).div_euclid(denominator);
    }
    let mut quotient = 0;
    let mut rem = 0;
    let magnitude = total.abs();
    for bit in (0..128 - magnitude.leading_zeros()).rev() {
        let next = rem * 2 + ((magnitude >> bit) & 1) * prefix;
        quotient = quotient * 2 + next / sum;
        rem = next % sum;
    }
    let signed = if total < 0 {
        -quotient - i128::from(rem != 0)
    } else {
        quotient
    };
    signed.div_euclid(denominator)
}

#[derive(Default)]
pub(crate) struct PhaseShares {
    total: i128,
    denominator: i128,
    weights: i128,
    prefix: i128,
    assigned: i128,
    short: Option<Vec<U>>,
}
impl PhaseShares {
    pub fn new(
        total: i128,
        denominator: i128,
        weights: i128,
        grow: bool,
        items: &[Target],
    ) -> Self {
        // Bound the unit crate's atomic batch operation. A long line carries
        // its prefix across charges and performs the same cumulative division.
        let short = if grow && items.len() <= 32 && denominator == 1 {
            i32::try_from(total).ok().map(|raw| {
                let factors: Vec<_> = items
                    .iter()
                    .map(|t| if t.frozen { 0. } else { t.css.grow })
                    .collect();
                distribute_phase(U::from_raw(raw), &factors, RULE).0
            })
        } else {
            None
        };
        Self {
            total,
            denominator,
            weights,
            short,
            ..Default::default()
        }
    }
    pub fn next(&mut self, index: usize, weight: i128) -> i128 {
        if let Some(shares) = &self.short {
            return i128::from(shares[index].raw());
        }
        self.prefix += weight;
        let end = prefix_share(self.total, self.prefix, self.weights, self.denominator);
        let share = end - self.assigned;
        self.assigned = end;
        share
    }
}

#[derive(Clone, Copy)]
enum Pass {
    Initial,
    Weights,
    Shares,
    Freeze,
}

pub(crate) struct Resolution {
    index: usize,
    pass: Pass,
    growing: bool,
    capacity: i64,
    initial: i128,
    free: i128,
    denominator: i128,
    factors: i128,
    weights: i128,
    violations: i128,
    active: usize,
    shares: PhaseShares,
}

impl Resolution {
    pub fn new(capacity: i64, growing: bool) -> Self {
        Self {
            index: 0,
            pass: Pass::Initial,
            capacity,
            growing,
            initial: i128::from(capacity),
            free: 0,
            denominator: 1,
            factors: 0,
            weights: 0,
            violations: 0,
            active: 0,
            shares: PhaseShares::default(),
        }
    }
    fn round(&mut self) {
        self.pass = Pass::Weights;
        self.index = 0;
        self.weights = 0;
        self.free = self.capacity.into();
        self.factors = 0;
        self.denominator = 1;
        self.violations = 0;
        self.active = 0;
    }
    /// One item, or one round boundary. No input-sized atomic distribution.
    pub fn step(&mut self, items: &mut [Target]) -> bool {
        if items.len() == 1 && i32::try_from(self.capacity).is_ok() {
            items[0].size =
                resolve_flexible_lengths(unit(self.capacity), &[items[0].css], RULE).0[0];
            return true;
        }
        if self.index == items.len() {
            self.index = 0;
            match self.pass {
                Pass::Initial => self.round(),
                Pass::Weights => {
                    if self.active == 0 {
                        return true;
                    }
                    if self.factors < ONE
                        && (self.initial * self.factors).abs() < self.free.abs() * ONE
                    {
                        self.free = self.initial * self.factors;
                        self.denominator = ONE;
                    }
                    self.shares = PhaseShares::new(
                        self.free,
                        self.denominator,
                        self.weights,
                        self.growing,
                        items,
                    );
                    self.pass = Pass::Shares;
                }
                Pass::Shares if self.violations == 0 => return true,
                Pass::Shares => self.pass = Pass::Freeze,
                Pass::Freeze => self.round(),
            }
            return false;
        }
        let index = self.index;
        let t = &mut items[self.index];
        self.index += 1;
        let base = i128::from(t.css.base.raw());
        let weight = factor(if self.growing {
            t.css.grow
        } else {
            t.css.shrink
        });
        match self.pass {
            Pass::Initial => {
                let hyp = t.hypothetical();
                t.frozen = weight == 0
                    || if self.growing {
                        t.css.base > hyp
                    } else {
                        t.css.base < hyp
                    };
                t.size = if t.frozen { hyp } else { t.css.base };
                self.initial -= i128::from(t.size.raw());
            }
            Pass::Weights => {
                self.free -= if t.frozen {
                    i128::from(t.size.raw())
                } else {
                    base
                };
                if !t.frozen {
                    self.active += 1;
                    self.factors += weight;
                    t.weight = if self.growing {
                        weight
                    } else {
                        weight * base.max(0)
                    };
                    self.weights += t.weight;
                }
            }
            Pass::Shares if !t.frozen => {
                let raw = base + self.shares.next(index, t.weight);
                let clamped = raw
                    .min(t.css.max.raw().into())
                    .max(t.css.min.raw().into())
                    .max(0);
                t.size = U::from_raw(clamped as i32);
                t.violation = clamped - raw;
                self.violations += t.violation;
            }
            Pass::Freeze if !t.frozen => {
                t.frozen = t.violation.signum() == self.violations.signum()
            }
            _ => (),
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resumable_rounds_match_the_unit_oracle() {
        let mut state = 139u64;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (state >> 32) as u32
        };
        let factors = [0., 0.25, 0.75, 1., 2.3, 1.0 / 1048576., 1048576.];
        for case in 0..400 {
            let count = 1 + (next() % 70) as usize;
            let mut items = Vec::new();
            for _ in 0..count {
                let base = U::from_raw((next() % (1 << 28)) as i32 - (1 << 18));
                let min = U::from_raw((next() % (1 << 20)) as i32);
                let max = U::from_raw((next() % (1 << 29)) as i32);
                items.push(FlexItem {
                    base,
                    min,
                    max,
                    grow: factors[next() as usize % factors.len()],
                    shrink: factors[next() as usize % factors.len()],
                });
            }
            let cap = U::from_raw((next() >> 1) as i32);
            let expected = resolve_flexible_lengths(cap, &items, RULE).0;
            let mut targets: Vec<_> = items.into_iter().map(Target::new).collect();
            let hyp = targets
                .iter()
                .map(|t| i64::from(t.hypothetical().raw()))
                .sum::<i64>();
            let mut resolution = Resolution::new(cap.raw().into(), hyp < i64::from(cap.raw()));
            while !resolution.step(&mut targets) {}
            assert_eq!(
                targets.iter().map(|t| t.size).collect::<Vec<_>>(),
                expected,
                "case {case}"
            );
        }
    }
}
