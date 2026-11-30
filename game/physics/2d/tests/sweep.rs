mod common;
use common::*;
fn swept(w: &mut World, e: Entity) {
    let mut r = *w.require::<RigidBody2D>(e);
    r.ccd_mode = CcdMode::SWEPT;
    set(w, e, r);
}
fn fast(w: &mut World) {
    no_gravity(w);
    let mut c = w.resource_mut::<PhysicsConfig>();
    c.substeps = 1;
    c.contact_hertz = 12.;
}
fn moving_wall(cap: u32) -> (Sim, Entity, Entity, Entity) {
    let mut sim = scene();
    let (b, wall, other) = sim.edit(|w| {
        fast(w);
        w.resource_mut::<Limits>().max_ccd_advances = cap;
        let b = body(w, 0., 0., 2, circle(0.05));
        swept(w, b);
        velocity(w, b, 120., 0.);
        let wall = body(w, 2.2, 0., 1, block(0.01, 2.));
        let mut pose = w.require::<Transform>(wall).0;
        pose.translation.x -= 0.5;
        w.insert(wall, KinematicTarget { active: 1, pose });
        let other = body(w, 0., 20., 2, circle(0.2));
        velocity(w, other, 6., 0.);
        (b, wall, other)
    });
    (sim, b, wall, other)
}
#[test]
fn seeded_tight_leaf_misses_moving_wall() {
    let (mut sim, b, wall, _) = moving_wall(16);
    let before = sim.save();
    sim.step(1);
    let start = Sim::load::<Scene>(&before).unwrap();
    let tight = start
        .world()
        .get::<Transform>(wall)
        .unwrap()
        .0
        .translation
        .x
        - 0.01;
    let travel = start.world().get::<Velocity2D>(b).unwrap().linear[0]
        * start.world().resource::<PhysicsConfig>().dt;
    assert!(travel + 0.05 < tight);
    let impacts = sim.world().resource::<Impacts>().clone();
    assert_eq!(impacts.as_slice().len(), 1);
    assert!(
        sim.world().get::<Transform>(b).unwrap().0.translation.x
            <= sim.world().get::<Transform>(wall).unwrap().0.translation.x - 0.059
    );
    let mut twin = Sim::load::<Scene>(&before).unwrap();
    twin.step(1);
    assert_eq!(twin.save(), sim.save());
}
#[test]
fn cap_clamps_one_trajectory_in_blocker_frame() {
    let (mut sim, b, wall, other) = moving_wall(0);
    sim.step(1);
    assert_eq!(sim.world().resource::<SolverDiagnostics>().clamped_ccd, 1);
    assert!(sim.world().resource::<Impacts>().as_slice().is_empty());
    assert!(
        sim.world().get::<Transform>(b).unwrap().0.translation.x
            < sim.world().get::<Transform>(wall).unwrap().0.translation.x
    );
    assert!((sim.world().get::<Transform>(other).unwrap().0.translation.x - 0.1).abs() < 1e-6);
}
#[test]
fn a_blocked_body_still_stops_the_following_sweep() {
    let mut sim = scene();
    let (front, rear) = sim.edit(|w| {
        fast(w);
        w.resource_mut::<Limits>().max_ccd_advances = 0;
        body(w, 1., 0., 0, block(0.1, 2.));
        let front = body(w, 0., 0., 2, circle(0.2));
        let rear = body(w, -0.5, 0., 2, circle(0.2));
        for e in [front, rear] {
            swept(w, e);
            velocity(w, e, 60., 0.);
        }
        (front, rear)
    });
    sim.step(1);
    let x = |e| sim.world().get::<Transform>(e).unwrap().0.translation.x;
    assert!((x(front) - 0.7).abs() < 0.005, "{}", x(front));
    assert!((x(rear) - 0.3).abs() < 0.005, "{}", x(rear));
    assert_eq!(sim.world().resource::<SolverDiagnostics>().clamped_ccd, 2);
}

#[test]
fn two_wall_ricochet_in_one_drift() {
    let mut sim = scene();
    sim.edit(|w| {
        fast(w);
        let b = body(w, 0., 0., 2, circle(0.05));
        swept(w, b);
        velocity(w, b, 120., 0.);
        for x in [-0.55, 0.55] {
            let e = body(w, x, 0., 0, block(0.01, 1.));
            w.insert(
                e,
                Material {
                    restitution: 1.,
                    friction: 0.,
                },
            );
        }
    });
    sim.step(1);
    let impacts = sim.world().resource::<Impacts>();
    let hits = impacts.as_slice();
    assert_eq!(hits.len(), 2);
    assert!(hits[0].toi_bits < hits[1].toi_bits);
}
#[test]
fn rotating_thin_bar_has_swept_only_impact() {
    let run = |enable| {
        let mut sim = scene();
        sim.edit(|w| {
            fast(w);
            let bar = body(w, 0., 0., 2, block(2., 0.015));
            let q = exact_game_math::Quat::from_axis_angle(Vec3::Z, -0.75);
            let mut p = w.require::<Transform>(bar).0;
            p.rotation = q;
            w.insert(bar, Transform(p));
            set(
                w,
                bar,
                Velocity2D {
                    angular: 90.,
                    ..Default::default()
                },
            );
            if enable {
                swept(w, bar);
            }
            body(w, 1.8, 0., 0, circle(0.05));
        });
        sim.step(1);
        let impacts = sim.world().resource::<Impacts>().as_slice().len();
        impacts
    };
    assert_eq!(run(false), 0);
    assert!(run(true) > 0);
}

#[test]
fn dividing_trajectories_clear_without_spending_an_advance() {
    let mut sim = scene();
    let moving = sim.edit(|w| {
        fast(w);
        w.resource_mut::<Limits>().max_ccd_advances = 0;
        body(w, 0., 0., 0, circle(1.));
        let b = body(w, 2.0001, 0., 2, circle(1.));
        swept(w, b);
        velocity(w, b, 3., 0.);
        b
    });
    sim.step(1);
    assert_eq!(sim.world().resource::<SolverDiagnostics>().clamped_ccd, 0);
    assert!(sim.world().resource::<Impacts>().as_slice().is_empty());
    assert!(
        (sim.world()
            .get::<Transform>(moving)
            .unwrap()
            .0
            .translation
            .x
            - 2.0501)
            .abs()
            < 1e-6
    );
}

#[path = "architecture/swept.rs"]
mod swept_trace;

#[test]
#[ignore = "the pinned swept trace runs hourly"]
fn the_pinned_swept_trace_shows_every_event() {
    let expected = include_str!("../../scripts/digests.txt")
        .lines()
        .find_map(|line| line.strip_prefix("2d "))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|word| word.strip_prefix("0x"))
        .map(|hex| u64::from_str_radix(hex, 16).expect("swept pin is hexadecimal"))
        .expect("the swept trace has a pin for this tier");
    let digest = swept_trace::digest();
    assert_eq!(digest, expected, "swept trace");
    println!("{digest:#018x}");
}

/// A prescribed ball that meets a resting compound at 1,310,720 units a
/// second carries it: attachment keeps every part of the compound in its
/// place on the carrier (D4), so the step is not refused as a squeeze. A
/// scene reduced from the drawn generator (LLP 1188 D4).
#[test]
fn a_fast_carrier_takes_a_compound_without_a_squeeze() {
    let mut sim = scene();
    let (carrier, load) = sim.edit(|w| {
        no_gravity(w);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.substeps = 1;
        c.contact_hertz = 12.;
        drop(c);
        let mut def = BodyDef::new(Motion::Kinematic, Pose::IDENTITY);
        def.material.friction = 0.;
        let round = BodyShape::new(Shape::Sphere { radius: 0.25 });
        let carrier = spawn_body(w, def, &[round]).unwrap();
        let at = Pose {
            translation: Vec3::new(-1., 0.25, 0.),
            ..Pose::IDENTITY
        };
        let mut def = BodyDef::new(Motion::Dynamic, at);
        def.swept = true;
        def.material.friction = 0.;
        let half = Vec3::new(0.25, 0.125, 0.25);
        let mut ball = BodyShape::new(Shape::Sphere { radius: 0.125 });
        ball.pose.translation = Vec3::new(0.3125, 0.0625, 0.);
        let parts = [BodyShape::new(Shape::Box { half }), ball];
        (carrier, spawn_body(w, def, &parts).unwrap())
    });
    let target = Pose {
        translation: Vec3::new(-1310720. / 60., 0., 0.),
        ..Pose::IDENTITY
    };
    sim.edit(|w| {
        move_kinematic(w, carrier, KinematicMotion::Pose(target)).unwrap();
        step(w).map(|_| ())
    })
    .unwrap();
    let at = sim.world().require::<Transform>(load).0.translation;
    assert!(at.x < target.translation.x - 0.5, "{at:?}");
}

/// A prescribed ball touching a box's corner leaves it, descending and
/// level, within their resting depth, and every tick is accepted at its
/// target: required trajectories may meet and finish within the resting
/// depth (D4). A scene reduced from the drawn generator.
#[test]
fn a_prescribed_ball_leaves_a_corner_it_touches() {
    for rise in [-3., 0.] {
        let mut sim = scene();
        let ball = sim.edit(|w| {
            no_gravity(w);
            let mut c = w.resource_mut::<PhysicsConfig>();
            c.substeps = 1;
            c.contact_hertz = 12.;
            drop(c);
            let at = Pose {
                translation: Vec3::new(-4., -0.5, 0.),
                ..Pose::IDENTITY
            };
            let half = Vec3::new(4., 0.25, 4.);
            let floor = [BodyShape::new(Shape::Box { half })];
            spawn_body(w, BodyDef::new(Motion::Static, at), &floor).unwrap();
            let mut def = BodyDef::new(Motion::Kinematic, Pose::IDENTITY);
            def.swept = true;
            let round = [BodyShape::new(Shape::Sphere { radius: 0.25 })];
            spawn_body(w, def, &round).unwrap()
        });
        for tick in 1..=4 {
            let t = tick as f32 / 60.;
            let target = Pose {
                translation: Vec3::new(60. * t, rise * t, 0.),
                ..Pose::IDENTITY
            };
            sim.edit(|w| {
                move_kinematic(w, ball, KinematicMotion::Pose(target)).unwrap();
                step(w).map(|_| ())
            })
            .unwrap_or_else(|e| panic!("rise {rise}, tick {tick}: {e:?}"));
            let at = sim.world().require::<Transform>(ball).0.translation;
            assert_eq!(at, target.translation, "rise {rise}, tick {tick}");
        }
    }
}

/// A prescribed plate resting at its depth in a thin wall, the larger of
/// their inscribed radii, leaves it at 60 units a second, and every tick is
/// accepted at its target: a pair that moves apart along each coordinate
/// of the plane goes no deeper, whatever its gap rounds to (D4). A scene
/// reduced from the drawn generator.
#[test]
fn a_prescribed_plate_leaves_the_wall_it_rests_in() {
    let mut sim = scene();
    let plate = sim.edit(|w| {
        no_gravity(w);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.substeps = 1;
        c.contact_hertz = 12.;
        drop(c);
        let at = Pose {
            translation: Vec3::new(0.5, 0., 0.),
            rotation: exact_game_math::Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2),
            ..Pose::IDENTITY
        };
        let half = Vec3::new(4., 0.001, 4.);
        let wall = [BodyShape::new(Shape::Box { half })];
        spawn_body(w, BodyDef::new(Motion::Static, at), &wall).unwrap();
        let mut def = BodyDef::new(Motion::Kinematic, Pose::IDENTITY);
        def.swept = true;
        let half = Vec3::new(0.5, 0.001, 0.5);
        spawn_body(w, def, &[BodyShape::new(Shape::Box { half })]).unwrap()
    });
    for tick in 1..=2 {
        let target = Pose {
            translation: Vec3::new(-(tick as f32), 0., 0.),
            ..Pose::IDENTITY
        };
        sim.edit(|w| {
            move_kinematic(w, plate, KinematicMotion::Pose(target)).unwrap();
            step(w).map(|_| ())
        })
        .unwrap_or_else(|e| panic!("tick {tick}: {e:?}"));
        let at = sim.world().require::<Transform>(plate).0.translation;
        assert_eq!(at, target.translation, "tick {tick}");
    }
}

/// A swept compound at rest beside a box at 2^19, where the coordinates'
/// spacing is 2^-4, stays at rest: its witnesses are placed about a nearby
/// root, so neither its box's arm nor its gap takes the coordinates'
/// rounding (D4: coarse coordinates). A scene reduced from the drawn
/// generator.
#[test]
fn a_far_compound_at_rest_beside_a_box_stays_at_rest() {
    let far = 524288.;
    let mut sim = scene();
    let load = sim.edit(|w| {
        no_gravity(w);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.substeps = 1;
        c.contact_hertz = 12.;
        drop(c);
        let at = Pose {
            translation: Vec3::new(far + 0.8, 0.25, 0.),
            ..Pose::IDENTITY
        };
        let half = Vec3::new(0.5, 0.25, 0.5);
        let mut def = BodyDef::new(Motion::Static, at);
        def.material.friction = 0.;
        spawn_body(w, def, &[BodyShape::new(Shape::Box { half })]).unwrap();
        let at = Pose {
            translation: Vec3::new(far + 0.3, 0.7, 0.),
            rotation: exact_game_math::Quat::from_axis_angle(Vec3::Z, 0.7853982),
            ..Pose::IDENTITY
        };
        let mut def = BodyDef::new(Motion::Dynamic, at);
        def.swept = true;
        def.material.friction = 0.;
        let half = Vec3::new(0.25, 0.125, 0.25);
        let mut ball = BodyShape::new(Shape::Sphere { radius: 0.125 });
        ball.pose.translation = Vec3::new(0.3125, 0.0625, 0.);
        let parts = [BodyShape::new(Shape::Box { half }), ball];
        spawn_body(w, def, &parts).unwrap()
    });
    sim.edit(step).unwrap();
    let v = sim.world().require::<Velocity2D>(load);
    assert_eq!((v.linear, v.angular), ([0.; 2], 0.), "{v:?}");
}
