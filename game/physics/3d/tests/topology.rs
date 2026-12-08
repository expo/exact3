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
        for x in [0., 10., 0.4, 0.8, 1.2] {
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
        for (idx, x) in [(0, 20.), (1, 2.9), (2, 30.)] {
            let mut t = w.require::<Transform>(sensors[idx]).0;
            t.translation.x = x;
            w.insert(sensors[idx], Transform(t));
        }
    });
    sim.step(1);
    assert_eq!(sim.world().resource::<RebuildState>().pending, 1);
    assert!(sim.world().resource::<PublishedContacts>().0.is_empty());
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
    for _ in 0..sensors.len() + 4 {
        if sim.world().resource::<RebuildState>().pending == 0 {
            break;
        }
        assert!(sim.world().resource::<PublishedContacts>().0.is_empty());
        sim.step(1);
        twin.step(1);
        assert_eq!(sim.hash(), twin.hash());
    }
    assert_eq!(sim.world().resource::<RebuildState>().pending, 0);
    assert_eq!(twin.world().resource::<RebuildState>().pending, 0);
    let expected = [
        (sensors[0], sensors[2], Phase::Ended),
        (sensors[0], sensors[3], Phase::Ended),
        (sensors[0], sensors[4], Phase::Ended),
        (sensors[1], sensors[4], Phase::Began),
        (sensors[2], sensors[3], Phase::Ended),
        (sensors[2], sensors[4], Phase::Ended),
    ]
    .map(|(a, b, phase)| Contact::new(a, b, phase));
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
    for world in [sim.world(), twin.world()] {
        let final_events: Vec<_> = world
            .resource::<PublishedContacts>()
            .0
            .iter()
            .copied()
            .collect();
        assert_eq!(final_events, expected);
        assert!(final_events
            .windows(2)
            .all(|w| (w[0].low, w[0].high) < (w[1].low, w[1].high)));
        let touching = &world.resource::<TouchingSet>().0;
        assert_eq!(touching.len(), expected_touching.len());
        for pair in &expected_touching {
            assert!(touching.get(pair).is_some());
        }
    }
    sim.step(1);
    twin.step(1);
    assert_eq!(sim.hash(), twin.hash());
    assert!(sim.world().resource::<PublishedContacts>().0.is_empty());
    assert!(twin.world().resource::<PublishedContacts>().0.is_empty());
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
    let child_pair = Pair::new(
        EntityKey::from_entity(child),
        EntityKey::from_entity(ground),
    )
    .unwrap();
    let expected_ended = Contact::new(
        child_pair.low.to_entity(),
        child_pair.high.to_entity(),
        Phase::Ended,
    );
    assert!(sim
        .world()
        .resource::<TouchingSet>()
        .0
        .get(&child_pair)
        .is_some());
    assert_eq!(sim.world().resource::<ManifoldMetas3D>().0.len(), 1);
    assert_eq!(sim.world().resource::<ManifoldImpulses3D>().0.len(), 1);
    sim.edit(|w| {
        assert_eq!(body_of(w, child), Some(root));
        assert!(body_parts(w, root).any(|e| e == child));
        w.despawn(child);
    });
    sim.step(1);
    {
        let w = sim.world();
        assert!(w.alive(root) && w.alive(joint));
        assert_eq!(
            w.get::<Joint3D>(joint).unwrap().endpoints,
            [EntityKey::from_entity(root), EntityKey::from_entity(ground)]
        );
        assert!(w.resource::<TouchingSet>().0.get(&child_pair).is_none());
        assert!(w.resource::<ManifoldMetas3D>().0.is_empty());
        assert!(w.resource::<ManifoldImpulses3D>().0.is_empty());
        let ended: Vec<_> = w
            .resource::<PublishedContacts>()
            .0
            .iter()
            .copied()
            .collect();
        assert_eq!(ended, [expected_ended]);
    }
    // Bare follow-up step with no intervening edit stays quiet.
    sim.step(1);
    assert!(sim.world().resource::<PublishedContacts>().0.is_empty());
    // Surviving root keeps its own collider and joint ownership after child removal.
    sim.edit(|w| {
        assert_eq!(body_parts(w, root).next(), None);
        assert_eq!(body_of(w, root), Some(root));
        let mut pose = w.require::<Transform>(root).0;
        pose.translation.y = 0.05;
        w.insert(root, Transform(pose));
    });
    sim.step(1);
    let root_pair =
        Pair::new(EntityKey::from_entity(root), EntityKey::from_entity(ground)).unwrap();
    let w = sim.world();
    assert!(w.resource::<TouchingSet>().0.get(&root_pair).is_some());
    assert!(w.resource::<TouchingSet>().0.get(&child_pair).is_none());
}
