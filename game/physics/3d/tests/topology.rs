mod common;
use common::*;
#[test]
fn seeded_missing_projectile_wake_cascade() {
    let mut sim = scene();
    let (_, boxes) = sim.edit(|w| stack(w, 1, 10, false));
    sim.step(240);
    for &e in &boxes {
        assert_eq!(sim.world().get::<Velocity3D>(e).unwrap().flags, FLAG_ASLEEP);
    }
    sim.edit(|w| {
        let ball = body(w, -1.5, 0.5, 2, circle(0.2));
        velocity(w, ball, 90., 0.);
    });
    sim.step(1);
    let awake = |sim: &Sim| {
        boxes.iter().all(|&e| {
            let v = *sim.world().get::<Velocity3D>(e).unwrap();
            (v.flags, v.quiet_ticks) == (0, 0)
        })
    };
    assert!(awake(&sim));
    sim.edit(|w| {
        for &e in &boxes[1..] {
            set(
                w,
                e,
                Velocity3D {
                    flags: FLAG_ASLEEP,
                    quiet_ticks: 30,
                    ..Default::default()
                },
            );
        }
    });
    assert!(!awake(&sim));
}
#[test]
fn changing_gravity_wakes_sleepers_and_moving_support_keeps_them_awake() {
    let mut sim = scene();
    let (support, box_) = sim.edit(|w| {
        let support = body(w, 0., -0.5, 1, block(4., 0.5));
        let box_ = body(w, 0., 0.5, 2, block(0.5, 0.5));
        (support, box_)
    });
    let velocity = |sim: &Sim| *sim.world().get::<Velocity3D>(box_).unwrap();
    sim.step(240);
    assert_eq!(velocity(&sim).flags, FLAG_ASLEEP);
    sim.edit(|w| {
        w.insert_resource(Gravity3D {
            acceleration: [0., -6., 0.],
        })
    });
    sim.step(1);
    assert_eq!((velocity(&sim).flags, velocity(&sim).quiet_ticks), (0, 0));
    sim.step(240);
    assert_eq!(velocity(&sim).flags, FLAG_ASLEEP);
    for _ in 0..60 {
        sim.edit(|w| {
            let mut pose = w.require::<Transform>(support).0;
            pose.translation.x += 0.0001;
            w.insert(support, KinematicTarget { active: 1, pose });
        });
        sim.step(1);
        assert_eq!((velocity(&sim).flags, velocity(&sim).quiet_ticks), (0, 0));
    }
}

#[test]
fn seeded_unordered_pairs_violate_publication_order() {
    let mut sim = scene();
    sim.edit(|w| {
        for x in [0., 1., 2.] {
            body(w, x, 0., 2, circle(1.));
        }
    });
    sim.step(1);
    let good: Vec<_> = sim
        .world()
        .resource::<PublishedContacts>()
        .0
        .iter()
        .copied()
        .collect();
    let ordered = |v: &[Contact]| {
        v.iter().all(|c| c.low < c.high)
            && v.windows(2)
                .all(|x| (x[0].low, x[0].high) < (x[1].low, x[1].high))
    };
    assert_eq!(good.len(), 3);
    assert!(ordered(&good));
    let mut bad = good;
    bad.reverse();
    assert!(!ordered(&bad));
}
const MIGRATED: Identity = Identity {
    logic: 1,
    content: 0,
};
struct Continued;
impl Game for Continued {
    type Args = ();

    fn registration() -> Registration {
        Scene::registration().continues(
            MIGRATED,
            Identity::default(),
            vec![exact_game_data::migrate(
                |mut impulses: ManifoldImpulses3D| {
                    scale_impulses(&mut impulses, 0.5);
                    Some(impulses)
                },
            )],
        )
    }

    fn setup(w: &mut World, args: &()) {
        Scene::setup(w, args);
    }

    fn tick(w: &mut World, input: &Input, args: &()) {
        Scene::tick(w, input, args);
    }
}
fn scale_impulses(impulses: &mut ManifoldImpulses3D, scale: f32) {
    for (key, mut impulse) in impulses.0.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>() {
        for lane in [&mut impulse.jn, &mut impulse.jt1, &mut impulse.jt2] {
            *lane = lane.map(|x| x * scale);
        }
        impulses.0.insert(key, impulse);
    }
}

#[test]
fn typed_migration_preserves_warm_continuation() {
    let mut old = scene();
    let mut reference = Sim::new::<Continued>((), 0, MIGRATED).unwrap();
    for sim in [&mut old, &mut reference] {
        sim.edit(|w| stack(w, 1, 3, false));
        sim.step(9);
    }
    old.edit(|w| {
        let mut impulses = w.resource_mut::<ManifoldImpulses3D>();
        assert!(impulses.0.iter().any(|(_, v)| v.jn[0] > 0.));
        scale_impulses(&mut impulses, 2.);
    });
    let mut loaded = Sim::load::<Continued>(&old.save()).unwrap();
    for _ in 0..10 {
        assert_eq!(loaded.save(), reference.save());
        loaded.step(1);
        reference.step(1);
    }
}

#[test]
fn cold_migration_quota_one_resumes_and_reconciles_once() {
    let mut sim = scene();
    let sensors = sim.edit(|w| {
        let mut ids = Vec::new();
        for x in [0., 0.4, 0.8, 1.2] {
            let e = body(w, x, 0., 0, circle(1.));
            w.insert(e, Collider::sensor(circle(1.)));
            ids.push(e);
        }
        ids
    });
    sim.step(2);
    assert_eq!(sim.world().resource::<TouchingSet>().0.len(), 6);
    sim.edit(|w| {
        begin_cold_rebuild(w);
        let mut t = w.require::<Transform>(sensors[3]).0;
        t.translation.x = 10.;
        w.insert(sensors[3], Transform(t));
    });
    sim.step(1);
    assert_eq!(sim.world().resource::<RebuildState>().pending, 1);
    assert_eq!(sim.world().resource::<TouchingSet>().0.len(), 1);
    let mut twin = Sim::load::<Scene>(&sim.save()).unwrap();
    for _ in 0..2 {
        sim.step(1);
        twin.step(1);
        assert_eq!(sim.hash(), twin.hash());
    }
    assert_eq!(sim.world().resource::<RebuildState>().pending, 0);
    assert_eq!(sim.world().resource::<PublishedContacts>().0.len(), 3);
    assert!(sim
        .world()
        .resource::<PublishedContacts>()
        .0
        .iter()
        .all(|e| e.phase == Phase::Ended));
    sim.step(1);
    assert!(sim.world().resource::<PublishedContacts>().0.is_empty());
}

#[test]
fn reversed_disjoint_islands_have_identical_continuations() {
    let run = |reverse| {
        let mut sim = scene();
        let mut bodies = sim.edit(|w| {
            floor(w);
            let mut out = Vec::new();
            for i in 0..2 {
                let x = if (i == 0) == reverse { 5. } else { 0. };
                let a = body(w, x, 0.5, 2, block(0.5, 0.5));
                let b = body(w, x, 1.5, 2, block(0.5, 0.5));
                out.push((a, b));
            }
            out
        });
        if reverse {
            bodies.reverse();
        }
        let mut trace = Vec::new();
        for _ in 0..60 {
            sim.step(1);
            for &(a, b) in &bodies {
                let key = ManifoldKey {
                    low: EntityKey::from_entity(a),
                    high: EntityKey::from_entity(b),
                    ..Default::default()
                };
                trace.push((
                    *sim.world().get::<Transform>(b).unwrap(),
                    *sim.world().get::<Velocity3D>(a).unwrap(),
                    *sim.world()
                        .resource::<ManifoldImpulses3D>()
                        .0
                        .get(&key)
                        .unwrap(),
                ));
            }
        }
        trace
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn capsule_with_offset_centre_preserves_com_under_spin() {
    let mut sim = scene();
    let e = sim.edit(|w| {
        no_gravity(w);
        let e = body(
            w,
            0.,
            0.,
            2,
            Shape::Capsule {
                radius: 0.2,
                half_height: 0.5,
            },
        );
        set(
            w,
            e,
            MassProps3D {
                local_centre: [0.3, 0., 0.],
                inv_mass: 1.,
                inv_inertia: [1., 1., 1., 0., 0., 0.],
            },
        );
        set(
            w,
            e,
            Velocity3D {
                angular: [0., 0., 2.],
                ..Default::default()
            },
        );
        e
    });
    sim.step(60);
    let centre = sim
        .world()
        .get::<Transform>(e)
        .unwrap()
        .0
        .transform(Vec3::new(0.3, 0., 0.));
    assert!((centre - Vec3::new(0.3, 0., 0.)).length() < 1e-5);
}

#[test]
fn child_placement_and_despawn_keep_collider_and_joint_ownership() {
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
    assert!(sim.world().resource::<TouchingSet>().0.get(&pair).is_some());
    assert_eq!(sim.world().resource::<ManifoldMetas3D>().0.len(), 1);
    sim.edit(|w| {
        w.despawn(child);
    });
    sim.step(1);
    assert!(sim.world().alive(root) && sim.world().alive(joint));
    assert!(sim.world().resource::<TouchingSet>().0.get(&pair).is_none());
}
