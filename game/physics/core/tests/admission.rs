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
            field: "max_scratch_bytes",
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
    for contact_hertz in [0., -1., 61., f32::NAN, f32::INFINITY] {
        let config = PhysicsConfig {
            contact_hertz,
            ..base
        };
        assert!(
            matches!(config.validate(&limits), Err(StepError::FrequencyRange(range))
            if range.field == "contact_hertz" && range.max_hz() == 0.25 / (base.dt / base.substeps as f32))
        );
    }
    invalid!(slop, -0.01, f32::NAN);
    invalid!(contact_damping_ratio, -1., f32::INFINITY);
    invalid!(restitution_threshold, -1., f32::NAN);
    invalid!(linear_sleep_speed, -1., f32::INFINITY);
    invalid!(angular_sleep_speed, -1., f32::NAN);
    invalid!(max_push_out_speed, -1., f32::INFINITY);
    invalid!(substeps, 0);
    invalid!(velocity_iterations, 0);
    // A count past its limit is a capacity, naming the limit's field.
    for (config, field, required) in [
        (
            PhysicsConfig {
                substeps: 5,
                ..base
            },
            "max_substeps",
            5,
        ),
        (
            PhysicsConfig {
                velocity_iterations: 2,
                ..base
            },
            "max_iterations",
            2,
        ),
        (
            PhysicsConfig {
                relaxation_iterations: 2,
                ..base
            },
            "max_iterations",
            2,
        ),
    ] {
        assert_eq!(
            config.validate(&limits),
            Err(StepError::Capacity {
                field,
                required,
                limit: 1 + 3 * u64::from(field == "max_substeps")
            })
        );
    }
    invalid!(quiet_ticks, 0, 65536);
    assert_eq!(
        PhysicsConfig {
            dt: f32::from_bits(1),
            ..base
        }
        .validate(&limits),
        Err(StepError::Invalid("dt / substeps"))
    );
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

#[test]
fn a_refused_contact_frequency_reports_this_worlds_inclusive_limit() {
    for (hz, substeps) in [(30., 1), (60., 4), (120., 2)] {
        let mut c = PhysicsConfig {
            dt: 1. / hz,
            substeps,
            contact_hertz: f32::INFINITY,
            ..PhysicsConfig::default()
        };
        let max_hz = 0.25 / (c.dt / substeps as f32);
        let limits = Limits::default();
        let error = c.validate(&limits).unwrap_err();
        let StepError::FrequencyRange(range) = error else {
            panic!("missing frequency range: {error:?}");
        };
        assert_eq!((range.field, range.max_hz()), ("contact_hertz", max_hz));
        c.contact_hertz = max_hz;
        assert_eq!(c.validate(&limits), Ok(()));
        c.contact_hertz = f32::from_bits(max_hz.to_bits() + 1);
        assert_eq!(c.validate(&limits), Err(error));
    }
}

fn base_rollback_profile(tier: RollbackTier) -> RollbackProfile {
    RollbackProfile {
        tier,
        limits: Limits {
            max_bodies: 2048,
            max_colliders: 2048,
            max_active_pairs: 16384,
            max_manifolds: 8192,
            max_touching_pairs: 8192,
            max_joints: 512,
            max_constraint_rows: 98304,
            max_impacts: 256,
            max_scratch_bytes: 16 << 20,
            max_entity_slots: 4096,
            max_map_row_slots: 8192,
            ..Limits::default()
        },
        checkpoint_window: 32,
        physics_retained_byte_budget: 256 << 20,
        session_entity_slots: 4096,
        session_map_row_slots: 8192,
        page_rows: 512,
        rolling_resistance: false,
        charge_transform: true,
        delta_bound: RollbackDeltaBound::FullImage,
    }
}

#[test]
fn rollback_profile_validates_portable_image_window_and_limit_increase() {
    for tier in [RollbackTier::Planar, RollbackTier::Spatial] {
        let profile = base_rollback_profile(tier);
        let reservation = profile.validate().unwrap();
        assert_eq!(
            reservation.total_bytes,
            (u64::from(profile.checkpoint_window) + 1) * reservation.image_bytes
        );

        // Exact boundary passes; 1 byte below is refused by name.
        let tight = RollbackProfile {
            physics_retained_byte_budget: reservation.total_bytes,
            ..profile
        };
        assert_eq!(tight.validate(), Ok(reservation));
        let over = RollbackProfile {
            physics_retained_byte_budget: reservation.total_bytes - 1,
            ..profile
        };
        assert_eq!(
            over.validate(),
            Err(StepError::Capacity {
                field: "physics_retained_byte_budget",
                required: reservation.total_bytes,
                limit: reservation.total_bytes - 1,
            })
        );

        // Shared Transform allocation is charged once when included vs excluded.
        let no_transform = RollbackProfile {
            charge_transform: false,
            ..profile
        };
        assert!(no_transform.validate().unwrap().image_bytes < reservation.image_bytes);

        // Proven tighter per-tick churn delta allows smaller budgets than (W + 1) * L.
        let proven = RollbackProfile {
            delta_bound: RollbackDeltaBound::Proven {
                changed_bodies_per_tick: 128,
                changed_colliders_per_tick: 128,
                changed_joints_per_tick: 0,
                changed_manifolds_per_tick: 256,
                changed_touching_per_tick: 64,
                touches_all_entities: false,
                reconciles_cold_baseline: false,
            },
            ..profile
        };
        let proven_res = proven.validate().unwrap();
        assert!(proven_res.delta_bytes < reservation.image_bytes);
        assert_eq!(
            proven_res.total_bytes,
            proven_res.image_bytes + u64::from(proven.checkpoint_window) * proven_res.delta_bytes
        );
        assert!(proven_res.total_bytes < reservation.total_bytes);

        // Limit increase beyond budget is refused cleanly.
        let mut expanded = tight.limits;
        expanded.max_manifolds = 16384;
        expanded.max_map_row_slots = 16384;
        assert!(matches!(
            tight.validate_limit_increase(expanded, tight.session_entity_slots, 16384),
            Err(StepError::Capacity {
                field: "physics_retained_byte_budget",
                ..
            })
        ));

        // Non-monotonic limit or slot decreases are refused before validation.
        let mut decreased = profile.limits;
        decreased.max_manifolds -= 1;
        assert_eq!(
            profile.validate_limit_increase(
                decreased,
                profile.session_entity_slots,
                profile.session_map_row_slots,
            ),
            Err(StepError::Invalid("rollback limit decrease"))
        );
        assert_eq!(
            profile.validate_limit_increase(
                profile.limits,
                profile.session_entity_slots - 1,
                profile.session_map_row_slots,
            ),
            Err(StepError::Invalid("rollback limit decrease"))
        );
        assert_eq!(
            profile.validate_limit_increase(
                profile.limits,
                profile.session_entity_slots,
                profile.session_map_row_slots - 1,
            ),
            Err(StepError::Invalid("rollback limit decrease"))
        );

        // Valid monotonic limit increase within budget succeeds with higher reservation.
        let headroom = RollbackProfile {
            physics_retained_byte_budget: 512 << 20,
            ..profile
        };
        let (updated, expanded_res) = headroom
            .validate_limit_increase(expanded, headroom.session_entity_slots, 16384)
            .unwrap();
        assert_eq!(updated.limits, expanded);
        assert_eq!(updated.session_map_row_slots, 16384);
        assert!(expanded_res.image_bytes > reservation.image_bytes);
        assert!(expanded_res.total_bytes > reservation.total_bytes);

        // `touches_all_entities` charges all live entity pages instead of incremental churn.
        let all_entities = RollbackProfile {
            delta_bound: RollbackDeltaBound::Proven {
                changed_bodies_per_tick: 128,
                changed_colliders_per_tick: 128,
                changed_joints_per_tick: 0,
                changed_manifolds_per_tick: 256,
                changed_touching_per_tick: 64,
                touches_all_entities: true,
                reconciles_cold_baseline: false,
            },
            ..profile
        };
        let all_entities_res = all_entities.validate().unwrap();
        assert!(all_entities_res.delta_bytes > proven_res.delta_bytes);
        assert!(all_entities_res.delta_bytes <= all_entities_res.image_bytes);

        // `reconciles_cold_baseline` charges 2 * max_touching_pairs contact events per delta.
        let cold_reconcile = RollbackProfile {
            delta_bound: RollbackDeltaBound::Proven {
                changed_bodies_per_tick: 128,
                changed_colliders_per_tick: 128,
                changed_joints_per_tick: 0,
                changed_manifolds_per_tick: 256,
                changed_touching_per_tick: 64,
                touches_all_entities: false,
                reconciles_cold_baseline: true,
            },
            ..profile
        };
        let cold_reconcile_res = cold_reconcile.validate().unwrap();
        assert!(cold_reconcile_res.delta_bytes > proven_res.delta_bytes);

        // `rolling_resistance` adds the per-collider column to both image and delta bounds.
        let with_rolling = RollbackProfile {
            rolling_resistance: true,
            ..proven
        };
        let with_rolling_res = with_rolling.validate().unwrap();
        assert!(with_rolling_res.image_bytes > proven_res.image_bytes);
        assert!(with_rolling_res.delta_bytes > proven_res.delta_bytes);

        // `page_rows: 64` is accepted while other row classes are refused.
        let page_64 = RollbackProfile {
            page_rows: 64,
            ..profile
        };
        assert!(page_64.validate().is_ok());
        for bad_page_rows in [0, 32, 128, 1024] {
            let invalid = RollbackProfile {
                page_rows: bad_page_rows,
                ..profile
            };
            assert_eq!(invalid.validate(), Err(StepError::Invalid("page_rows")));
        }
    }
}

#[test]
fn seeded_unproven_overflow_and_host_sizes_follow_rollback_budget_rules() {
    assert_eq!(size_of::<exact_game_core::Transform>(), 40);
    assert_eq!(size_of::<exact_game_collide::Collider>(), 40);
    assert_eq!(size_of::<exact_game_collide::Contact>(), 20);

    let profile = base_rollback_profile(RollbackTier::Spatial);

    // Seed: unproven benchmark average cannot supply D.
    let unproven = RollbackProfile {
        delta_bound: RollbackDeltaBound::Unproven(1024),
        ..profile
    };
    assert_eq!(
        unproven.validate(),
        Err(StepError::Invalid("rollback delta bound"))
    );

    // Seed: u64 arithmetic overflow on huge window is reported as Overflow before capacity check.
    let overflow = RollbackProfile {
        checkpoint_window: u32::MAX,
        limits: Limits {
            max_bodies: 1 << 20,
            max_colliders: 1 << 20,
            max_manifolds: 1 << 24,
            max_touching_pairs: 1 << 24,
            max_entity_slots: 1 << 24,
            max_map_row_slots: 1 << 25,
            ..profile.limits
        },
        session_entity_slots: 1 << 24,
        session_map_row_slots: 1 << 25,
        physics_retained_byte_budget: u64::MAX,
        ..profile
    };
    assert!(matches!(overflow.validate(), Err(StepError::Overflow(_))));
}
