//! Binary32 operations shared by the two dimensions (LLP 1188 D2, D3).
use crate::StepError;
use core::hint::black_box;
use exact_game_math::{floor, sqrt, Pose, Quat, Vec2, Vec3};

#[inline]
pub fn norm_zero(x: f32) -> f32 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

#[inline]
pub fn det_min(a: f32, b: f32) -> f32 {
    assert!(!a.is_nan() && !b.is_nan());
    norm_zero(if a < b { a } else { b })
}

#[inline]
pub fn det_max(a: f32, b: f32) -> f32 {
    assert!(!a.is_nan() && !b.is_nan());
    norm_zero(if a > b { a } else { b })
}

/// `f32::clamp` for bounds known ordered, without its bound check, whose message
/// formats floats and would link float formatting into a module. Either zero
/// result is `+0.0` (D3).
#[inline]
pub fn clamp_ordered(x: f32, low: f32, high: f32) -> f32 {
    norm_zero(if x < low {
        low
    } else if x > high {
        high
    } else {
        x
    })
}

pub fn det_clamp(x: f32, low: f32, high: f32) -> f32 {
    assert!(low <= high);
    det_min(det_max(x, low), high)
}

#[inline]
pub fn check_finite(x: f32) -> Result<f32, StepError> {
    if x.is_finite() {
        Ok(norm_zero(x))
    } else {
        Err(StepError::Invalid("nonfinite scalar"))
    }
}

#[inline]
pub fn check_vec2(v: Vec2) -> Result<Vec2, StepError> {
    Ok(Vec2::new(check_finite(v.x)?, check_finite(v.y)?))
}

#[inline]
pub fn check_vec3(v: Vec3) -> Result<Vec3, StepError> {
    Ok(Vec3::new(
        check_finite(v.x)?,
        check_finite(v.y)?,
        check_finite(v.z)?,
    ))
}

pub fn check_pose(p: Pose) -> Result<Pose, StepError> {
    Ok(Pose {
        translation: check_vec3(p.translation)?,
        rotation: canonical_quat(p.rotation)?,
        scale: check_vec3(p.scale)?,
    })
}

pub fn check_subnormals() -> Result<(), StepError> {
    let output = black_box(f32::MIN_POSITIVE) * black_box(0.5);
    let input = black_box(f32::from_bits(0x0040_0000)) * black_box(2.0);
    if output.to_bits() == 0 || input.to_bits() != f32::MIN_POSITIVE.to_bits() {
        Err(StepError::SubnormalEnvironment)
    } else {
        Ok(())
    }
}

#[inline]
pub fn canonical_quat(q: Quat) -> Result<Quat, StepError> {
    let components = [q.w, q.x, q.y, q.z];
    if !components.iter().all(|x| x.is_finite()) {
        return Err(StepError::Invalid("quaternion"));
    }
    let first = components.into_iter().find(|&x| x != 0.0);
    let sign = if first.is_some_and(|x| x < 0.0) {
        -1.0
    } else {
        1.0
    };
    Ok(Quat {
        w: norm_zero(sign * q.w),
        x: norm_zero(sign * q.x),
        y: norm_zero(sign * q.y),
        z: norm_zero(sign * q.z),
    })
}

pub fn integrate_quat(q: Quat, omega: Vec3, dt: f32) -> Result<Quat, StepError> {
    let spin = omega * (0.5 * dt);
    let delta = Quat {
        w: 0.0,
        x: spin.x,
        y: spin.y,
        z: spin.z,
    } * q;
    let next = Quat {
        w: q.w + delta.w,
        x: q.x + delta.x,
        y: q.y + delta.y,
        z: q.z + delta.z,
    };
    let length = next.length();
    if length == 0.0 || !length.is_finite() {
        return Err(StepError::Invalid("quaternion"));
    }
    canonical_quat(Quat {
        w: next.w / length,
        x: next.x / length,
        y: next.y / length,
        z: next.z / length,
    })
}

#[inline]
pub fn tangent_2d(n: Vec2) -> Vec2 {
    Vec2::new(norm_zero(-n.y), norm_zero(n.x))
}

#[inline]
fn canonical_vec(v: Vec3) -> Vec3 {
    Vec3::new(norm_zero(v.x), norm_zero(v.y), norm_zero(v.z))
}

#[inline]
pub fn tangent_basis_3d(n: Vec3) -> (Vec3, Vec3) {
    let (x, y, z) = (n.x.abs(), n.y.abs(), n.z.abs());
    let axis = if x <= y && x <= z {
        Vec3::X
    } else if y <= z {
        Vec3::Y
    } else {
        Vec3::Z
    };
    let first = canonical_vec(axis.cross(n).normalize_or_zero());
    (first, canonical_vec(n.cross(first)))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoftCoeffs {
    pub mass_scale: f32,
    pub impulse_scale: f32,
    pub bias_rate: f32,
}

impl SoftCoeffs {
    pub const HARD: Self = Self {
        mass_scale: 1.0,
        impulse_scale: 0.0,
        bias_rate: 0.0,
    };

    pub fn compute(h: f32, hertz: f32, damping_ratio: f32) -> Self {
        if hertz == 0.0 {
            return Self::HARD;
        }
        let omega = (2.0 * core::f32::consts::PI) * hertz;
        let a = (2.0 * damping_ratio) + (h * omega);
        let b = (h * omega) * a;
        Self {
            mass_scale: b / (1.0 + b),
            impulse_scale: 1.0 / (1.0 + b),
            bias_rate: omega / a,
        }
    }
}

/// The substep rotation around a unit axis.
#[inline]
pub fn rotation_about_axis(axis: Vec3, angle: f32) -> Quat {
    let half = angle * 0.5;
    if half.abs() <= 1. / 4096. {
        // On this interval binary32 rounds the sine to its input and the cosine to one.
        Quat {
            x: axis.x * half,
            y: axis.y * half,
            z: axis.z * half,
            w: 1.,
        }
    } else {
        Quat::from_axis_angle(axis, angle)
    }
}

/// Entries in xx, yy, zz, xy, xz, yz order.
pub type Mat3Sym = [f32; 6];

#[inline]
pub fn mul_vec([xx, yy, zz, xy, xz, yz]: Mat3Sym, v: Vec3) -> Vec3 {
    canonical_vec(Vec3::new(
        Vec3::new(xx, xy, xz).dot(v),
        Vec3::new(xy, yy, yz).dot(v),
        Vec3::new(xz, yz, zz).dot(v),
    ))
}

#[inline]
pub fn world_inv_inertia(q: Quat, local: Mat3Sym) -> Mat3Sym {
    let [x, y, z] = [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| q.rotate(axis));
    let rows = [
        Vec3::new(x.x, y.x, z.x),
        Vec3::new(x.y, y.y, z.y),
        Vec3::new(x.z, y.z, z.z),
    ];
    // Row i of R * I, then column j of transpose(R).
    let ri = rows.map(|row| mul_vec(local, row));
    let entry = |i: usize, j: usize| ri[i].dot(rows[j]);
    let symmetric = |i, j| {
        let (a, b) = (entry(i, j), entry(j, i));
        if a == b {
            a
        } else {
            (0.5 * a) + (0.5 * b)
        }
    };
    [
        entry(0, 0),
        entry(1, 1),
        entry(2, 2),
        symmetric(0, 1),
        symmetric(0, 2),
        symmetric(1, 2),
    ]
    .map(norm_zero)
}

/// Solve K * delta = rhs. Callers supply the negated tangent velocities.
#[inline]
pub fn solve_2x2_friction(k00: f32, k01: f32, k11: f32, rhs0: f32, rhs1: f32) -> (f32, f32) {
    let product = k00 * k11;
    let det = product - (k01 * k01);
    let (x, y) = if k00 > 0.0 && k11 > 0.0 && det > 1e-6 * product {
        (
            ((k11 * rhs0) - (k01 * rhs1)) / det,
            ((k00 * rhs1) - (k01 * rhs0)) / det,
        )
    } else if k00 >= k11 && k00 > 0.0 {
        (rhs0 / k00, 0.0)
    } else if k11 > 0.0 {
        (0.0, rhs1 / k11)
    } else {
        (0.0, 0.0)
    };
    (norm_zero(x), norm_zero(y))
}

pub fn gravity_bucket(pos: Vec3, gravity_dir: Vec3, inv_cell: f32) -> Result<i32, StepError> {
    let p = check_vec3(pos)?;
    let g = check_vec3(gravity_dir)?;
    if check_finite(inv_cell)? <= 0.0 {
        return Err(StepError::Invalid("inverse cell width"));
    }
    if g == Vec3::ZERO {
        return Ok(0);
    }
    let (v, direction) = if g.x.abs() >= g.y.abs() && g.x.abs() >= g.z.abs() {
        (p.x, g.x)
    } else if g.y.abs() >= g.z.abs() {
        (p.y, g.y)
    } else {
        (p.z, g.z)
    };
    let height = if direction > 0.0 { -v } else { v };
    let bucket = floor(height * inv_cell);
    // The positive endpoint is exclusive because i32::MAX rounds to 2^31 in binary32.
    if !(-2147483648.0..2147483648.0).contains(&bucket) {
        return Err(StepError::Overflow("gravity bucket"));
    }
    Ok(bucket as i32)
}

#[inline]
pub fn combine_friction(a: f32, b: f32) -> f32 {
    norm_zero(sqrt(a * b))
}

#[inline]
pub fn combine_restitution(a: f32, b: f32) -> f32 {
    det_max(a, b)
}
