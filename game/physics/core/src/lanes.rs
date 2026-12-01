//! Binary32 lanes for the solver passes (LLP 1188 D3): fixed-size arrays and plain
//! loops a compiler may vectorise, with no intrinsics, no fused multiply-add and no
//! reassociation, and selects that move bits unchanged.
use core::ops::{Add, Div, Mul, Neg, Sub};

/// Lanes in a group: four binary32 lanes, measured faster than eight on the
/// baseline targets.
pub const L: usize = 4;

#[derive(Clone, Copy, Debug, Default)]
pub struct F(pub [f32; L]);
/// A lane mask: all ones or all zeros.
pub type M = [u32; L];

#[inline(always)]
pub fn each(f: impl Fn(usize) -> f32) -> F {
    F(core::array::from_fn(f))
}
#[inline(always)]
pub fn mask(f: impl Fn(usize) -> bool) -> M {
    core::array::from_fn(|k| u32::from(f(k)).wrapping_neg())
}
#[inline(always)]
pub fn and(a: M, b: M) -> M {
    core::array::from_fn(|k| a[k] & b[k])
}
#[inline(always)]
pub fn or(a: M, b: M) -> M {
    core::array::from_fn(|k| a[k] | b[k])
}
#[inline(always)]
pub fn not(a: M) -> M {
    core::array::from_fn(|k| !a[k])
}

macro_rules! op {
    ($trait:ident, $f:ident, $op:tt) => {
        impl $trait for F {
            type Output = F;
            #[inline(always)]
            fn $f(self, o: F) -> F {
                each(|k| self.0[k] $op o.0[k])
            }
        }
    };
}
op!(Add, add, +);
op!(Sub, sub, -);
op!(Mul, mul, *);
op!(Div, div, /);
impl Neg for F {
    type Output = F;
    #[inline(always)]
    fn neg(self) -> F {
        each(|k| -self.0[k])
    }
}
impl F {
    #[inline(always)]
    pub fn contact_bias(
        self,
        cap: F,
        held_speed: F,
        mass: F,
        decay: F,
        normal_speed: F,
        (resting_speed, swept): (F, M),
    ) -> F {
        if self.lt(-cap) == [0; L] {
            return self;
        }
        each(|i| {
            crate::math::contact_bias(
                self.0[i],
                cap.0[i],
                held_speed.0[i],
                mass.0[i],
                decay.0[i],
                normal_speed.0[i],
                (resting_speed.0[i], swept[i] != 0),
            )
        })
    }
    #[inline(always)]
    pub fn splat(x: f32) -> F {
        F([x; L])
    }
    #[inline(always)]
    pub fn gt(self, o: F) -> M {
        mask(|k| self.0[k] > o.0[k])
    }
    #[inline(always)]
    pub fn ge(self, o: F) -> M {
        mask(|k| self.0[k] >= o.0[k])
    }
    #[inline(always)]
    pub fn le(self, o: F) -> M {
        mask(|k| self.0[k] <= o.0[k])
    }
    #[inline(always)]
    pub fn lt(self, o: F) -> M {
        mask(|k| self.0[k] < o.0[k])
    }
    #[inline(always)]
    pub fn eq(self, o: F) -> M {
        mask(|k| self.0[k] == o.0[k])
    }
    /// `self / d` in the lanes of `m`; elsewhere the divisor is one, so no lane
    /// divides by a value its row does not divide by (D2), and the quotient is
    /// unused.
    #[inline(always)]
    pub fn div_on(self, m: M, d: F) -> F {
        self / select(m, d, ONE)
    }
}
/// The lanes of `a` under `m` and of `b` elsewhere, bit for bit.
#[inline(always)]
pub fn select(m: M, a: F, b: F) -> F {
    each(|k| f32::from_bits((a.0[k].to_bits() & m[k]) | (b.0[k].to_bits() & !m[k])))
}
/// `f32::max` and `f32::min` in lanes, for a second operand that is a number: a
/// NaN first operand yields the second, and otherwise the larger or smaller. On a
/// tie of zeros either sign may result, as the platforms' operations allow; D3
/// states why a zero's sign is never observed.
#[inline(always)]
pub fn up(a: F, b: F) -> F {
    select(a.ge(b), a, b)
}
#[inline(always)]
pub fn low(a: F, b: F) -> F {
    select(a.le(b), a, b)
}
pub const ZERO: F = F([0.; L]);
pub const ONE: F = F([1.; L]);

#[cfg(test)]
#[path = "../tests/unit/lanes.rs"]
mod tests;

/// Whether every closing speed a pack's `bound` covers is below `threshold`.
/// The bound sums each lane's speed and spin magnitudes times its longest arms;
/// where no component of a lane's normal exceeds one, a closing speed sums
/// signed products of the same magnitudes, so the two differ only by rounding: at most 17 roundings of 2^-24 each, and at most
/// 2^-150 for each that underflows. The bound grown by 2^-16, plus the least
/// normal binary32, covers both, so a bound below the threshold skips only a
/// capture whose speeds all are. A normal normalised from a subnormal length
/// can exceed one, and a pack holding one is captured.
#[inline(always)]
pub fn below(bound: f32, threshold: f32) -> bool {
    bound * (1. + 1. / 65536.) + f32::MIN_POSITIVE < threshold
}
