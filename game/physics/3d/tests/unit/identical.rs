//! Identical writes, with the seeds at the production comparison.
use exact_game_physics_3d as physics;
type Tier = physics::Physics3D;
type Joint = physics::Joint3D;
type Gravity = physics::Gravity3D;
type Mass = physics::MassProps3D;
type RigidBody = physics::RigidBody3D;
type Velocity = physics::Velocity3D;
type JointImpulse = physics::JointImpulse3D;

#[path = "../../../core/tests/shared/identical_writes.rs"]
mod cases;

use crate::fallback_tests::common::*;
use exact_game_math::Quat;

fn held_pile(rotation: Quat) -> (Sim, Entity, [Entity; 4]) {
    let mut sim = scene();
    let (platform, bodies) = sim.edit(|w| {
        let pose = Pose {
            rotation,
            translation: Vec3::new(4., -0.5, 0.),
            ..Pose::IDENTITY
        };
        let mut slab = BodyShape::new(block(1.5, 0.5));
        slab.pose.rotation = rotation.inverse();
        let platform = spawn_body(w, BodyDef::new(Motion::Kinematic, pose), &[slab]).unwrap();
        // The raw command column belongs to the scene, including in the unwritten control.
        w.insert(platform, KinematicTarget::default());
        body(w, 6.5, -1.5, MotionKind::STATIC, block(1., 0.5));
        body(w, 12., -0.5, MotionKind::STATIC, block(1.5, 0.5));
        let bodies = [(4., 0.5), (4., 1.5), (6., -0.5), (12., 0.5)]
            .map(|(x, y)| body(w, x, y, MotionKind::DYNAMIC, block(0.5, 0.5)));
        (platform, bodies)
    });
    sim.step(160);
    for &id in &bodies {
        assert_eq!(sim.world().require::<Velocity3D>(id).flags, FLAG_ASLEEP);
    }
    (sim, platform, bodies)
}

#[test]
fn a_repeated_kinematic_hold_costs_and_hashes_as_no_write() {
    check_repeated_hold(false);
}

fn check_repeated_hold(seed: bool) {
    for rotation in [
        Quat::IDENTITY,
        Quat::from_axis_angle(Vec3::new(1., 2., 3.).normalize_or_zero(), 0.71),
    ] {
        let (mut live, platform, bodies) = held_pile(rotation);
        let mut control = Sim::load::<Scene>(&live.save()).unwrap();
        live.edit(|w| w.capability_mut::<Physics3D>().state.0.wake_holds = seed);
        for tick in 0..12 {
            live.edit(|w| {
                let pose = w.require::<Transform>(platform).0;
                match tick % 6 {
                    0 => move_kinematic(w, platform, KinematicMotion::Pose(pose)).unwrap(),
                    1 => move_kinematic(
                        w,
                        platform,
                        KinematicMotion::Velocity {
                            linear: Vec3::ZERO,
                            angular: Vec3::ZERO,
                        },
                    )
                    .unwrap(),
                    2 => move_kinematic(
                        w,
                        platform,
                        KinematicMotion::Velocity {
                            linear: Vec3::X * f32::EPSILON,
                            angular: Vec3::ZERO,
                        },
                    )
                    .unwrap(),
                    3 => {
                        let mut rounded = pose;
                        rounded.translation.x += f32::EPSILON;
                        assert_eq!(rounded, pose);
                        move_kinematic(w, platform, KinematicMotion::Pose(rounded)).unwrap();
                    }
                    4 => {
                        let mut pending = pose;
                        pending.translation.y += 0.25;
                        move_kinematic(w, platform, KinematicMotion::Pose(pending)).unwrap();
                        move_kinematic(w, platform, KinematicMotion::Pose(pose)).unwrap();
                    }
                    _ => w.insert(platform, KinematicTarget { active: 1, pose }),
                }
            });
            assert!(rebuilt_equals(&mut live), "pending hold at tick {tick}");
            let mut loaded = Sim::load::<Scene>(&live.save()).unwrap();
            assert!(rebuilt_equals(&mut loaded));
            for sim in [&mut live, &mut loaded, &mut control] {
                sim.step(1);
            }
            for &id in &bodies {
                let expected = *control.world().require::<Velocity3D>(id);
                assert_eq!(expected.flags, FLAG_ASLEEP);
                assert_eq!(
                    *live.world().require::<Velocity3D>(id),
                    expected,
                    "hold changed a rider"
                );
            }
            assert_eq!(tool_report(&mut live).work, tool_report(&mut control).work);
            assert_eq!(live.hash(), control.hash(), "hold at tick {tick}");
            assert!(loaded.save() == live.save(), "load at tick {tick}");
        }
    }
}

#[test]
fn seeded_wake_on_a_hold_reaches_the_riders_as_a_real_move_does() {
    for seed in [false, true] {
        let (mut sim, platform, [bottom, top, beside, far]) = held_pile(Quat::IDENTITY);
        let quiet = sim.world().require::<Velocity3D>(far).quiet_ticks;
        sim.edit(|w| {
            w.capability_mut::<Physics3D>().state.0.wake_holds = seed;
            let mut pose = w.require::<Transform>(platform).0;
            if !seed {
                pose.translation.y += 0.02;
            }
            w.insert(platform, KinematicTarget { active: 1, pose });
        });
        sim.step(1);
        for id in [bottom, top, beside] {
            let v = sim.world().require::<Velocity3D>(id);
            assert_eq!((v.flags, v.quiet_ticks), (0, 0));
        }
        let v = sim.world().require::<Velocity3D>(far);
        assert_eq!((v.flags, v.quiet_ticks), (FLAG_ASLEEP, quiet));
    }
}

#[test]
fn an_unresolved_angular_rate_commits_its_endpoint_without_waking() {
    let (mut sim, platform, bodies) = held_pile(Quat::IDENTITY);
    let before = bodies.map(|id| *sim.world().require::<Velocity3D>(id));
    let pose = sim.edit(|w| {
        let mut target = w.require::<Transform>(platform).0;
        // The squared axis length rounds to zero in binary32.
        target.rotation.x = 2f32.powi(-80);
        move_kinematic(w, platform, KinematicMotion::Pose(target)).unwrap();
        target
    });
    let mut loaded = Sim::load::<Scene>(&sim.save()).unwrap();
    sim.step(1);
    loaded.step(1);
    assert_eq!(sim.world().require::<Transform>(platform).0, pose);
    assert_eq!(
        bodies.map(|id| *sim.world().require::<Velocity3D>(id)),
        before
    );
    assert!(sim.save() == loaded.save());
}

#[test]
#[should_panic(expected = "hold changed a rider")]
fn waking_a_held_rider_fails_the_repeated_hold_check() {
    check_repeated_hold(true);
}

fn hold(w: &mut World, platform: Entity) {
    let pose = w.require::<Transform>(platform).0;
    move_kinematic(w, platform, KinematicMotion::Pose(pose)).unwrap();
}

#[test]
fn a_rider_spawned_with_a_hold_gets_its_contact() {
    let (mut held, platform, _) = held_pile(Quat::IDENTITY);
    let mut control = Sim::load::<Scene>(&held.save()).unwrap();
    for (sim, write) in [(&mut control, false), (&mut held, true)] {
        let rider = sim.edit(|w| {
            if write {
                hold(w, platform);
            }
            body(w, 3., 0.49, MotionKind::DYNAMIC, circle(0.5))
        });
        sim.step(1);
        assert_eq!(sim.world().require::<Velocity3D>(rider).flags, 0);
        let part = sim.edit(|w| body_parts(w, platform).next().unwrap());
        let pair = Pair::new(EntityKey::from_entity(part), EntityKey::from_entity(rider)).unwrap();
        assert!(sim.world().resource::<TouchingSet>().0.get(&pair).is_some());
    }
    assert_eq!(held.hash(), control.hash());
}

#[test]
fn loading_a_pending_move_then_holding_cancels_it() {
    let (mut live, platform, _) = held_pile(Quat::IDENTITY);
    let mut control = Sim::load::<Scene>(&live.save()).unwrap();
    live.edit(|w| {
        let mut pose = w.require::<Transform>(platform).0;
        pose.translation.y += 0.25;
        move_kinematic(w, platform, KinematicMotion::Pose(pose)).unwrap();
    });
    let mut loaded = Sim::load::<Scene>(&live.save()).unwrap();
    assert_eq!(
        loaded.world().require::<KinematicTarget>(platform).active,
        1
    );
    for sim in [&mut live, &mut loaded] {
        sim.edit(|w| hold(w, platform));
        sim.step(1);
    }
    control.step(1);
    assert!(loaded.save() == control.save());
    assert!(live.save() == control.save());
}

#[test]
fn a_hold_after_a_refused_target_preserves_the_sleeping_pile() {
    let (mut retry, platform, _) = held_pile(Quat::IDENTITY);
    let mut control = Sim::load::<Scene>(&retry.save()).unwrap();
    retry.edit(|w| {
        let mut pose = w.require::<Transform>(platform).0;
        pose.rotation.x = f32::NAN;
        w.insert(platform, KinematicTarget { active: 1, pose });
        assert_eq!(step(w).unwrap_err(), StepError::Invalid("quaternion"));
        assert!(w.capability::<Physics3D>().state.0.since.is_none());
        hold(w, platform);
    });
    retry.step(1);
    control.step(1);
    assert!(retry.save() == control.save());
}

fn offset_turn(reach: f32, half_sine: f32, radius: f32) {
    let mut sim = scene();
    let angle = Quat {
        z: half_sine,
        w: exact_game_math::sqrt(1. - half_sine * half_sine),
        ..Quat::IDENTITY
    };
    let offset = Vec3::X * reach;
    let destination = angle.rotate(offset) - offset;
    assert!(destination.y > 4. * radius);
    let (platform, rider, supported) = sim.edit(|w| {
        no_gravity(w);
        w.resource_mut::<PhysicsConfig>().slop = radius * 0.1;
        let root = body(w, -reach, 0., MotionKind::KINEMATIC, circle(radius));
        w.insert(
            root,
            Collider {
                offset,
                ..Collider::new(circle(radius))
            },
        );
        let rider = body(
            w,
            destination.x,
            destination.y + radius,
            MotionKind::DYNAMIC,
            circle(radius),
        );
        let child = w.spawn((Transform(Pose::IDENTITY), Collider::new(circle(0.5))));
        w.set_parent(child, Some(root)).unwrap();
        let supported = body(w, -reach, 1., MotionKind::DYNAMIC, circle(0.5));
        (root, rider, supported)
    });
    sim.step(120);
    assert_eq!(sim.world().require::<Velocity3D>(rider).flags, FLAG_ASLEEP);
    assert_eq!(
        sim.world().require::<Velocity3D>(supported).flags,
        FLAG_ASLEEP
    );
    sim.edit(|w| {
        let mut pose = w.require::<Transform>(platform).0;
        pose.rotation = angle;
        move_kinematic(w, platform, KinematicMotion::Pose(pose)).unwrap();
    });
    let mut loaded = Sim::load::<Scene>(&sim.save()).unwrap();
    for world in [&mut sim, &mut loaded] {
        world.step(1);
        let v = *world.world().require::<Velocity3D>(rider);
        assert_eq!(
            (v.flags, v.quiet_ticks),
            (0, 0),
            "offset endpoint did not wake rider"
        );
        let v = *world.world().require::<Velocity3D>(supported);
        assert_eq!(
            (v.flags, v.quiet_ticks),
            (0, 0),
            "other support stayed asleep"
        );
        assert_eq!(
            world.world().require::<Transform>(platform).0.rotation,
            angle
        );
        world.step(1);
        let pair = Pair::new(
            EntityKey::from_entity(platform),
            EntityKey::from_entity(rider),
        )
        .unwrap();
        assert!(world
            .world()
            .resource::<TouchingSet>()
            .0
            .get(&pair)
            .is_some());
    }
    assert!(sim.save() == loaded.save());
}

#[test]
fn a_rotation_only_move_wakes_a_sleeper_at_its_offset_collider() {
    offset_turn(4., 0.125, 0.125);
}

#[test]
fn a_zero_spin_turn_that_moves_the_placed_bounds_wakes_the_new_neighbour() {
    offset_turn(2f32.powi(60), 2f32.powi(-75), 2f32.powi(-17));
}
