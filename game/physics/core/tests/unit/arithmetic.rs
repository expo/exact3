use crate::{math::*, StepError};
use core::hint::black_box;
use exact_game_math::{Pose, Quat, Vec2, Vec3};

#[test]
fn arithmetic_preserves_subnormal_operands_and_results() {
    assert_eq!(check_subnormals(), Ok(()));
}

#[test]
fn matrix_product_does_not_contract_multiply_add() {
    let a = black_box(1.0f32 + f32::EPSILON);
    let b = black_box(1.0f32 - f32::EPSILON);
    let c = black_box(-1.0f32);
    let v = mul_vec([a, 0., 0., 1., 0., 0.], Vec3::new(b, c, 0.));
    assert_eq!(v.x.to_bits(), 0);
}

#[test]
fn zero_is_positive_at_numeric_boundaries() {
    for (a, b) in [(-0., 0.), (0., -0.), (-0., -0.)] {
        for z in [
            norm_zero(a),
            det_min(a, b),
            det_max(a, b),
            det_clamp(a, b, b),
            clamp_ordered(a, -1., 1.),
            clamp_ordered(a, a, b),
            check_finite(a).unwrap(),
            combine_friction(a, 1.),
            combine_restitution(a, b),
        ] {
            assert_eq!(z.to_bits(), 0);
        }
    }
    assert_eq!(check_vec2(Vec2::new(-0., 1.)).unwrap().x.to_bits(), 0);
    let mut p = Pose::IDENTITY;
    p.translation.y = -0.;
    assert_eq!(check_pose(p).unwrap().translation.y.to_bits(), 0);
    p.rotation.z = f32::INFINITY;
    assert!(check_pose(p).is_err());
    assert!(check_vec3(Vec3::new(0., f32::NAN, 1.)).is_err());
    assert!(check_finite(f32::NEG_INFINITY).is_err());
    assert!(std::panic::catch_unwind(|| det_min(1., f32::NAN)).is_err());
    assert!(std::panic::catch_unwind(|| det_max(f32::NAN, 1.)).is_err());
    assert_eq!(combine_friction(0.25, 1.), 0.5);
    assert_eq!(combine_restitution(0.25, 0.75), 0.75);
}

#[test]
fn basis_ties_follow_axis_order_and_are_right_handed() {
    assert_eq!(tangent_2d(Vec2::X), Vec2::Y);
    assert_eq!(tangent_2d(Vec2::X).x.to_bits(), 0);
    assert_eq!(tangent_basis_3d(Vec3::X), (-Vec3::Z, Vec3::Y));
    assert_eq!(tangent_basis_3d(Vec3::Z), (-Vec3::Y, Vec3::X));
    for (normal, axis) in [
        (Vec3::ONE, Vec3::X),
        (Vec3::new(2., 1., 1.), Vec3::Y),
        (Vec3::new(-2., 3., -1.), Vec3::Z),
    ] {
        let n = normal.normalize_or_zero();
        let (t1, t2) = tangent_basis_3d(n);
        assert_eq!(t1, axis.cross(n).normalize_or_zero());
        assert_eq!(t2, n.cross(t1));
        assert!(t1.cross(t2).dot(n) > 0.999999);
    }
}

#[test]
fn soft_coefficients_match_the_binary32_vector_and_loaded_equilibrium() {
    let h = (1.0 / 60.0) / 4.;
    let f = 30.;
    let coeffs = SoftCoeffs::compute(h, f, 1.);
    assert_eq!(
        [coeffs.mass_scale, coeffs.impulse_scale, coeffs.bias_rate].map(f32::to_bits),
        [0x3f2f_b0a2, 0x3ea0_9ebc, 0x4287_5873]
    );
    for damping in [0., 0.5, 1., 7.] {
        let c = SoftCoeffs::compute(h, f, damping);
        let (k, load, slop) = (2., 1080., 0.005);
        let j = h * load;
        let bias_at_rest = -k * j * c.impulse_scale / c.mass_scale;
        let separation = bias_at_rest / c.bias_rate - slop;
        let omega = (2. * core::f32::consts::PI) * f;
        let compression = k * load / (omega * omega);
        assert!((-(separation + slop) - compression).abs() < 2e-8);
    }
    assert_eq!(SoftCoeffs::compute(h, 0., 1.), SoftCoeffs::HARD);
    assert_eq!(SoftCoeffs::HARD.mass_scale, 1.);
    assert_eq!(SoftCoeffs::HARD.impulse_scale, 0.);
}

#[test]
fn quaternion_drift_uses_world_spin_and_canonical_half_turns() {
    let q = Quat {
        w: -0.,
        x: -1.,
        y: 0.,
        z: -0.,
    };
    let canonical = canonical_quat(q).unwrap();
    assert_eq!(
        [canonical.w, canonical.x, canonical.y, canonical.z].map(f32::to_bits),
        [0, 0x3f80_0000, 0, 0]
    );
    let drift = integrate_quat(q, Vec3::Y, 1.).unwrap();
    assert_eq!(
        [drift.w, drift.x, drift.y, drift.z].map(f32::to_bits),
        [0, 0x3f64_f92e, 0, 0xbee4_f92e]
    );
    assert_eq!(drift, integrate_quat(canonical, Vec3::Y, 1.).unwrap());
    for q in [
        Quat {
            w: 0.,
            x: -0.,
            y: -2.,
            z: 3.,
        },
        Quat {
            w: -0.,
            x: 0.,
            y: 0.,
            z: -1.,
        },
    ] {
        let c = canonical_quat(q).unwrap();
        assert!([c.w, c.x, c.y, c.z].into_iter().find(|&x| x != 0.).unwrap() > 0.);
    }
}

#[test]
fn nonfinite_and_zero_length_quaternion_drift_are_refused() {
    let error = Err(StepError::Invalid("quaternion"));
    assert_eq!(
        canonical_quat(Quat {
            w: f32::NAN,
            ..Quat::IDENTITY
        }),
        error
    );
    assert_eq!(
        integrate_quat(
            Quat {
                w: 0.,
                ..Quat::IDENTITY
            },
            Vec3::ZERO,
            1.
        ),
        error
    );
    assert_eq!(
        integrate_quat(Quat::IDENTITY, Vec3::X * f32::MAX, 1.),
        error
    );
}

#[test]
fn rotated_inverse_inertia_transforms_each_axis_and_preserves_isotropy() {
    let local = [2., 3., 5., -0.25, 0.5, 0.75];
    assert_eq!(world_inv_inertia(Quat::IDENTITY, local), local);
    let half_turn = Quat {
        w: 0.,
        x: 0.,
        y: 0.,
        z: 1.,
    };
    assert_eq!(
        world_inv_inertia(half_turn, local),
        [2., 3., 5., -0.25, -0.5, -0.75]
    );
    let q = Quat::from_axis_angle(Vec3::new(1., -2., 3.).normalize_or_zero(), 1.7);
    let world = world_inv_inertia(q, local);
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        assert!((mul_vec(world, q.rotate(axis)) - q.rotate(mul_vec(local, axis))).length() < 3e-6);
    }
    let iso = [3., 3., 3., 0., 0., 0.];
    for (a, b) in world_inv_inertia(q, iso).into_iter().zip(iso) {
        assert!((a - b).abs() < 2e-6);
    }
}

#[test]
fn coupled_friction_and_singular_fallbacks() {
    assert_eq!(solve_2x2_friction(2., 1., 3., 5., 5.), (2., 1.));
    assert_eq!(solve_2x2_friction(2., 2., 2., -4., 6.), (-2., 0.));
    assert_eq!(solve_2x2_friction(1., 2., 4., -4., 6.), (0., 1.5));
    assert_eq!(solve_2x2_friction(0., 0., 0., 1., 1.), (0., 0.));
    // Numerator first: the reciprocal of this block's determinant, 2^132, is not finite.
    let k = f32::from_bits(61 << 23);
    assert_eq!(solve_2x2_friction(k, 0., k, k, 2. * k), (1., 2.));
    // Seed: the reciprocal-first form gives a NaN coefficient on the same block.
    let r = std::hint::black_box(k * k).recip();
    assert!(r.is_infinite() && (-0f32 * r).is_nan());
    assert_eq!(
        solve_2x2_friction(1., f32::from_bits(1f32.to_bits() - 1), 1., 1., 2.),
        (1., 0.)
    );
}

#[test]
fn gravity_buckets_floor_signed_heights_with_checked_i32_endpoints() {
    let p = Vec3::new(-0.1, 3., 5.);
    assert_eq!(gravity_bucket(p, Vec3::ZERO, 4.), Ok(0));
    assert_eq!(gravity_bucket(p, Vec3::new(-1., 1., -1.), 4.), Ok(-1));
    assert_eq!(gravity_bucket(p, Vec3::new(0., 1., -1.), 4.), Ok(-12));
    assert_eq!(gravity_bucket(p, -Vec3::Z, 4.), Ok(20));
    let bucket = |x| gravity_bucket(Vec3::new(x, 0., 0.), -Vec3::X, 1.);
    assert_eq!(bucket(-2147483648.), Ok(i32::MIN));
    assert_eq!(bucket(2147483520.), Ok(2147483520));
    assert_eq!(
        bucket(2147483648.),
        Err(StepError::Overflow("gravity bucket"))
    );
    assert!(bucket(-2147483904.).is_err());
    assert!(gravity_bucket(Vec3::ONE, Vec3::X, f32::INFINITY).is_err());
}
