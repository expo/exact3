mod common;
use common::*;
#[test]
fn restitution_at_contact_and_speculative_closure() {
    for gap in [0., 0.01, 0.05] {
        let mut sim = scene();
        let e = sim.edit(|w| {
            no_gravity(w);
            let a = body(w, 0., 0., 0, circle(1.));
            let b = body(w, 2. + gap, 0., 2, circle(1.));
            w.insert(
                a,
                Material {
                    friction: 0.,
                    restitution: 0.5,
                },
            );
            velocity(w, b, -4., 0.);
            b
        });
        sim.step(1);
        let v = sim.world().get::<Velocity3D>(e).unwrap().linear[0];
        assert!((v - 2.).abs() < 0.1, "gap {gap}, velocity {v}");
    }
}
#[test]
fn relaxation_removes_pushout_and_open_gap_keeps_free_velocity() {
    for (gap, speed, expected) in [(-0.1, 0., 0.), (0.1, -4., -4.)] {
        let mut sim = scene();
        let e = sim.edit(|w| {
            no_gravity(w);
            body(w, 0., 0., 0, circle(1.));
            let b = body(w, 2. + gap, 0., 2, circle(1.));
            velocity(w, b, speed, 0.);
            b
        });
        sim.step(1);
        assert!((sim.world().get::<Velocity3D>(e).unwrap().linear[0] - expected).abs() < 0.01);
    }
}
#[test]
fn friction_slows_and_respects_impulse_cone() {
    let mut sim = scene();
    let b = sim.edit(|w| {
        floor(w);
        let b = body(w, 0., 0.5, 2, block(0.5, 0.5));
        velocity(w, b, 2., 0.);
        b
    });
    for _ in 0..60 {
        sim.step(1);
        for (_, v) in sim.world().resource::<ManifoldImpulses3D>().0.iter() {
            for i in 0..2 {
                assert!(
                    exact_game_math::sqrt(v.jt1[i] * v.jt1[i] + v.jt2[i] * v.jt2[i])
                        <= 0.5 * v.jn[i] + 1e-6
                );
            }
        }
    }
    assert!(sim.world().get::<Velocity3D>(b).unwrap().linear[0].abs() < 0.05);
}
#[test]
fn seeded_hard_relaxing_soft_joint_fails_equilibrium() {
    let run = |hz: f32| {
        let mut sim = scene();
        let (b, j) = sim.edit(|w| {
            let a = body(w, 0., 0., 0, circle(0.1));
            let b = body(w, 0., -1., 2, circle(0.1));
            let j = w.spawn(());
            w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
            set(
                w,
                j,
                Joint3D {
                    endpoints: [a, b].map(EntityKey::from_entity),
                    rest_length: 1.,
                    hertz: hz,
                    damping_ratio: 0.7,
                    ..Default::default()
                },
            );
            (b, j)
        });
        sim.step(180);
        assert!(sim.world().get::<JointImpulse3D>(j).unwrap().impulse.abs() > 0.);
        let mut twin = Sim::load::<Scene>(&sim.save()).unwrap();
        sim.step(1);
        twin.step(1);
        assert_eq!(sim.hash(), twin.hash());
        let y = sim.world().get::<Transform>(b).unwrap().0.translation.y;
        -y - 1.
    };
    let expected = 10. / ((2. * std::f32::consts::PI * 4.) * (2. * std::f32::consts::PI * 4.));
    assert!((run(4.) / expected - 1.).abs() < 0.05);
    assert!((run(0.) / expected - 1.).abs() > 0.05);
}

fn slide(angle: f32, lock: bool, rotate_box: bool) -> f32 {
    let turn = exact_game_math::Quat::from_axis_angle(Vec3::Y, angle);
    let axis = turn.rotate(Vec3::X);
    let mut sim = scene();
    let e = sim.edit(|w| {
        floor(w);
        let e = body(w, 0., 0.5, 2, block(0.5, 0.5));
        if lock {
            set(
                w,
                e,
                MassProps3D {
                    inv_mass: 1.,
                    ..Default::default()
                },
            );
        }
        if rotate_box {
            let mut p = w.require::<Transform>(e).0;
            p.rotation = turn;
            w.insert(e, Transform(p));
        }
        set(
            w,
            e,
            Velocity3D {
                linear: [axis.x * 2., 0., axis.z * 2.],
                ..Default::default()
            },
        );
        e
    });
    sim.step(180);
    assert_eq!(sim.world().get::<Velocity3D>(e).unwrap().flags, FLAG_ASLEEP);
    let p = sim.world().get::<Transform>(e).unwrap().0.translation;
    p.dot(axis)
}
fn compare_slide(lock: bool, rotate_box: bool) {
    let straight = slide(0., lock, rotate_box);
    let diagonal = slide(std::f32::consts::FRAC_PI_4, lock, rotate_box);
    assert!(
        straight > 0. && (1. - diagonal / straight).abs() <= 0.02,
        "straight {straight}, diagonal {diagonal}"
    );
}
#[test]
fn rotating_slide_preserves_stopping_distance() {
    compare_slide(true, false);
    compare_slide(false, true);
}
#[test]
fn unlocked_sphere_slides_the_same_distance_at_45_degrees() {
    let slide_to_roll = |axis: Vec3| {
        let mut sim = scene();
        let e = sim.edit(|w| {
            floor(w);
            let e = body(w, 0., 0.5, 2, circle(0.5));
            set(
                w,
                e,
                MassProps3D {
                    inv_mass: 1.,
                    inv_inertia: [10., 10., 10., 0., 0., 0.],
                    ..Default::default()
                },
            );
            set(
                w,
                e,
                Velocity3D {
                    linear: [axis.x * 2., 0., axis.z * 2.],
                    ..Default::default()
                },
            );
            e
        });
        for _ in 0..60 {
            sim.step(1);
            let v = sim.world().get::<Velocity3D>(e).unwrap();
            let [linear, spin] = [v.linear, v.angular].map(|[x, y, z]| Vec3::new(x, y, z));
            let slip = linear + spin.cross(-Vec3::Y * 0.5);
            if Vec3::new(slip.x, 0., slip.z).length() < 0.01 {
                assert!(linear.dot(axis) > 1.);
                let p = sim.world().get::<Transform>(e).unwrap().0.translation;
                return p.dot(axis);
            }
        }
        panic!("sphere did not reach rolling contact");
    };
    let straight = slide_to_roll(Vec3::X);
    let diagonal = slide_to_roll(Vec3::new(1., 0., 1.).normalize_or_zero());
    assert!(
        straight > 0. && (1. - diagonal / straight).abs() <= 0.02,
        "straight {straight}, diagonal {diagonal}"
    );
}

#[test]
fn damped_rolling_spinning_sphere_sleeps_then_holds_pose() {
    let mut s = scene();
    let e = s.edit(|w| {
        floor(w);
        let e = body(w, 0., 0.5, 2, circle(0.5));
        set(
            w,
            e,
            RigidBody3D {
                motion_kind: 2,
                linear_damping: 2.,
                angular_damping: 2.,
                ..Default::default()
            },
        );
        set(
            w,
            e,
            Velocity3D {
                linear: [1., 0., 0.],
                angular: [0., 3., -2.],
                ..Default::default()
            },
        );
        e
    });
    s.step(600);
    let pose = *s.world().get::<Transform>(e).unwrap();
    assert_eq!(s.world().get::<Velocity3D>(e).unwrap().flags, FLAG_ASLEEP);
    s.step(600);
    assert_eq!(*s.world().get::<Transform>(e).unwrap(), pose);
}

#[test]
fn a_joint_edit_discards_its_old_impulse() {
    let mut live = scene();
    let joint = live.edit(|w| {
        no_gravity(w);
        let a = body(w, 0., 0., MotionKind::STATIC, circle(0.1));
        let b = body(w, 2., 0., MotionKind::DYNAMIC, circle(0.1));
        let c = body(w, 4., 0., MotionKind::DYNAMIC, circle(0.1));
        // One soft row forgets its seed in a single iteration; the edited joint
        // is visited second so the first row reads its warm-started velocity.
        let joints = [[a, b], [b, c]].map(|pair| {
            let joint = w.spawn(());
            set(
                w,
                joint,
                Joint3D {
                    endpoints: pair.map(EntityKey::from_entity),
                    rest_length: 1.,
                    hertz: 4.,
                    damping_ratio: 0.7,
                    ..Default::default()
                },
            );
            joint
        });
        joints[1]
    });
    live.step(1);
    let saved = live.save();
    for edit in 0..3 {
        let mut seeded = Sim::load::<Scene>(&saved).unwrap();
        let mut cleared = Sim::load::<Scene>(&saved).unwrap();
        for sim in [&mut seeded, &mut cleared] {
            sim.step(1);
            assert_ne!(
                sim.world().get::<JointImpulse3D>(joint).unwrap().impulse,
                0.
            );
            sim.edit(|w| {
                let mut record = *w.require::<Joint3D>(joint);
                match edit {
                    0 => record.anchors[1][1] = 0.25,
                    1 => record.rest_length = 0.5,
                    _ => record.hertz = 8.,
                }
                set(w, joint, record);
            });
        }
        cleared.edit(|w| set(w, joint, JointImpulse3D::default()));
        let mut loaded = Sim::load::<Scene>(&seeded.save()).unwrap();
        seeded.step(1);
        cleared.step(1);
        loaded.step(1);
        assert_eq!(seeded.hash(), cleared.hash(), "joint edit {edit}");
        assert_eq!(loaded.hash(), cleared.hash(), "reloaded joint edit {edit}");
    }
}
