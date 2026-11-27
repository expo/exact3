mod common;
use common::*;
fn swept(w: &mut World, e: Entity) {
    let mut r = *w.require::<RigidBody3D>(e);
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
    let travel = start.world().get::<Velocity3D>(b).unwrap().linear[0]
        * start.world().resource::<PhysicsConfig>().dt;
    assert!(travel + 0.05 < tight);
    let impacts = sim.world().resource::<Impacts>().clone();
    assert_eq!(impacts.as_slice().len(), 1);
    let expected = Impacts::new(vec![Impact {
        substep: 0,
        toi_bits: 1062937296,
        low: EntityKey::from_entity(b),
        high: EntityKey::from_entity(wall),
        normal: [1., 0., 0.],
        impulse: 150.,
        ..Default::default()
    }])
    .unwrap();
    let encode = |batch: &Impacts| {
        use exact_game_data::{Data, Writer};
        let mut w = Writer::new();
        batch.encode(&mut w);
        w.into_bytes()
    };
    assert_eq!(encode(&impacts), encode(&expected));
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
fn a_frozen_body_still_blocks_an_unfrozen_sweep() {
    let mut sim = scene();
    let (front, rear) = sim.edit(|w| {
        fast(w);
        w.resource_mut::<Limits>().max_ccd_advances = 0;
        body(w, 1., 0., 0, block(0.1, 2.));
        let front = body(w, 0., 0., 2, circle(0.2));
        let rear = body(w, -1., 0., 2, circle(0.2));
        for e in [front, rear] {
            swept(w, e);
            velocity(w, e, 60., 0.);
        }
        (front, rear)
    });
    sim.step(1);
    let x = |e| sim.world().get::<Transform>(e).unwrap().0.translation.x;
    assert_eq!((x(front), x(rear)), (0., -1.));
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
            let bar = body(
                w,
                0.,
                0.,
                2,
                Shape::Box {
                    half: Vec3::new(2., 0.015, 0.015),
                },
            );
            let q = exact_game_math::Quat::from_axis_angle(Vec3::Z, -0.75);
            let mut p = w.require::<Transform>(bar).0;
            p.rotation = q;
            w.insert(bar, Transform(p));
            set(
                w,
                bar,
                Velocity3D {
                    angular: [0., 0., 90.],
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
