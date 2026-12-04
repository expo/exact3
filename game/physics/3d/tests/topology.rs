mod common;
use common::*;
#[test]
fn seeded_missing_projectile_wake_cascade() {
    for swept in [false, true] {
        let mut sim = scene();
        let (_, boxes) = sim.edit(|w| {
            w.resource_mut::<Limits>().max_impacts = 8192;
            let (floor, boxes) = stack(w, 1, 10, false);
            for &e in &boxes {
                select_sweep(w, e, swept);
            }
            (floor, boxes)
        });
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
}
#[test]
fn changing_gravity_wakes_sleepers_and_moving_support_keeps_them_awake() {
    for swept in [false, true] {
        let mut sim = scene();
        let (support, box_) = sim.edit(|w| {
            let support = body(w, 0., -0.5, 1, block(4., 0.5));
            let box_ = body(w, 0., 0.5, 2, block(0.5, 0.5));
            select_sweep(w, box_, swept);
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
    sim.edit(|w| {
        let limit = w.resource::<Limits>().max_touching_pairs;
        w.resource_mut::<Limits>().max_touching_pairs = 0;
        let saved = *w.resource::<RebuildState>();
        assert!(matches!(
            step(w),
            Err(StepError::Capacity {
                field: "max_touching_pairs",
                ..
            })
        ));
        assert_eq!(*w.resource::<RebuildState>(), saved);
        w.resource_mut::<Limits>().max_touching_pairs = limit;
    });
    let mut twin = Sim::load::<Scene>(&sim.save()).unwrap();
    for _ in 0..sensors.len() + 2 {
        if sim.world().resource::<RebuildState>().pending == 0 {
            break;
        }
        assert!(sim.world().resource::<PublishedContacts>().0.is_empty());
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

/// A difference seeded into one of two worlds the reverse-order check compares.
#[derive(Clone, Copy, PartialEq)]
enum StruckSeed {
    None,
    /// The second island's ball is not swept, so its strike publishes no impact.
    Unswept,
    /// The refused step names the first island's ball.
    OtherBall,
}

/// Two stacks of two, each struck from outside by a swept ball, with the islands made
/// in either order. The bodies are listed floor first and then island by island as the
/// first order makes them, so a body is known by its place whichever order made it.
fn struck_islands(reverse: bool, seed: StruckSeed) -> (Sim, Vec<Entity>) {
    let mut sim = scene();
    let roles = sim.edit(|w| {
        let floor = floor(w);
        let mut islands = Vec::new();
        for i in 0..2 {
            let x = if (i == 0) == reverse { 8. } else { 0. };
            let low = body(w, x, 0.5, 2, block(0.5, 0.5));
            let high = body(w, x, 1.5, 2, block(0.5, 0.5));
            islands.push((x, vec![low, high]));
        }
        for (x, members) in &mut islands {
            // Each ball drives its box away from the other island.
            let side = if *x == 0. { 1. } else { -1. };
            let ball = body(w, *x + side * 2., 1.5, 2, circle(0.25));
            select_sweep(w, ball, *x == 0. || seed != StruckSeed::Unswept);
            velocity(w, ball, side * -30., 0.);
            members.push(ball);
        }
        if reverse {
            islands.reverse();
        }
        let mut roles = vec![floor];
        roles.extend(islands.into_iter().flat_map(|(_, members)| members));
        roles
    });
    (sim, roles)
}

/// What 40 struck ticks and a refused one show, with every key read as its body's place.
fn struck_trace(reverse: bool, seed: StruckSeed) -> Vec<String> {
    let (mut sim, roles) = struck_islands(reverse, seed);
    let place = |e: Entity| roles.iter().position(|role| *role == e).unwrap();
    let mut trace = Vec::new();
    let mut strikes = 0;
    for tick in 0..40 {
        sim.step(1);
        {
            let w = sim.world();
            // Poses, speeds, quiet counters and flags.
            for e in &roles[1..] {
                trace.push(format!(
                    "{tick} {:?} {:?}",
                    w.get::<Transform>(*e).unwrap().0,
                    *w.get::<Velocity3D>(*e).unwrap()
                ));
            }
            let mut events: Vec<_> = w
                .resource::<PublishedContacts>()
                .0
                .iter()
                .map(|c| {
                    format!(
                        "{tick} contact {} {} {:?}",
                        place(c.low),
                        place(c.high),
                        c.phase
                    )
                })
                .collect();
            let impacts = w.resource::<Impacts>();
            strikes += impacts.as_slice().len();
            events.extend(impacts.iter().map(|i| {
                format!(
                    "{tick} impact {} {} {} {} {} {} {:?} {}",
                    place(i.low.to_entity()),
                    place(i.high.to_entity()),
                    i.substep,
                    i.toi_bits,
                    i.low_subshape,
                    i.high_subshape,
                    i.normal.map(f32::to_bits),
                    i.impulse.to_bits()
                )
            }));
            // Publication follows the keys; the places order it alike in both worlds.
            events.sort();
            trace.extend(events);
        }
        trace.push(format!("{tick} {:?}", tool_report(&mut sim).report));
    }
    assert!(
        strikes >= 2 || seed == StruckSeed::Unswept,
        "each island is struck"
    );
    // A refusal that names a body: the second island's ball past the swept domain.
    let ball = roles[if seed == StruckSeed::OtherBall { 3 } else { 6 }];
    sim.edit(|w| velocity(w, ball, 3e7, 0.));
    let before = sim.save();
    match sim.edit(step) {
        Err(StepError::SweepDomain {
            body,
            bound,
            value_bits,
        }) => trace.push(format!(
            "refused {} {bound:?} {value_bits}",
            place(body.to_entity())
        )),
        other => panic!("{other:?}"),
    }
    assert_eq!(sim.save(), before);
    trace
}

#[test]
fn reversed_disjoint_islands_have_identical_continuations_through_strikes_and_a_refusal() {
    let first = struck_trace(false, StruckSeed::None);
    let second = struck_trace(true, StruckSeed::None);
    for (a, b) in first.iter().zip(&second) {
        assert_eq!(a, b);
    }
    assert_eq!(first.len(), second.len());
}

#[test]
fn seeded_reversed_islands_differ_by_an_unpublished_strike_and_by_the_refused_body() {
    let first = struck_trace(false, StruckSeed::None);
    let unswept = struck_trace(true, StruckSeed::Unswept);
    let strikes = |trace: &[String]| {
        trace
            .iter()
            .filter(|line| line.contains(" impact "))
            .count()
    };
    assert!(strikes(&unswept) < strikes(&first));
    // Every accepted tick agrees, and the refusal alone names another body.
    let other = struck_trace(true, StruckSeed::OtherBall);
    let (refused, ticks) = first.split_last().unwrap();
    assert_eq!(ticks, &other[..ticks.len()]);
    let rate = f64::from(3e7_f32).to_bits();
    assert_eq!(refused, &format!("refused 6 Rate {rate}"));
    assert_ne!(refused, other.last().unwrap());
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SensorSeed {
    None,
    /// Seed: treat the sensor collider as solid (`sensor = false`).
    SolidSensor,
}

fn sensor_pass(seed: SensorSeed) -> (Vec<(Pose, Velocity3D)>, usize, usize, usize) {
    let mut sim = scene();
    let solid = seed == SensorSeed::SolidSensor;
    let (mover, sensor) = sim.edit(|w| {
        no_gravity(w);
        let mover = body(w, -2., 0., MotionKind::DYNAMIC, circle(0.5));
        velocity(w, mover, 12., 0.);
        let sensor = body(w, 0., 0., MotionKind::STATIC, block(0.5, 0.5));
        if !solid {
            w.insert(sensor, Collider::sensor(block(0.5, 0.5)));
        }
        (mover, sensor)
    });
    let expected_pair = Pair::new(
        EntityKey::from_entity(mover),
        EntityKey::from_entity(sensor),
    )
    .unwrap();
    let mut trace = Vec::new();
    let mut max_manifolds = 0usize;
    let mut began = 0usize;
    let mut ended = 0usize;
    for tick in 0..25 {
        sim.step(1);
        let w = sim.world();
        trace.push((
            w.get::<Transform>(mover).unwrap().0,
            *w.get::<Velocity3D>(mover).unwrap(),
        ));
        max_manifolds = max_manifolds.max(w.resource::<ManifoldMetas3D>().0.len());
        assert!(w.resource::<Impacts>().as_slice().is_empty());
        let contacts = &w.resource::<PublishedContacts>().0;
        let ordered = contacts.iter().all(|c| {
            c.low < c.high
                && Pair::new(
                    EntityKey::from_entity(c.low),
                    EntityKey::from_entity(c.high),
                )
                .unwrap()
                    == expected_pair
        });
        assert!(ordered, "tick {tick} contact order/pair");
        for c in contacts.iter() {
            match c.phase {
                Phase::Began => began += 1,
                Phase::Ended => ended += 1,
            }
        }
    }
    if seed == SensorSeed::None {
        assert!(
            sim.world().resource::<TouchingSet>().0.is_empty(),
            "mover exited sensor"
        );
    }
    (trace, max_manifolds, began, ended)
}

#[test]
fn sensors_participate_in_exact_touching_without_mechanical_constraint() {
    let mut control = scene();
    let control_mover = control.edit(|w| {
        no_gravity(w);
        let mover = body(w, -2., 0., MotionKind::DYNAMIC, circle(0.5));
        velocity(w, mover, 12., 0.);
        mover
    });
    let mut baseline = Vec::new();
    for _ in 0..25 {
        control.step(1);
        let w = control.world();
        baseline.push((
            w.get::<Transform>(control_mover).unwrap().0,
            *w.get::<Velocity3D>(control_mover).unwrap(),
        ));
    }

    let (trace, max_manifolds, began, ended) = sensor_pass(SensorSeed::None);
    assert_eq!(max_manifolds, 0, "sensors submit no mechanical manifold");
    assert_eq!((began, ended), (1, 1), "exact entry and exit transitions");
    for (got, want) in trace.iter().zip(&baseline) {
        let pos_bits =
            |p: Pose| [p.translation.x, p.translation.y, p.translation.z].map(f32::to_bits);
        assert_eq!(pos_bits(got.0), pos_bits(want.0));
        assert_eq!(
            got.1.linear.map(f32::to_bits),
            want.1.linear.map(f32::to_bits)
        );
    }
}

#[test]
fn seeded_solid_sensor_submits_mechanical_constraint() {
    let (clean, _, _, _) = sensor_pass(SensorSeed::None);
    let (seeded, manifolds, _, _) = sensor_pass(SensorSeed::SolidSensor);
    assert!(manifolds > 0, "solid control submits manifold");
    assert_ne!(
        seeded.last().unwrap().0.translation.x.to_bits(),
        clean.last().unwrap().0.translation.x.to_bits()
    );
}

#[test]
fn contact_ownership_separates_non_rigid_and_same_root_colliders() {
    let run = |separate_sibling_root: bool| {
        let mut sim = scene();
        let (root_a, child_a, child_b, root_b) = sim.edit(|w| {
            no_gravity(w);
            // Non-rigid collider pair without any rigid-body root.
            w.spawn((Transform(Pose::IDENTITY), Collider::new(block(0.5, 0.5))));
            w.spawn((
                Transform(Pose {
                    translation: Vec3::new(0.25, 0., 0.),
                    ..Pose::IDENTITY
                }),
                Collider::sensor(block(0.5, 0.5)),
            ));

            let root_a = body(w, 10., 0., MotionKind::DYNAMIC, circle(0.2));
            let child_a = w.spawn((
                Transform(Pose {
                    translation: Vec3::new(2., 0., 0.),
                    ..Pose::IDENTITY
                }),
                Collider::new(block(0.5, 0.5)),
            ));
            w.set_parent(child_a, Some(root_a)).unwrap();

            let child_b = if separate_sibling_root {
                body(w, 11.35, 0., MotionKind::DYNAMIC, block(0.5, 0.5))
            } else {
                let c = w.spawn((
                    Transform(Pose {
                        translation: Vec3::new(1.35, 0., 0.),
                        ..Pose::IDENTITY
                    }),
                    Collider::new(block(0.5, 0.5)),
                ));
                w.set_parent(c, Some(root_a)).unwrap();
                c
            };

            let root_b = body(w, 12.6, 0., MotionKind::STATIC, block(0.5, 0.5));
            (root_a, child_a, child_b, root_b)
        });
        sim.step(1);
        (sim, root_a, child_a, child_b, root_b)
    };

    let (sim, _, child_a, child_b, root_b) = run(false);
    let sibling_pair = Pair::new(
        EntityKey::from_entity(child_a),
        EntityKey::from_entity(child_b),
    )
    .unwrap();
    let expected_pair = Pair::new(
        EntityKey::from_entity(child_a),
        EntityKey::from_entity(root_b),
    )
    .unwrap();
    let touching = &sim.world().resource::<TouchingSet>().0;
    assert_eq!(
        touching.len(),
        1,
        "non-rigid and sibling pairs are excluded"
    );
    assert!(touching.get(&expected_pair).is_some());
    assert!(touching.get(&sibling_pair).is_none());
    let contacts: Vec<_> = sim
        .world()
        .resource::<PublishedContacts>()
        .0
        .iter()
        .copied()
        .collect();
    assert_eq!(contacts.len(), 1);
    assert_eq!(
        Pair::new(
            EntityKey::from_entity(contacts[0].low),
            EntityKey::from_entity(contacts[0].high),
        )
        .unwrap(),
        expected_pair
    );
    assert_eq!(sim.world().resource::<ManifoldMetas3D>().0.len(), 1);

    let (seeded, _, child_a, child_b, _) = run(true);
    let distinct_pair = Pair::new(
        EntityKey::from_entity(child_a),
        EntityKey::from_entity(child_b),
    )
    .unwrap();
    assert!(seeded
        .world()
        .resource::<TouchingSet>()
        .0
        .get(&distinct_pair)
        .is_some());
    assert!(seeded.world().resource::<ManifoldMetas3D>().0.len() >= 2);
}
