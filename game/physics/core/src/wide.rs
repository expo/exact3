//! Wide intermediates for spatial geometry and rotating a central inertia.
use exact_game_math::{Quat, Vec3};
use std::ops::{Add, Div, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point(pub [f64; 3]);

impl From<Vec3> for Point {
    #[inline(always)]
    fn from(v: Vec3) -> Self {
        Self([v.x.into(), v.y.into(), v.z.into()])
    }
}

impl Add for Point {
    type Output = Self;

    #[inline(always)]
    fn add(self, other: Self) -> Self {
        Self([
            self.0[0] + other.0[0],
            self.0[1] + other.0[1],
            self.0[2] + other.0[2],
        ])
    }
}

impl Sub for Point {
    type Output = Self;

    #[inline(always)]
    fn sub(self, other: Self) -> Self {
        Self([
            self.0[0] - other.0[0],
            self.0[1] - other.0[1],
            self.0[2] - other.0[2],
        ])
    }
}

impl Neg for Point {
    type Output = Self;

    #[inline(always)]
    fn neg(self) -> Self {
        Self([-self.0[0], -self.0[1], -self.0[2]])
    }
}

impl Mul<f64> for Point {
    type Output = Self;

    #[inline(always)]
    fn mul(self, scalar: f64) -> Self {
        Self([self.0[0] * scalar, self.0[1] * scalar, self.0[2] * scalar])
    }
}

impl Div<f64> for Point {
    type Output = Self;

    #[inline(always)]
    fn div(self, scalar: f64) -> Self {
        Self([self.0[0] / scalar, self.0[1] / scalar, self.0[2] / scalar])
    }
}

/// A binary32 rotation applied in binary64, so that a translation added
/// afterwards loses nothing of the turned point.
#[inline]
pub fn turn(q: Quat, v: Point) -> Point {
    if q == Quat::IDENTITY {
        return Point([v.0[0] + 0., v.0[1] + 0., v.0[2] + 0.]);
    }
    let u = Point([f64::from(q.x), f64::from(q.y), f64::from(q.z)]);
    let t = u.cross(v) * 2.;
    v + t * f64::from(q.w) + u.cross(t)
}

// Rotate by the unit representative of the stored quaternion. Applying R and
// its transpose in succession must not stretch a thin body's momentum.
#[inline]
pub fn rotate_unit(q: Quat, v: Point) -> Point {
    if q == Quat::IDENTITY {
        return Point([v.0[0] + 0., v.0[1] + 0., v.0[2] + 0.]);
    }
    let u = Point([f64::from(q.x), f64::from(q.y), f64::from(q.z)]);
    let s = f64::from(q.w);
    let t = u.cross(v);
    v + (t * s + u.cross(t)) * (2. / (s * s + u.dot(u)))
}

/// Integrate the centre-of-mass displacement in the root's neighbourhood.
/// Subtracting a large mass offset from an already rounded world centre
/// would move the material even on a zero-length flight.
pub fn advance_origin(
    start: exact_game_math::Pose,
    end: Quat,
    centre: Vec3,
    v: Vec3,
    h: f32,
) -> Vec3 {
    if centre == Vec3::ZERO || start.rotation == end {
        return start.translation + v * h;
    }
    let offset = Point::from(centre);
    let rotation = rotate_unit(start.rotation, offset) - rotate_unit(end, offset);
    (Point::from(start.translation) + (Point::from(v) * f64::from(h) + rotation)).to_vec()
}

/// Difference from the closest point on the finite segment. Form the
/// difference before rounding either large world coordinate.
pub fn from_segment(p: Vec3, [a, b]: [Vec3; 2]) -> Vec3 {
    let d = Point::from(b) - Point::from(a);
    let r = Point::from(p) - Point::from(a);
    // A quotient that is not a number reads 0: `max` then `min` returns the bound,
    // where `clamp` would keep it.
    #[allow(clippy::manual_clamp)]
    let t = if d == Point::ZERO {
        0.
    } else {
        (r.dot(d) / d.dot(d)).max(0.).min(1.)
    };
    (r - d * t).to_vec()
}

/// A support direction in a body's local frame with its translation projected
/// relative to the same origin as the other part. Products and differences
/// are formed before rounding the result to a simulation scalar.
pub struct SupportAxis {
    pub direction: Point,
    pub offset: f64,
    pub length: f64,
}

impl SupportAxis {
    #[inline]
    pub fn new(pose: exact_game_math::Pose, origin: Vec3, normal: impl Into<Point>) -> Self {
        let n = normal.into();
        Self {
            direction: rotate_unit(pose.rotation.inverse(), n),
            offset: (Point::from(pose.translation) - Point::from(origin)).dot(n),
            length: n.length(),
        }
    }
    /// Express a root-local plane in the collider's authored frame.
    #[inline]
    pub fn through(mut self, local: exact_game_math::Pose) -> Self {
        self.offset += self.direction.dot(local.translation.into());
        self.direction = rotate_unit(local.rotation.inverse(), self.direction);
        self
    }
}

pub fn lower(value: f64) -> f32 {
    let rounded = value as f32;
    if f64::from(rounded) > value {
        rounded.next_down()
    } else {
        rounded
    }
}

/// A root placement in the frame of a moving prescription.
#[derive(Clone, Copy)]
pub struct Anchor {
    pub offset: Point,
    pub translating: bool,
    pub rotation: Quat,
    pub owner_rotation: Quat,
    pub at: f32,
    pub round: bool,
    pub normal: Point,
    pub gap: f64,
    pub depth: f32,
}
impl Anchor {
    pub fn new(
        owner: exact_game_math::Pose,
        mobile: exact_game_math::Pose,
        at: f32,
        round: bool,
        translating: bool,
    ) -> Self {
        let offset = Point::from(mobile.translation) - owner.translation.into();
        Self {
            offset: if translating {
                offset
            } else {
                rotate_unit(owner.rotation.inverse(), offset)
            },
            translating,
            rotation: mobile.rotation,
            owner_rotation: owner.rotation,
            at,
            round,
            normal: Point::ZERO,
            gap: 0.,
            depth: 0.,
        }
    }
    pub fn principal(self_axis: Point) -> Point {
        let mut a = Point::ZERO;
        let mut i = 0;
        for j in 1..3 {
            if self_axis.0[j].abs() > self_axis.0[i].abs() {
                i = j;
            }
        }
        a.0[i] = self_axis.0[i].signum();
        a
    }
    pub fn position(self, owner: exact_game_math::Pose) -> Vec3 {
        let n = rotate_unit(owner.rotation, self.normal);
        let ideal = Point::from(owner.translation)
            + if self.translating {
                self.offset
            } else {
                rotate_unit(owner.rotation, self.offset)
            };
        let depth = f64::from(self.depth);
        let nearest = ideal.to_vec();
        let excess = |d: f64| {
            let gap = self.gap + d;
            (self.gap.min(-depth) - gap)
                .max(gap - self.gap.max(depth))
                .max(0.)
        };
        if excess((Point::from(nearest) - ideal).dot(n)) == 0. {
            return nearest;
        }
        // Place the root on the closest corner of the world grid within
        // the contact band. A moving support can turn through a coarse cell.
        let target = ideal;
        let mut best = (f64::INFINITY, f64::INFINITY);
        let mut point = nearest;
        for mask in 0..8 {
            let q = Point(std::array::from_fn(|i| {
                f64::from(if mask & (1 << i) == 0 {
                    lower(target.0[i])
                } else {
                    -lower(-target.0[i])
                })
            }));
            let score = (excess((q - target).dot(n)), (q - target).length_squared());
            if score < best {
                best = score;
                point = q.to_vec();
            }
        }
        point
    }
    pub fn orientation(self, owner: Quat) -> Quat {
        if owner == self.owner_rotation {
            self.rotation
        } else {
            ((owner * self.owner_rotation.inverse()) * self.rotation).normalize()
        }
    }
}

impl Point {
    pub const ZERO: Self = Self([0.; 3]);

    #[inline(always)]
    pub fn dot(self, other: Self) -> f64 {
        let [x, y, z] = self.0;
        let [a, b, c] = other.0;
        x * a + y * b + z * c
    }

    #[inline(always)]
    pub fn cross(self, other: Self) -> Self {
        let [x, y, z] = self.0;
        let [a, b, c] = other.0;
        Self([y * c - z * b, z * a - x * c, x * b - y * a])
    }

    #[inline(always)]
    pub fn length_squared(self) -> f64 {
        self.dot(self)
    }

    #[inline(always)]
    pub fn length(self) -> f64 {
        self.length_squared().sqrt()
    }

    #[inline(always)]
    pub fn unit(self) -> Self {
        let length = self.length();
        if length == 0. {
            Self::ZERO
        } else {
            self / length
        }
    }

    #[inline(always)]
    pub fn to_vec(self) -> Vec3 {
        let [x, y, z] = self.0;
        Vec3::new(
            crate::norm_zero(x as f32),
            crate::norm_zero(y as f32),
            crate::norm_zero(z as f32),
        )
    }
}
