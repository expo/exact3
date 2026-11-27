use exact_game_physics_core::*;

#[test]
fn seeded_counts_refuse_fixed_width_overflow_before_capacity_comparisons() {
    let limits = Limits {
        max_scratch_bytes: u32::MAX,
        ..Limits::default()
    };
    assert_eq!(
        limits.scratch_bytes(0, u64::MAX, 2),
        Err(StepError::Overflow("scratch bytes"))
    );
    assert_eq!(
        limits.scratch_bytes(1, u64::MAX, 1),
        Err(StepError::Overflow("scratch bytes"))
    );
    let wide = u64::from(u32::MAX) + 1;
    assert_eq!(
        limits.scratch_bytes(0, wide, 2),
        Err(StepError::Capacity {
            field: "scratch bytes",
            required: wide * 2,
            limit: wide - 1,
        })
    );
    assert_eq!(limits.scratch_bytes(0, wide - 1, 1), Ok(wide - 1));
}

#[test]
fn defaults_and_inclusive_boundaries() {
    let c = PhysicsConfig::default();
    let limits = Limits::default();
    assert_eq!(
        c,
        PhysicsConfig {
            dt: 1. / 60.,
            substeps: 4,
            velocity_iterations: 1,
            relaxation_iterations: 1,
            contact_hertz: 30.,
            contact_damping_ratio: 1.,
            slop: 0.005,
            max_push_out_speed: 3.,
            restitution_threshold: 1.,
            linear_sleep_speed: 0.05,
            angular_sleep_speed: 0.05,
            quiet_ticks: 30,
        }
    );
    assert_eq!(c.validate(&limits), Ok(()));
    assert_eq!(limits.max_ccd_advances, 16);
    let c = PhysicsConfig {
        contact_hertz: 0.25 / (c.dt / c.substeps as f32),
        slop: 0.,
        quiet_ticks: u32::from(u16::MAX),
        relaxation_iterations: 0,
        ..c
    };
    assert_eq!(c.validate(&limits), Ok(()));
    assert!(PhysicsConfig {
        contact_hertz: f32::from_bits(c.contact_hertz.to_bits() + 1),
        ..c
    }
    .validate(&limits)
    .is_err());
}

#[test]
fn seeded_invalid_config_fields_refuse_the_same_field() {
    let limits = Limits::default();
    let base = PhysicsConfig::default();
    macro_rules! invalid {
        ($field:ident, $($value:expr),+) => {
            $(assert_eq!(PhysicsConfig { $field: $value, ..base }.validate(&limits),
                Err(StepError::Invalid(stringify!($field))));)+
        };
    }
    invalid!(dt, 0., -1., f32::NAN, f32::INFINITY);
    invalid!(contact_hertz, 0., -1., 61., f32::NAN, f32::INFINITY);
    invalid!(slop, -0.01, f32::NAN);
    invalid!(contact_damping_ratio, -1., f32::INFINITY);
    invalid!(restitution_threshold, -1., f32::NAN);
    invalid!(linear_sleep_speed, -1., f32::INFINITY);
    invalid!(angular_sleep_speed, -1., f32::NAN);
    invalid!(max_push_out_speed, -1., f32::INFINITY);
    invalid!(substeps, 0, 5);
    invalid!(velocity_iterations, 0, 2);
    invalid!(relaxation_iterations, 2);
    invalid!(quiet_ticks, 0, 65536);
    assert!(PhysicsConfig {
        dt: f32::from_bits(1),
        ..base
    }
    .validate(&limits)
    .is_err());
    assert!(base
        .validate(&Limits {
            rebuild_keys_per_tick: 0,
            ..limits
        })
        .is_err());
    assert!(base
        .validate(&Limits {
            max_relaxation_iterations: 0,
            ..limits
        })
        .is_err());
}

#[test]
fn work_counters_belong_to_one_session() {
    let a = WorkCell::default();
    let b = WorkCell::default();
    a.bump(|w| w.active_gathers += 3);
    assert_eq!(
        a.take().active_gathers,
        if cfg!(debug_assertions) { 3 } else { 0 }
    );
    assert_eq!(b.take(), Work::default());
    assert_eq!(a.take(), Work::default());
}

#[test]
fn seeded_finite_inputs_that_overflow_the_soft_row_are_refused() {
    let config = PhysicsConfig {
        contact_damping_ratio: f32::MAX,
        ..Default::default()
    };
    assert_eq!(
        config.validate(&Limits::default()),
        Err(StepError::Invalid("contact coefficients"))
    );
}
