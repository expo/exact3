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
        let v = sim.world().get::<Velocity2D>(e).unwrap().linear[0];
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
        assert!((sim.world().get::<Velocity2D>(e).unwrap().linear[0] - expected).abs() < 0.01);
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
        for (_, v) in sim.world().resource::<ManifoldImpulses2D>().0.iter() {
            for i in 0..2 {
                assert!(v.jt[i].abs() <= 0.5 * v.jn[i] + 1e-6);
            }
        }
    }
    assert!(sim.world().get::<Velocity2D>(b).unwrap().linear[0].abs() < 0.05);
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
                Joint2D {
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
        assert!(sim.world().get::<JointImpulse2D>(j).unwrap().impulse.abs() > 0.);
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
                Joint2D {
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
                sim.world().get::<JointImpulse2D>(joint).unwrap().impulse,
                0.
            );
            sim.edit(|w| {
                let mut record = *w.require::<Joint2D>(joint);
                match edit {
                    0 => record.anchors[1][1] = 0.25,
                    1 => record.rest_length = 0.5,
                    _ => record.hertz = 8.,
                }
                set(w, joint, record);
            });
        }
        cleared.edit(|w| set(w, joint, JointImpulse2D::default()));
        let mut loaded = Sim::load::<Scene>(&seeded.save()).unwrap();
        seeded.step(1);
        cleared.step(1);
        loaded.step(1);
        assert_eq!(seeded.hash(), cleared.hash(), "joint edit {edit}");
        assert_eq!(loaded.hash(), cleared.hash(), "reloaded joint edit {edit}");
    }
}
