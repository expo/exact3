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

/// The rotation a stored quaternion stands for, in an orthonormal frame
/// (LLP 1188 D4): the quaternion itself where its squared length is within
/// 2^-21 of one, as integration and an authored axis and angle leave it, and
/// otherwise the quaternion divided by its length. A rotation of length `s`
/// turns a vector and scales it by up to `s^2`, so a shape placed by a
/// longer one would be larger than itself, and a frame read from it skewed.
#[inline]
pub fn orthonormal(q: Quat) -> Quat {
    let squared = q.dot(q);
    if (squared - 1.0).abs() <= 1.0 / (1 << 21) as f32 {
        q
    } else {
        q.normalize()
    }
}

#[inline]
pub fn tangent_2d(n: Vec2) -> Vec2 {
    Vec2::new(norm_zero(-n.y), norm_zero(n.x))
}

/// Cap the extra speed beyond the part of the bias balanced by the held
/// impulse while the normal speed is within the resting threshold (D2).
#[inline]
pub fn contact_bias(
    raw: f32,
    cap: f32,
    held_speed: f32,
    mass_scale: f32,
    impulse_scale: f32,
    normal_speed: f32,
    (resting_speed, swept): (f32, bool),
) -> f32 {
    if raw < -cap {
        let lift = if normal_speed.abs() <= resting_speed && mass_scale > 0. && impulse_scale > 0. {
            (impulse_scale * held_speed) / mass_scale
        } else {
            0.
        };
        let bound = -(cap + lift);
        if swept && raw < bound {
            -cap
        } else {
            raw.max(bound)
        }
    } else {
        raw
    }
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

/// The coefficients the solver uses for a joint over substep `h`, after checking
/// its frequency, rest length and damping ratio and that what it computes from
/// them is finite: the one check for the step and for `spawn_joint`.
pub fn joint_coefficients(
    h: f32,
    rest_length: f32,
    hertz: f32,
    damping_ratio: f32,
) -> Result<SoftCoeffs, StepError> {
    if !(0.0..=0.25 / h).contains(&hertz)
        || check_finite(rest_length)? < 0.
        || check_finite(damping_ratio)? < 0.
    {
        return Err(StepError::Invalid("joint"));
    }
    let soft = SoftCoeffs::compute(h, hertz, damping_ratio);
    match [soft.mass_scale, soft.impulse_scale, soft.bias_rate]
        .iter()
        .all(|v| v.is_finite())
    {
        true => Ok(soft),
        false => Err(StepError::Invalid("joint coefficients")),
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

/// Maximum sag relative to the endpoint chord, divided by the time fraction.
/// Rates and radii bound the motions of the convex cores about linear pivots.
#[doc(hidden)]
pub fn support_chord_error(
    dt: f32,
    distance: f32,
    speed: f32,
    frame_spin: f32,
    cores: [(f32, f32); 2],
) -> f32 {
    // Twice the centripetal bound also encloses angular acceleration from
    // normalized Euler quaternion integration. The frame core's rate is zero.
    let curve = 2. * frame_spin * (frame_spin * (distance + speed * dt) + speed)
        + cores
            .into_iter()
            .map(|(rate, radius)| 2. * rate * rate * radius)
            .sum::<f32>();
    0.5 * curve * dt * dt
}
