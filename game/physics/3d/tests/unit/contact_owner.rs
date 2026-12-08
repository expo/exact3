//! Production-path W1 fault seeds for LLP 1188/contact-owner (D2, D7).
#[path = "../common/mod.rs"]
mod common;
use crate::support_tests::SupportFault;
use common::*;

fn arm(sim: &mut Sim, fault: SupportFault) {
    sim.edit(|w| {
        w.capability_mut::<crate::Physics3D>().state.2.ccd.fault = fault;
    });
}

fn check_mixed_sensor_reconciliation(fault: SupportFault) -> Result<(), &'static str> {
    let mut sim = scene();
    let sensors = sim.edit(|w| {
        let mut ids = Vec::new();
        for x in [0., 10., 0.4, 0.8, 1.2] {
            let e = body(w, x, 0., 0, circle(1.));
            w.insert(e, Collider::sensor(circle(1.)));
            ids.push(e);
        }
        ids
    });
    sim.step(2);
    if sim.world().resource::<TouchingSet>().0.len() != 6 {
        return Err("initial touching count");
    }
    sim.edit(|w| {
        begin_cold_rebuild(w);
        for (idx, x) in [(0, 20.), (1, 2.9), (2, 30.)] {
            let mut t = w.require::<Transform>(sensors[idx]).0;
            t.translation.x = x;
            w.insert(sensors[idx], Transform(t));
        }
    });
    arm(&mut sim, fault);
    sim.step(1);
    if sim.world().resource::<RebuildState>().pending == 0 {
        return Err("expected pending rebuild");
    }
    if !sim.world().resource::<PublishedContacts>().0.is_empty() {
        return Err("published contacts during pending rebuild");
    }
    for _ in 0..sensors.len() + 4 {
        if sim.world().resource::<RebuildState>().pending == 0 {
            break;
        }
        if !sim.world().resource::<PublishedContacts>().0.is_empty() {
            return Err("published contacts during pending rebuild");
        }
        sim.step(1);
    }
    if sim.world().resource::<RebuildState>().pending != 0 {
        return Err("rebuild did not finish");
    }
    let final_events: Vec<_> = sim
        .world()
        .resource::<PublishedContacts>()
        .0
        .iter()
        .copied()
        .collect();
    let expected_events = [
        (sensors[0], sensors[2], Phase::Ended),
        (sensors[0], sensors[3], Phase::Ended),
        (sensors[0], sensors[4], Phase::Ended),
        (sensors[1], sensors[4], Phase::Began),
        (sensors[2], sensors[3], Phase::Ended),
        (sensors[2], sensors[4], Phase::Ended),
    ]
    .map(|(a, b, phase)| Contact::new(a, b, phase));
    if final_events != expected_events {
        return Err("reconciled contact diff mismatch");
    }
    let expected_touching = [
        Pair::new(
            EntityKey::from_entity(sensors[1]),
            EntityKey::from_entity(sensors[4]),
        )
        .unwrap(),
        Pair::new(
            EntityKey::from_entity(sensors[3]),
            EntityKey::from_entity(sensors[4]),
        )
        .unwrap(),
    ];
    {
        let w = sim.world();
        let touching = &w.resource::<TouchingSet>().0;
        if touching.len() != expected_touching.len()
            || !expected_touching.iter().all(|p| touching.get(p).is_some())
        {
            return Err("final touching set mismatch");
        }
    }
    sim.step(1);
    if !sim.world().resource::<PublishedContacts>().0.is_empty() {
        return Err("followup tick emitted contacts");
    }
    Ok(())
}

fn check_child_despawn_cleanup(fault: SupportFault) -> Result<(), &'static str> {
    let mut sim = scene();
    let (root, child, ground, joint) = sim.edit(|w| {
        no_gravity(w);
        let root = body(w, 0., 2., 2, circle(0.1));
        let child = w.spawn((
            Transform(Pose {
                translation: Vec3::new(0., -1.5, 0.),
                ..Pose::IDENTITY
            }),
            Collider::new(block(0.5, 0.5)),
        ));
        w.set_parent(child, Some(root)).unwrap();
        let ground = floor(w);
        let joint = w.spawn(());
        set(
            w,
            joint,
            Joint3D {
                endpoints: [root, ground].map(EntityKey::from_entity),
                rest_length: 2.5,
                ..Default::default()
            },
        );
        (root, child, ground, joint)
    });
    sim.step(1);
    let pair = Pair::new(
        EntityKey::from_entity(child),
        EntityKey::from_entity(ground),
    )
    .unwrap();
    let expected_ended = Contact::new(pair.low.to_entity(), pair.high.to_entity(), Phase::Ended);
    sim.edit(|w| {
        w.capability_mut::<crate::Physics3D>().state.2.ccd.fault = fault;
        w.despawn(child);
    });
    sim.step(1);
    {
        let w = sim.world();
        if !w.alive(root) || !w.alive(joint) {
            return Err("root or joint lost");
        }
        if w.get::<Joint3D>(joint).map(|j| j.endpoints)
            != Some([EntityKey::from_entity(root), EntityKey::from_entity(ground)])
        {
            return Err("joint endpoints lost");
        }
        if w.resource::<TouchingSet>().0.get(&pair).is_some() {
            return Err("touching pair leaked");
        }
        if !w.resource::<ManifoldMetas3D>().0.is_empty() {
            return Err("manifold meta leaked");
        }
        if !w.resource::<ManifoldImpulses3D>().0.is_empty() {
            return Err("manifold impulse leaked");
        }
        let ended: Vec<_> = w
            .resource::<PublishedContacts>()
            .0
            .iter()
            .copied()
            .collect();
        if ended != [expected_ended] {
            return Err("ended contact mismatch");
        }
    }
    sim.step(1);
    if !sim.world().resource::<PublishedContacts>().0.is_empty() {
        return Err("followup tick emitted contacts");
    }
    Ok(())
}

fn check_simultaneous_swept_order(fault: SupportFault) -> Result<(), &'static str> {
    let mut sim = scene();
    let (pair_a, pair_b, pair_c) = sim.edit(|w| {
        no_gravity(w);
        {
            let mut c = w.resource_mut::<PhysicsConfig>();
            c.substeps = 2;
            c.contact_hertz = 12.;
        }
        let mut spawn_lane = |z: f32, wall_x: f32| {
            let ball = body(w, 0., 0., 2, circle(0.05));
            let mut tp = w.require::<Transform>(ball).0;
            tp.translation.z = z;
            w.insert(ball, Transform(tp));
            let mut r = *w.require::<RigidBody3D>(ball);
            r.ccd_mode = CcdMode::SWEPT;
            set(w, ball, r);
            velocity(w, ball, 120., 0.);
            let wall = body(w, wall_x, 0., 0, block(0.01, 1.));
            let mut wp = w.require::<Transform>(wall).0;
            wp.translation.z = z;
            w.insert(wall, Transform(wp));
            Pair::new(EntityKey::from_entity(ball), EntityKey::from_entity(wall)).unwrap()
        };
        let a = spawn_lane(0., 0.55);
        let b = spawn_lane(10., 0.55);
        let c = spawn_lane(20., 1.55);
        w.capability_mut::<crate::Physics3D>().state.2.ccd.fault = fault;
        (a, b, c)
    });
    sim.step(1);
    let w = sim.world();
    let impacts = w.resource::<Impacts>();
    let hits = impacts.as_slice();
    if hits.len() != 3 {
        return Err("expected three swept impacts");
    }
    let mut same_time = [pair_a, pair_b];
    same_time.sort();
    if (hits[0].substep, hits[1].substep, hits[2].substep) != (0, 0, 1) {
        return Err("substep order mismatch");
    }
    if hits[0].toi_bits != hits[1].toi_bits {
        return Err("simultaneous impacts diverged in toi");
    }
    if (hits[0].low, hits[0].high) != (same_time[0].low, same_time[0].high)
        || (hits[1].low, hits[1].high) != (same_time[1].low, same_time[1].high)
        || (hits[2].low, hits[2].high) != (pair_c.low, pair_c.high)
    {
        return Err("canonical pair order mismatch");
    }
    Ok(())
}

#[test]
fn seeded_contact_owner_production_faults_are_refused() {
    assert_eq!(
        check_mixed_sensor_reconciliation(SupportFault::None),
        Ok(())
    );
    assert_eq!(
        check_mixed_sensor_reconciliation(SupportFault::PublishMidRebuild),
        Err("published contacts during pending rebuild")
    );
    assert_eq!(
        check_mixed_sensor_reconciliation(SupportFault::DropBeganReconcile),
        Err("reconciled contact diff mismatch")
    );
    assert_eq!(
        check_mixed_sensor_reconciliation(SupportFault::LeakBaselineTouching),
        Err("final touching set mismatch")
    );

    assert_eq!(check_child_despawn_cleanup(SupportFault::None), Ok(()));
    assert_eq!(
        check_child_despawn_cleanup(SupportFault::LeakRemovedImpulses),
        Err("manifold impulse leaked")
    );
    assert_eq!(
        check_child_despawn_cleanup(SupportFault::LeakEndedTouching),
        Err("touching pair leaked")
    );

    assert_eq!(check_simultaneous_swept_order(SupportFault::None), Ok(()));
    assert_eq!(
        check_simultaneous_swept_order(SupportFault::InvertImpactTieBreak),
        Err("canonical pair order mismatch")
    );
}
