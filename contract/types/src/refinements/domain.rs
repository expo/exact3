//! IEEE-754 / NaN-sound interval & `SeqFact` abstract domains (`LLP 1223.002` D3).

use crate::Ty;
use contract_syntax::ast::vnext::RefinementKind;
use std::collections::BTreeMap;

/// Exact integer addition/subtraction limit in IEEE-754 binary64 (`2^52`):
/// for `|x|, |y| <= 2^52`, `|x ± y| <= 2^53` is exact with zero rounding error.
const MAX_EXACT_ADD: f64 = 4_503_599_627_370_496.0;
/// Exact integer multiplication limit in IEEE-754 binary64 (`2^26`):
/// for `|x|, |y| <= 2^26`, `|x * y| <= 2^52 <= 2^53` is exact with zero rounding error.
const MAX_EXACT_MUL: f64 = 67_108_864.0;

#[inline]
fn is_exact_int(x: f64, limit: f64) -> bool {
    x.is_finite() && x.fract() == 0.0 && x.abs() <= limit
}

#[inline]
pub(super) fn round_down(x: f64) -> f64 {
    if x.is_finite() {
        x.next_down()
    } else {
        x
    }
}

#[inline]
pub(super) fn round_up(x: f64) -> f64 {
    if x.is_finite() {
        x.next_up()
    } else {
        x
    }
}

/// IEEE-754 binary64 interval with explicit `NaN` tracking (`LLP 1223.002` D3).
///
/// `not_nan == false` means `NaN` is possible (even if `lo`/`hi` are finite).
/// Infinities are tracked directly by `lo == -inf` / `hi == +inf`.
/// A value is proved finite iff `not_nan && lo.is_finite() && hi.is_finite()`.
#[derive(Debug, Clone, Copy)]
pub(super) struct Interval {
    pub(super) lo: f64,
    pub(super) hi: f64,
    pub(super) not_nan: bool,
}

impl PartialEq for Interval {
    fn eq(&self, other: &Self) -> bool {
        self.lo.to_bits() == other.lo.to_bits()
            && self.hi.to_bits() == other.hi.to_bits()
            && self.not_nan == other.not_nan
    }
}

impl Eq for Interval {}

impl Interval {
    pub(super) fn top() -> Self {
        Self {
            lo: f64::NEG_INFINITY,
            hi: f64::INFINITY,
            not_nan: false,
        }
    }

    pub(super) fn finite_any() -> Self {
        Self {
            lo: -f64::MAX,
            hi: f64::MAX,
            not_nan: true,
        }
    }

    pub(super) fn finite_bounds(self) -> Option<(f64, f64)> {
        (self.not_nan && self.lo.is_finite() && self.hi.is_finite()).then_some((self.lo, self.hi))
    }

    pub(super) fn point(x: f64) -> Self {
        if x.is_nan() {
            Self::top()
        } else {
            Self {
                lo: x,
                hi: x,
                not_nan: true,
            }
        }
    }

    pub(super) fn from_range(lo: f64, hi: f64) -> Self {
        if lo.is_nan() || hi.is_nan() || lo > hi {
            Self::top()
        } else {
            Self {
                lo,
                hi,
                not_nan: true,
            }
        }
    }

    pub(super) fn is_finite(self) -> bool {
        self.not_nan && self.lo.is_finite() && self.hi.is_finite()
    }

    pub(super) fn join(self, other: Self) -> Self {
        if !self.not_nan || !other.not_nan {
            return Self::top();
        }
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
            not_nan: true,
        }
    }

    pub(super) fn neg(self) -> Self {
        if !self.not_nan {
            return Self::top();
        }
        Self {
            lo: -self.hi,
            hi: -self.lo,
            not_nan: true,
        }
    }

    pub(super) fn add(self, other: Self) -> Self {
        if !self.is_finite() || !other.is_finite() {
            return Self::top();
        }
        let exact_lo =
            is_exact_int(self.lo, MAX_EXACT_ADD) && is_exact_int(other.lo, MAX_EXACT_ADD);
        let exact_hi =
            is_exact_int(self.hi, MAX_EXACT_ADD) && is_exact_int(other.hi, MAX_EXACT_ADD);
        let lo = {
            let r = self.lo + other.lo;
            if exact_lo {
                r
            } else {
                round_down(r)
            }
        };
        let hi = {
            let r = self.hi + other.hi;
            if exact_hi {
                r
            } else {
                round_up(r)
            }
        };
        if !lo.is_finite() || !hi.is_finite() {
            Self::top()
        } else {
            Self::from_range(lo, hi)
        }
    }

    pub(super) fn sub(self, other: Self) -> Self {
        self.add(other.neg())
    }

    pub(super) fn mul(self, other: Self) -> Self {
        if !self.is_finite() || !other.is_finite() {
            return Self::top();
        }
        let pairs = [
            (self.lo, other.lo),
            (self.lo, other.hi),
            (self.hi, other.lo),
            (self.hi, other.hi),
        ];
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for (a, b) in pairs {
            let p = a * b;
            if !p.is_finite() {
                return Self::top();
            }
            let exact = is_exact_int(a, MAX_EXACT_MUL) && is_exact_int(b, MAX_EXACT_MUL);
            lo = lo.min(if exact { p } else { round_down(p) });
            hi = hi.max(if exact { p } else { round_up(p) });
        }
        if !lo.is_finite() || !hi.is_finite() {
            Self::top()
        } else {
            Self::from_range(lo, hi)
        }
    }

    pub(super) fn div(self, other: Self) -> Self {
        if !self.is_finite() || !other.is_finite() || (other.lo <= 0.0 && other.hi >= 0.0) {
            return Self::top();
        }
        let pairs = [
            (self.lo, other.lo),
            (self.lo, other.hi),
            (self.hi, other.lo),
            (self.hi, other.hi),
        ];
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for (a, b) in pairs {
            let q = a / b;
            if !q.is_finite() {
                return Self::top();
            }
            lo = lo.min(round_down(q));
            hi = hi.max(round_up(q));
        }
        if !lo.is_finite() || !hi.is_finite() {
            Self::top()
        } else {
            Self::from_range(lo, hi)
        }
    }

    pub(super) fn rem(self, other: Self) -> Self {
        if !self.is_finite() || !other.is_finite() || (other.lo <= 0.0 && other.hi >= 0.0) {
            return Self::top();
        }
        let m = other.lo.abs().max(other.hi.abs());
        if !m.is_finite() {
            return Self::top();
        }
        if self.lo >= 0.0 {
            Self::from_range(0.0, self.hi.min(m))
        } else if self.hi <= 0.0 {
            Self::from_range(self.lo.max(-m), 0.0)
        } else {
            Self::from_range(-m, m)
        }
    }

    /// ECMA-262 `Math.min`: propagates `NaN`, so `not_nan = self.not_nan && other.not_nan`.
    pub(super) fn js_min(self, other: Self) -> Self {
        if !self.not_nan || !other.not_nan {
            return Self::top();
        }
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.min(other.hi),
            not_nan: true,
        }
    }

    /// ECMA-262 `Math.max`: propagates `NaN`, so `not_nan = self.not_nan && other.not_nan`.
    pub(super) fn js_max(self, other: Self) -> Self {
        if !self.not_nan || !other.not_nan {
            return Self::top();
        }
        Self {
            lo: self.lo.max(other.lo),
            hi: self.hi.max(other.hi),
            not_nan: true,
        }
    }

    /// `max(x, -x)` for a single expression `x`: `>= 0` iff `x.not_nan`.
    pub(super) fn abs_of(self) -> Self {
        if !self.not_nan {
            return Self::top();
        }
        let lo = if self.lo <= 0.0 && self.hi >= 0.0 {
            0.0
        } else {
            self.lo.abs().min(self.hi.abs())
        };
        let hi = self.lo.abs().max(self.hi.abs());
        Self {
            lo,
            hi,
            not_nan: true,
        }
    }

    pub(super) fn floor(self) -> Self {
        if !self.is_finite() {
            Self::top()
        } else {
            Self::from_range(self.lo.floor(), self.hi.floor())
        }
    }

    pub(super) fn ceil(self) -> Self {
        if !self.is_finite() {
            Self::top()
        } else {
            Self::from_range(self.lo.ceil(), self.hi.ceil())
        }
    }

    pub(super) fn round(self) -> Self {
        if !self.is_finite() {
            Self::top()
        } else {
            Self::from_range(
                exact_stdlib::number::js_round(self.lo),
                exact_stdlib::number::js_round(self.hi),
            )
        }
    }

    pub(super) fn describe(self) -> String {
        if !self.not_nan {
            "possibly NaN or non-finite".to_string()
        } else if !self.lo.is_finite() || !self.hi.is_finite() {
            format!("unbounded [{}..{}]", self.lo, self.hi)
        } else if self.lo == self.hi {
            exact_num::js(self.lo)
        } else {
            format!("[{}..{}]", exact_num::js(self.lo), exact_num::js(self.hi))
        }
    }
}

/// Abstract emptiness domain for both `string` and `T[]` / `T[N]` (`LLP 1223.002` D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SeqFact {
    Unknown,
    Empty,
    NonEmpty,
}

impl SeqFact {
    pub(super) fn join(self, other: Self) -> Self {
        if self == other {
            self
        } else {
            Self::Unknown
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct VarFact {
    pub(super) num: Interval,
    pub(super) seq: SeqFact,
}

impl Default for VarFact {
    fn default() -> Self {
        Self {
            num: Interval::top(),
            seq: SeqFact::Unknown,
        }
    }
}

impl VarFact {
    pub(super) fn from_kind(kind: &RefinementKind) -> Self {
        match kind {
            RefinementKind::Range { min, max } => Self {
                num: Interval::from_range(*min, *max),
                seq: SeqFact::Unknown,
            },
            RefinementKind::NonEmpty => Self {
                num: Interval::top(),
                seq: SeqFact::NonEmpty,
            },
        }
    }

    pub(super) fn from_ty(ty: &Ty) -> Self {
        match ty {
            Ty::Number => Self {
                num: Interval::finite_any(),
                seq: SeqFact::Unknown,
            },
            _ => Self::default(),
        }
    }

    pub(super) fn join(self, other: Self) -> Self {
        Self {
            num: self.num.join(other.num),
            seq: self.seq.join(other.seq),
        }
    }
}

pub(super) type FactEnv = BTreeMap<String, VarFact>;

pub(super) fn describe_kind(kind: &RefinementKind) -> String {
    match kind {
        RefinementKind::Range { min, max } => {
            format!("{}..{}", exact_num::js(*min), exact_num::js(*max))
        }
        RefinementKind::NonEmpty => "!isEmpty".to_string(),
    }
}
