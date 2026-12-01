//! Binary64 coordinates handed to a binary32 solver: each rounded once.

use crate::{Fault, Faults};

/// The binary32 number nearest `v`, ties to even, with one zero. `None`
/// where `v` is not finite or its nearest binary32 number is not.
pub(crate) fn nearest(v: f64, faults: Faults) -> Option<f32> {
    let r = if faults.has(Fault::Truncated) {
        toward_zero(v)
    } else {
        v as f32
    };
    r.is_finite().then_some(if r == 0. { 0. } else { r })
}

/// `v` cut toward zero: a rounding a check refuses.
fn toward_zero(v: f64) -> f32 {
    let r = v as f32;
    if f64::from(r).abs() > v.abs() {
        f32::from_bits(r.to_bits() - 1)
    } else {
        r
    }
}

/// The least binary32 number at or above `v`, and one further: a bound that
/// still holds after the rounding of the arithmetic that made `v`.
/// A `v` past every binary32 number is the infinity its side of them.
pub(crate) fn above(v: f64) -> f32 {
    let r = v as f32;
    match r.is_finite() {
        true => next(if f64::from(r) < v { next(r) } else { r }),
        false => r,
    }
}

/// The greatest binary32 number at or below `v`, and one further.
pub(crate) fn below(v: f64) -> f32 {
    -above(-v)
}

/// The next binary32 number above a finite `v`; past the largest is infinity.
fn next(v: f32) -> f32 {
    if v == 0. {
        f32::from_bits(1)
    } else if v > 0. {
        f32::from_bits(v.to_bits() + 1)
    } else {
        f32::from_bits(v.to_bits() - 1)
    }
}
