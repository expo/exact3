//! Binary32 lanes for the solver passes (LLP 1188 D3): fixed-size arrays and plain
//! loops a compiler may vectorise, with no intrinsics, no fused multiply-add and no
//! reassociation, and selects that move bits unchanged.
use core::ops::{Add, Div, Mul, Neg, Sub};

/// Lanes in a group: four binary32 lanes, measured faster than eight on the
/// baseline targets.
pub const L: usize = 4;

#[repr(align(16))]
#[derive(Clone, Copy, Debug, Default)]
pub struct F(pub [f32; L]);
/// A lane mask: all ones or all zeros.
pub type M = [u32; L];

#[inline(always)]
pub fn each(f: impl Fn(usize) -> f32) -> F {
    F([f(0), f(1), f(2), f(3)])
}
#[inline(always)]
pub fn mask(f: impl Fn(usize) -> bool) -> M {
    [
        u32::from(f(0)).wrapping_neg(),
        u32::from(f(1)).wrapping_neg(),
        u32::from(f(2)).wrapping_neg(),
        u32::from(f(3)).wrapping_neg(),
    ]
}
#[inline(always)]
pub fn and(a: M, b: M) -> M {
    [a[0] & b[0], a[1] & b[1], a[2] & b[2], a[3] & b[3]]
}
#[inline(always)]
pub fn or(a: M, b: M) -> M {
    [a[0] | b[0], a[1] | b[1], a[2] | b[2], a[3] | b[3]]
}
#[inline(always)]
pub fn not(a: M) -> M {
    [!a[0], !a[1], !a[2], !a[3]]
}

macro_rules! op {
    ($trait:ident, $f:ident, $op:tt) => {
        impl $trait for F {
            type Output = F;
            #[inline(always)]
            fn $f(self, o: F) -> F {
                F([
                    self.0[0] $op o.0[0],
                    self.0[1] $op o.0[1],
                    self.0[2] $op o.0[2],
                    self.0[3] $op o.0[3],
                ])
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
        F([-self.0[0], -self.0[1], -self.0[2], -self.0[3]])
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
        resting: (F, M),
    ) -> F {
        if self.lt(-cap) == [0; L] {
            self
        } else {
            self.contact_bias_slow(cap, held_speed, mass, decay, normal_speed, resting)
        }
    }
    #[cold]
    #[inline(never)]
    fn contact_bias_slow(
        self,
        cap: F,
        held_speed: F,
        mass: F,
        decay: F,
        normal_speed: F,
        (resting_speed, swept): (F, M),
    ) -> F {
        F([
            crate::math::contact_bias(
                self.0[0],
                cap.0[0],
                held_speed.0[0],
                mass.0[0],
                decay.0[0],
                normal_speed.0[0],
                (resting_speed.0[0], swept[0] != 0),
            ),
            crate::math::contact_bias(
                self.0[1],
                cap.0[1],
                held_speed.0[1],
                mass.0[1],
                decay.0[1],
                normal_speed.0[1],
                (resting_speed.0[1], swept[1] != 0),
            ),
            crate::math::contact_bias(
                self.0[2],
                cap.0[2],
                held_speed.0[2],
                mass.0[2],
                decay.0[2],
                normal_speed.0[2],
                (resting_speed.0[2], swept[2] != 0),
            ),
            crate::math::contact_bias(
                self.0[3],
                cap.0[3],
                held_speed.0[3],
                mass.0[3],
                decay.0[3],
                normal_speed.0[3],
                (resting_speed.0[3], swept[3] != 0),
            ),
        ])
    }
    #[inline(always)]
    pub const fn splat(x: f32) -> F {
        F([x; L])
    }
    #[inline(always)]
    pub fn gt(self, o: F) -> M {
        [
            u32::from(self.0[0] > o.0[0]).wrapping_neg(),
            u32::from(self.0[1] > o.0[1]).wrapping_neg(),
            u32::from(self.0[2] > o.0[2]).wrapping_neg(),
            u32::from(self.0[3] > o.0[3]).wrapping_neg(),
        ]
    }
    #[inline(always)]
    pub fn ge(self, o: F) -> M {
        [
            u32::from(self.0[0] >= o.0[0]).wrapping_neg(),
            u32::from(self.0[1] >= o.0[1]).wrapping_neg(),
            u32::from(self.0[2] >= o.0[2]).wrapping_neg(),
            u32::from(self.0[3] >= o.0[3]).wrapping_neg(),
        ]
    }
    #[inline(always)]
    pub fn le(self, o: F) -> M {
        [
            u32::from(self.0[0] <= o.0[0]).wrapping_neg(),
            u32::from(self.0[1] <= o.0[1]).wrapping_neg(),
            u32::from(self.0[2] <= o.0[2]).wrapping_neg(),
            u32::from(self.0[3] <= o.0[3]).wrapping_neg(),
        ]
    }
    #[inline(always)]
    pub fn lt(self, o: F) -> M {
        [
            u32::from(self.0[0] < o.0[0]).wrapping_neg(),
            u32::from(self.0[1] < o.0[1]).wrapping_neg(),
            u32::from(self.0[2] < o.0[2]).wrapping_neg(),
            u32::from(self.0[3] < o.0[3]).wrapping_neg(),
        ]
    }
    #[inline(always)]
    pub fn eq(self, o: F) -> M {
        [
            u32::from(self.0[0] == o.0[0]).wrapping_neg(),
            u32::from(self.0[1] == o.0[1]).wrapping_neg(),
            u32::from(self.0[2] == o.0[2]).wrapping_neg(),
            u32::from(self.0[3] == o.0[3]).wrapping_neg(),
        ]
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
    F([
        f32::from_bits((a.0[0].to_bits() & m[0]) | (b.0[0].to_bits() & !m[0])),
        f32::from_bits((a.0[1].to_bits() & m[1]) | (b.0[1].to_bits() & !m[1])),
        f32::from_bits((a.0[2].to_bits() & m[2]) | (b.0[2].to_bits() & !m[2])),
        f32::from_bits((a.0[3].to_bits() & m[3]) | (b.0[3].to_bits() & !m[3])),
    ])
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
