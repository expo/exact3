use crate::{math::*, StepError};
use exact_game_math::{Pose, Vec2, Vec3};

#[test]
fn arithmetic_preserves_subnormal_operands_and_results() {
    assert_eq!(check_subnormals(), Ok(()));
}

#[test]
fn zero_is_positive_at_numeric_boundaries() {
    for (a, b) in [(-0., 0.), (0., -0.), (-0., -0.)] {
        for z in [
            norm_zero(a),
            det_min(a, b),
            det_max(a, b),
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
        // A cap below the equilibrium bias still admits the held load.
        assert_eq!(
            contact_bias(
                bias_at_rest,
                0.125,
                k * j,
                c.mass_scale,
                c.impulse_scale,
                0.,
                (1., true)
            ),
            bias_at_rest
        );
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
fn the_push_out_cap_forms_lift_only_for_deep_soft_rows() {
    // A signed block product must not change a row that is inside the cap.
    for raw in [-3., -2., -0.] {
        assert_eq!(
            contact_bias(raw, 3., -8., 0.5, 0.5, 2., (1., false)).to_bits(),
            raw.to_bits()
        );
    }
    for (mass, decay) in [(0., 1.), (1., 0.)] {
        assert_eq!(
            contact_bias(-10., 3., 8., mass, decay, 0., (1., false)),
            -3.
        );
    }
    assert_eq!(contact_bias(-10., 3., 0., 0.5, 0.5, 0., (1., false)), -3.);
    assert_eq!(contact_bias(-7., 3., 4., 0.5, 0.5, 0., (1., true)), -7.);
    assert_eq!(
        contact_bias(-7f32.next_up(), 3., 4., 0.5, 0.5, 0., (1., true)),
        -3.
    );
    for sign in [-1., 1.] {
        assert_eq!(contact_bias(-10., 3., 4., 0.5, 0.5, sign, (1., false)), -7.);
        assert_eq!(
            contact_bias(-10., 3., 4., 0.5, 0.5, sign * 1f32.next_up(), (1., false)),
            -3.
        );
    }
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

#[test]
fn multiply_add_keeps_unfused_rounding_without_contraction() {
    // At runtime, unfused `(a * b) + c` rounds the intermediate product to binary32
    // before adding `c`, whereas FMA computes `round(a * b + c)` with one rounding.
    let a = core::hint::black_box(f32::from_bits(0x3f80_0001));
    let b = core::hint::black_box(f32::from_bits(0x3f80_0003));
    let c = core::hint::black_box(-f32::from_bits(0x3f80_0004));
    let unfused = core::hint::black_box(a * b) + c;
    let combined = a * b + c;
    let fused = a.mul_add(b, c);
    let expected_fused = 3.0f32 * f32::from_bits((127 - 46) << 23);
    assert_eq!(unfused.to_bits(), 0);
    assert_eq!(combined.to_bits(), unfused.to_bits());
    assert_eq!(fused.to_bits(), expected_fused.to_bits());
    assert_ne!(combined.to_bits(), fused.to_bits());
}
