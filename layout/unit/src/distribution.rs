use super::{narrow, LayoutUnit, UnitDiagnostic};
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistributionRule {
    PerItemTrunc,
    CumulativeFloor,
}
const ONE: i128 = 1 << 43;
fn factor(v: f32) -> (u64, bool) {
    let clamped = if v > 0. {
        v.clamp(1. / 1048576., 1048576.)
    } else {
        0.
    };
    ((f64::from(clamped) * ONE as f64) as u64, clamped != v)
}

// A scaled shrink weight includes the base length. Its prefix fits i128,
// but multiplying that prefix by the free space need not fit.
fn quotient(n: i128, weight: i128, sum: i128, floor: bool) -> i128 {
    if let Some(product) = n.checked_mul(weight) {
        return if floor {
            product.div_euclid(sum)
        } else {
            product / sum
        };
    }
    let magnitude = n.abs();
    let mut q = 0;
    let mut r = 0;
    for bit in (0..128 - magnitude.leading_zeros()).rev() {
        q *= 2;
        if r >= sum - r {
            r -= sum - r;
            q += 1
        } else {
            r += r
        }
        if magnitude & (1 << bit) != 0 {
            if r >= sum - weight {
                r -= sum - weight;
                q += 1
            } else {
                r += weight
            }
        }
    }
    if n < 0 {
        -q - i128::from(floor && r != 0)
    } else {
        q
    }
}

fn shares(n: i128, den: i128, weights: &[i128], rule: DistributionRule) -> Vec<i128> {
    let sum = weights.iter().sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let mut prefix = 0;
    let mut assigned = 0;
    weights
        .iter()
        .map(|&w| match rule {
            DistributionRule::PerItemTrunc => quotient(n, w, sum, false) / den,
            DistributionRule::CumulativeFloor => {
                prefix += w;
                let end = quotient(n, prefix, sum, true).div_euclid(den);
                let share = end - assigned;
                assigned = end;
                share
            }
        })
        .collect()
}

pub fn distribute_phase(
    total: LayoutUnit,
    factors: &[f32],
    rule: DistributionRule,
) -> (Vec<LayoutUnit>, Option<UnitDiagnostic>) {
    let mut diagnostic = None;
    let weights = factors
        .iter()
        .map(|&f| {
            let (w, clamped) = factor(f);
            if clamped {
                diagnostic = Some(UnitDiagnostic::FactorClamped);
            }
            i128::from(w)
        })
        .collect::<Vec<_>>();
    let mut out = Vec::with_capacity(weights.len());
    for v in shares(total.raw().into(), 1, &weights, rule) {
        let (unit, d) = narrow(v);
        if diagnostic.is_none() {
            diagnostic = d;
        }
        out.push(unit);
    }
    (out, diagnostic)
}

/// Sizes in one main axis after subtracting margins, gaps and box edges.
#[derive(Clone, Copy, Debug)]
pub struct FlexItem {
    pub base: LayoutUnit,
    pub min: LayoutUnit,
    pub max: LayoutUnit,
    pub grow: f32,
    pub shrink: f32,
}

/// CSS Flexible Box Layout §9.7, for a single line. The minimum wins a conflicting maximum.
pub fn resolve_flexible_lengths(
    container: LayoutUnit,
    items: &[FlexItem],
    rule: DistributionRule,
) -> (Vec<LayoutUnit>, Option<UnitDiagnostic>) {
    let bound = |i: &FlexItem, v: i128| v.min(i.max.raw().into()).max(i.min.raw().into()).max(0);
    let container = i128::from(container.raw());
    let growing = items
        .iter()
        .map(|i| bound(i, i.base.raw().into()))
        .sum::<i128>()
        < container;
    let mut diag = None;
    let mut factors = Vec::new();
    let mut frozen = Vec::new();
    let mut sizes = Vec::new();
    for i in items {
        let base = i128::from(i.base.raw());
        let (w, clamped) = factor(if growing { i.grow } else { i.shrink });
        if clamped {
            diag = Some(UnitDiagnostic::FactorClamped)
        }
        let hyp = bound(i, base);
        let freeze = w == 0 || (growing && base > hyp) || (!growing && base < hyp);
        frozen.push(freeze);
        factors.push(i128::from(w));
        sizes.push(if freeze { hyp } else { base });
    }
    let initial = container - sizes.iter().sum::<i128>();
    let mut unfrozen = frozen.iter().filter(|&&f| !f).count();
    let mut weights = vec![0i128; items.len()];
    let mut violations = vec![0i128; items.len()];
    while unfrozen > 0 {
        let mut free = container;
        let mut factor_sum = 0i128;
        for (idx, i) in items.iter().enumerate() {
            let base = i128::from(i.base.raw());
            free -= if frozen[idx] { sizes[idx] } else { base };
            let w = if frozen[idx] { 0 } else { factors[idx] };
            factor_sum += w;
            weights[idx] = if growing { w } else { w * base.max(0) };
        }
        let (n, den) = if factor_sum < ONE {
            match (
                initial.checked_mul(factor_sum),
                free.checked_abs().and_then(|a| a.checked_mul(ONE)),
            ) {
                (Some(scaled), Some(limit)) if scaled.unsigned_abs() < limit.unsigned_abs() => {
                    (scaled, ONE)
                }
                _ => (free, 1),
            }
        } else {
            (free, 1)
        };
        violations.fill(0);
        for (idx, share) in shares(n, den, &weights, rule).into_iter().enumerate() {
            if frozen[idx] {
                continue;
            }
            let target = i128::from(items[idx].base.raw()) + share;
            sizes[idx] = bound(&items[idx], target);
            violations[idx] = sizes[idx] - target;
        }
        let total_violation = violations
            .iter()
            .fold(0i128, |acc, &v| acc.saturating_add(v));
        let sign = total_violation.signum();
        for (f, &v) in frozen.iter_mut().zip(&violations) {
            if !*f && (sign == 0 || v.signum() == sign) {
                *f = true;
                unfrozen -= 1;
            }
        }
    }
    let mut out = Vec::with_capacity(sizes.len());
    for v in sizes {
        let (unit, d) = narrow(v);
        if diag.is_none() {
            diag = d;
        }
        out.push(unit);
    }
    (out, diag)
}
