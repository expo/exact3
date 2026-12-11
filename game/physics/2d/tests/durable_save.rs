mod common;
#[path = "../../core/tests/shared/durable_save.rs"]
mod shared;

use common::*;

/// Written by a build of `main` (`record_scene`, run there).
const CURRENT: Option<&str> = Some(include_str!("main-durable/rolling.ticks"));
const SCENE: &str = include_str!("main-durable/scene.txt");

/// The seeded reader: every body's two dampings exchanged.
fn exchange_dampings(w: &mut World) {
    let mut bodies = Vec::new();
    w.query::<&RigidBody2D>()
        .for_each_entity(|e, _| bodies.push(e));
    for e in bodies {
        let mut row = *w.require::<RigidBody2D>(e);
        std::mem::swap(&mut row.linear_damping, &mut row.angular_damping);
        set(w, e, row);
    }
}

#[test]
fn the_saved_scene_continues_with_each_pinned_tick() {
    shared::check_scene(CURRENT.map(|text| (17, text)));
}

#[test]
fn saved_positions_remain_within_the_continuation_bound() {
    let mut sim = Sim::load::<Scene>(&shared::parse(SCENE).save).unwrap();
    let rows: Vec<_> = include_str!("main-durable/scene.xy").lines().collect();
    assert_eq!(rows.len(), 120);
    let mut peak = 0f32;
    for (i, row) in rows.into_iter().enumerate() {
        sim.step(1);
        let delta = common::position_difference(&sim, &[1, 3], row);
        if i + 1 < 17 {
            assert_eq!(delta, 0.);
        }
        if i + 1 == 17 {
            assert!(delta > 0.);
        }
        peak = peak.max(delta);
    }
    println!("120-tick scene maximum displacement {peak}");
    assert!(peak <= 0.031, "displacement {peak} exceeds 0.031");
}

#[test]
fn parity_checks_reserved_flags_quiet_ticks_cap_and_box_finiteness() {
    // 1. Non-zero RigidBody2D::reserved or unknown Velocity2D::flags must be refused.
    let mut sim = scene();
    sim.edit(|w| {
        let e = body(w, 0., 1., 2, block(0.5, 0.5));
        let mut r = *w.require::<RigidBody2D>(e);
        r.reserved = [1, 0];
        set(w, e, r);
        assert!(matches!(
            step(w),
            Err(StepError::Invalid("reserved body flags"))
        ));
    });

    let mut sim = scene();
    sim.edit(|w| {
        let e = body(w, 0., 1., 2, block(0.5, 0.5));
        let mut v = *w.require::<Velocity2D>(e);
        v.flags = 0x80;
        set(w, e, v);
        assert!(matches!(
            step(w),
            Err(StepError::Invalid("reserved body flags"))
        ));
    });

    // 2. Shape::Box non-finite half extents and extreme finite box overflow must be refused.
    let mut sim = scene();
    sim.edit(|w| {
        let _ = body(
            w,
            0.,
            1.,
            2,
            Shape::Box {
                half: Vec3::new(f32::INFINITY, 0.5, 0.5),
            },
        );
        assert!(matches!(step(w), Err(StepError::Invalid(_))));
    });

    let mut sim = scene();
    sim.edit(|w| {
        let _ = body(
            w,
            0.,
            1.,
            2,
            Shape::Box {
                half: Vec3::new(2e38, 2e38, 0.5),
            },
        );
        assert!(matches!(step(w), Err(StepError::Invalid(_))));
    });

    // Also verify extreme finite polygon coordinates are refused rather than yielding infinite inner_radius.
    let huge_poly = vec![
        exact_game_math::Vec2::new(-2e38, 0.0),
        exact_game_math::Vec2::new(2e38, 0.0),
        exact_game_math::Vec2::new(0.0, 2e38),
    ];
    assert!(matches!(
        Shapes2D::seal(vec![huge_poly], vec![]),
        Err(StepError::Invalid(_))
    ));

    // 3. Quiet body in an awake island caps quiet_ticks at PhysicsConfig::quiet_ticks.
    let mut sim = scene();
    let quiet_body = sim.edit(|w| {
        w.insert_resource(Gravity2D {
            acceleration: [0., 0.],
        });
        let cfg = PhysicsConfig {
            quiet_ticks: 6,
            ..Default::default()
        };
        w.insert_resource(cfg);
        let a = body(w, 0., 0., 2, block(0.5, 0.5));
        let b = body(w, 0.99, 0., 2, block(0.5, 0.5));
        // `a` is already at cap (6) while touching `b` at 1 keeps the island awake (`0 < min < 6`).
        let mut va = *w.require::<Velocity2D>(a);
        va.quiet_ticks = 6;
        set(w, a, va);
        let mut vb = *w.require::<Velocity2D>(b);
        vb.quiet_ticks = 1;
        set(w, b, vb);
        a
    });
    sim.step(3);
    let q = sim.world().require::<Velocity2D>(quiet_body).quiet_ticks;
    assert_eq!(
        q, 6,
        "quiet_ticks must cap at PhysicsConfig::quiet_ticks (6), got {q}"
    );
}
