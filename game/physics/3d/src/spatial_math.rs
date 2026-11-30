//! The spatial tier's own arithmetic (LLP 1188 D3), under the same order rules
//! as the shared core's.
use super::*;
use exact_game_math::Quat;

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

/// Entries in xx, yy, zz, xy, xz, yz order.
pub type Mat3Sym = [f32; 6];

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline)]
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

#[cfg(test)]
#[path = "../tests/unit/spatial_math.rs"]
mod spatial_math_tests;
