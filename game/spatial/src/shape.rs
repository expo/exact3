//! Boxes, and the arithmetic every query does with them.
//!
//! A box is placed in `f32`, as poses are. Every distance, comparison and ray is
//! computed in `f64` from the `f32` inputs: a product of two `f32` values is exact
//! there, a square of any finite `f32` neither overflows nor underflows, and IEEE
//! addition, multiplication, division and comparison give the same bits on
//! arm64, x86-64 and wasm32. The square root is computed in integers, and is
//! the one IEEE rounding gives ([`root`]).

use crate::search::SLACK;
use exact_game_core::math::{Pose, Vec3};

/// An axis-aligned box, by its least and its greatest corner. A point is a box
/// whose corners are equal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

/// A point or a direction in `f64`.
pub(crate) type Wide = [f64; 3];

/// A vector's component on an axis, counted from zero.
pub(crate) fn axis(v: Vec3, i: usize) -> f32 {
    [v.x, v.y, v.z][i]
}

/// `[f(0), f(1), f(2)]`, made in line: an array's `map` leaves a call.
#[inline(always)]
pub(crate) fn axes<T>(f: impl Fn(usize) -> T) -> [T; 3] {
    [f(0), f(1), f(2)]
}

/// A vector in `f64`, exactly.
pub(crate) fn wide(v: Vec3) -> Wide {
    widen([v.x, v.y, v.z])
}

/// Three `f32` in `f64`, exactly.
#[inline]
pub(crate) fn widen(v: [f32; 3]) -> Wide {
    axes(|i| f64::from(v[i]))
}

/// The columns of a pose's rotation and scale, as [`Quat::rotate`] turns each
/// axis, in `f64`.
///
/// [`Quat::rotate`]: exact_game_core::math::Quat::rotate
fn turned(pose: &Pose) -> [Wide; 3] {
    let q = pose.rotation;
    let (v, w, s) = (widen([q.x, q.y, q.z]), f64::from(q.w), wide(pose.scale));
    // `k` times the cross product: by 2 or 1, so exactly what scaling it after gives.
    let cross = |a: Wide, b: Wide, k: f64| {
        axes(|i| k * (a[(i + 1) % 3] * b[(i + 2) % 3] - a[(i + 2) % 3] * b[(i + 1) % 3]))
    };
    axes(|j| {
        let e = axes(|i| f64::from(u8::from(i == j)));
        let t = cross(v, e, 2.0);
        let c = cross(v, t, 1.0);
        axes(|i| (e[i] + w * t[i] + c[i]) * s[j])
    })
}

/// An `f64` as an `f32`: the nearest, or rounded up (`Some(true)`) or down.
fn toward(x: f64, up: Option<bool>) -> f32 {
    let f = x as f32;
    match up {
        Some(true) if f64::from(f) < x => f.next_up(),
        Some(false) if f64::from(f) > x => f.next_down(),
        _ => f,
    }
}

/// The largest magnitude among a vector's coordinates.
pub(crate) fn magnitude(v: Wide) -> f64 {
    v[0].abs().max(v[1].abs()).max(v[2].abs())
}

/// Whether every coordinate is finite.
pub(crate) fn finite(v: Vec3) -> bool {
    (0..3).all(|i| axis(v, i).is_finite())
}

/// The square root of a finite `x` of at least zero, correctly rounded as IEEE
/// rounds it: the root of `x`'s significand, scaled to 106 bits, in integers,
/// rounded to the nearest, and scaled back by half `x`'s exponent. The integer
/// root starts from the host's estimate and is made exact by comparing squares
/// in integers, so the estimate's bits never reach the answer: a host whose
/// estimate is off by a unit or two costs a step more, and gives the same root.
pub(crate) fn root(x: f64) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    let bits = x.to_bits();
    let (exponent, significand) = (
        ((bits >> 52) & 0x7ff) as i32 - 1075,
        bits & ((1 << 52) - 1) | 1 << 52,
    );
    let shift = 52 + (exponent & 1);
    let n = u128::from(significand) << shift;
    let m = significand as f64 * f64::from_bits((shift as u64 + 1023) << 52);
    // The root is below 2^54: through `u64`, the conversions are the host's.
    let mut r = u128::from(m.sqrt() as u64);
    while r * r > n {
        r -= 1;
    }
    while (r + 1) * (r + 1) <= n {
        r += 1;
    }
    if n - r * r > r {
        r += 1;
    }
    let half = (exponent - shift) / 2;
    r as u64 as f64 * f64::from_bits(((half + 1023) as u64) << 52)
}

/// A direction at length one, divided by its largest component first so that
/// no square of it overflows or underflows; `None` for a zero direction.
pub(crate) fn unit(direction: Vec3) -> Option<Wide> {
    let d = wide(direction);
    let big = magnitude(d);
    if big == 0.0 {
        return None;
    }
    let s = axes(|i| d[i] / big);
    let length = root(s[0] * s[0] + s[1] * s[1] + s[2] * s[2]);
    Some(axes(|i| s[i] / length))
}

/// Where a ray along `d` is inside the box from `lo` to `hi` within `max` of
/// its origin: from, to, and the axis of the face it enters through, if it
/// starts outside.
pub(crate) fn clip(
    lo: Wide,
    hi: Wide,
    o: Wide,
    d: Wide,
    max: f64,
) -> Option<(f64, f64, Option<usize>)> {
    let (mut enter, mut exit, mut face) = (0.0f64, max, None);
    for i in 0..3 {
        if d[i] == 0.0 {
            if o[i] < lo[i] || o[i] > hi[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo[i] - o[i]) / d[i], (hi[i] - o[i]) / d[i]);
        let (near, far) = if a <= b { (a, b) } else { (b, a) };
        if near > enter {
            (enter, face) = (near, Some(i));
        }
        exit = exit.min(far);
        if enter > exit {
            return None;
        }
    }
    Some((enter, exit, face))
}

/// The squares of the distances from a point to the nearest point of the box
/// from `lo` to `hi` (zero inside it) and to its farthest point. In `f32` under
/// its seed, which overflows and underflows.
#[inline]
pub(crate) fn reach(lo: &[f32; 3], hi: &[f32; 3], p: Wide, narrow: bool) -> (f64, f64) {
    let (mut near, mut far) = (0.0f64, 0.0f64);
    for i in 0..3 {
        if narrow {
            let (q, lo, hi) = (p[i] as f32, lo[i], hi[i]);
            let gap = if q < lo { lo - q } else { (q - hi).max(0.0) };
            let span = (q - lo).abs().max((hi - q).abs());
            near = (near as f32 + gap * gap) as f64;
            far = (far as f32 + span * span) as f64;
            continue;
        }
        let (lo, hi) = (f64::from(lo[i]), f64::from(hi[i]));
        let gap = (lo - p[i]).max(p[i] - hi).max(0.0);
        let span = (p[i] - lo).abs().max((hi - p[i]).abs());
        near += gap * gap;
        far += span * span;
    }
    (near, far)
}

/// The square of the distance from a point to the nearest point of the box
/// from `lo` to `hi`, as [`reach`] gives it.
#[inline]
pub(crate) fn gap(lo: &[f32; 3], hi: &[f32; 3], p: Wide, narrow: bool) -> f64 {
    if narrow {
        return reach(lo, hi, p, true).0;
    }
    let along = |i: usize| {
        (f64::from(lo[i]) - p[i])
            .max(p[i] - f64::from(hi[i]))
            .max(0.0)
    };
    let (x, y, z) = (along(0), along(1), along(2));
    x * x + y * y + z * z
}

/// The least box of `f32` corners outside which no box meets the ball of
/// `radius` about `c` by the test of [`gap`]: that test keeps a box only where
/// each axis's gap, rounded, is at most the radius, so each of its sides is
/// within the radius of the centre, give or take `f64` rounding, which the
/// box's margin of 2^-40 of the magnitudes covers many times over. A box this
/// box does not meet is refused without the test. Under its seed (`tight`),
/// the box has no margin and is rounded inward.
pub(crate) fn ball(c: Wide, radius: f64, tight: bool) -> ([f32; 3], [f32; 3]) {
    let margin = (magnitude(c) + radius) * SLACK * f64::from(u8::from(!tight));
    let lo = axes(|i| toward(c[i] - radius - margin, Some(tight)));
    let hi = axes(|i| toward(c[i] + radius + margin, Some(!tight)));
    (lo, hi)
}

/// Whether two boxes, by their corners, share a point; touching faces share
/// one.
#[inline]
pub(crate) fn meet(lo: &[f32; 3], hi: &[f32; 3], (blo, bhi): (&[f32; 3], &[f32; 3])) -> bool {
    let axis = |i: usize| (lo[i] <= bhi[i]) & (blo[i] <= hi[i]);
    axis(0) & axis(1) & axis(2)
}

/// How a box's corners are made `f32`: outward where the `f64` corner is not
/// an `f32`, as the index does; or, for a check to refuse, to the nearest, or
/// one step outward past a pad of 2^-40 of the magnitudes.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    Outward,
    Nearest,
    Padded,
}

impl Aabb {
    /// The smallest box of `f32` corners that contains the box of half extents
    /// `half` about an entity's origin placed by its world pose, as computed in
    /// `f64` from the `f32` inputs: placed by `matrix` where the pose step keeps
    /// one (a chain whose product shears), else by `pose`, turned as
    /// [`Quat::rotate`] turns. A corner is rounded outward only where it is not
    /// an `f32`, so an exact one (a point, an unturned box) is kept as it is,
    /// and a box rebuilt from its own corners is the same box.
    ///
    /// [`Quat::rotate`]: exact_game_core::math::Quat::rotate
    pub fn of(pose: &Pose, matrix: Option<&[[f32; 4]; 4]>, half: Vec3) -> Aabb {
        Aabb::placed(pose, matrix, Vec3::ZERO, half, Round::Outward)
    }

    /// [`Aabb::of`] for a box about the point `offset` of the entity's space.
    pub fn of_offset(
        pose: &Pose,
        matrix: Option<&[[f32; 4]; 4]>,
        offset: Vec3,
        half: Vec3,
    ) -> Aabb {
        Aabb::placed(pose, matrix, offset, half, Round::Outward)
    }

    /// [`Aabb::of_offset`], its corners made `f32` as `round` says.
    #[doc(hidden)]
    pub fn placed(
        pose: &Pose,
        matrix: Option<&[[f32; 4]; 4]>,
        offset: Vec3,
        half: Vec3,
        round: Round,
    ) -> Aabb {
        let p = pose.translation;
        let (columns, t) = match matrix {
            Some(m) => (axes(|j| axes(|i| f64::from(m[j][i]))), m[3]),
            None => (turned(pose), [p.x, p.y, p.z, 1.0]),
        };
        let (o, h) = (wide(offset), wide(half));
        let (mut min, mut max) = ([0.0f32; 3], [0.0f32; 3]);
        let side = |up| (round != Round::Nearest).then_some(up);
        for i in 0..3 {
            let (t, part) = (f64::from(t[i]), |v: Wide, j: usize| columns[j][i] * v[j]);
            let moved = (0..3).map(|j| part(o, j)).sum::<f64>();
            let at = if offset == Vec3::ZERO { t } else { t + moved };
            let reach = (0..3).map(|j| part(h, j).abs()).sum::<f64>();
            let pad = match round {
                Round::Padded => (at.abs() + reach) * SLACK,
                _ => 0.0,
            };
            min[i] = toward(at - reach - pad, side(false));
            max[i] = toward(at + reach + pad, side(true));
        }
        Aabb {
            min: Vec3::new(min[0], min[1], min[2]),
            max: Vec3::new(max[0], max[1], max[2]),
        }
    }

    /// Whether the two boxes share a point; touching faces share one.
    #[inline]
    pub fn intersects(&self, other: &Aabb) -> bool {
        (0..3).all(|i| {
            axis(self.min, i) <= axis(other.max, i) && axis(other.min, i) <= axis(self.max, i)
        })
    }

    /// Whether this box encloses both corners of the other box.
    #[inline]
    pub fn contains(&self, other: &Aabb) -> bool {
        (0..3).all(|i| {
            axis(self.min, i) <= axis(other.min, i) && axis(self.max, i) >= axis(other.max, i)
        })
    }

    /// The box's corners in `f64`.
    pub(crate) fn wide(&self) -> (Wide, Wide) {
        (wide(self.min), wide(self.max))
    }

    /// Whether every coordinate is finite.
    pub(crate) fn finite(&self) -> bool {
        finite(self.min) && finite(self.max)
    }

    /// The box's six coordinates as bits, which a comparison of two indexes uses.
    pub(crate) fn bits(&self) -> [u32; 6] {
        let (a, b) = (self.min, self.max);
        [a.x, a.y, a.z, b.x, b.y, b.z].map(f32::to_bits)
    }
}

#[cfg(test)]
mod tests {
    /// The root by the integer square root of the scaled significand alone.
    fn slow(x: f64) -> f64 {
        let bits = x.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32 - 1075;
        let shift = 52 + (exponent & 1);
        let n = u128::from(bits & ((1 << 52) - 1) | 1 << 52) << shift;
        let mut r = n.isqrt();
        if n - r * r > r {
            r += 1;
        }
        r as f64 * f64::from_bits((((exponent - shift) / 2 + 1023) as u64) << 52)
    }

    #[test]
    fn the_root_is_the_integer_root() {
        let mut z = 1u64;
        for i in 0..200_000u64 {
            z = z
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let exponent = (z >> 52) % 1600 + 200;
            let x = f64::from_bits(exponent << 52 | z >> 12 ^ i);
            let edge = [1.0, 2.0, 4.0 - f64::EPSILON, f64::MAX, f64::MIN_POSITIVE];
            for x in [x, edge[(i % 5) as usize]] {
                assert_eq!(super::root(x).to_bits(), slow(x).to_bits(), "{x:e}");
            }
        }
    }
}
