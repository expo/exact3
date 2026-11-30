#[path = "../../hulls/src/hulls.rs"]
#[allow(dead_code)]
mod added_hulls;
use added_hulls::AddedHulls;

mod common;
use common::*;
use exact_game_math::Quat;

#[test]
fn upright_and_lying_prisms_sleep_with_the_prism_mass() {
    let mut game = scene();
    let radius = 0.4f32;
    let half_height = 0.65f32;
    let density = 1.75f32;
    let r = f64::from(radius);
    let h = f64::from(half_height);
    let theta = std::f64::consts::TAU / 24.;
    let mass = 24. * theta.sin() * r * r * h * f64::from(density);
    let axial = mass * r * r * (2. + theta.cos()) / 6.;
    let transverse = axial / 2. + mass * h * h / 3.;
    let held = game.edit(|w| {
        floor(w);
        w.insert_resource(
            Shapes3D::seal(
                vec![ConvexHull3D::prism(radius, half_height).unwrap()],
                vec![],
            )
            .unwrap(),
        );
        let pitch = Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2);
        let facet = Quat::from_axis_angle(Vec3::Y, std::f32::consts::PI / 24.);
        let y = [half_height, radius * (std::f32::consts::PI / 24.).cos()];
        std::array::from_fn::<_, 2, _>(|i| {
            let mut def = BodyDef::new(
                Motion::Dynamic,
                Pose {
                    translation: Vec3::new(3. * i as f32, y[i] + 0.015, 0.),
                    rotation: [Quat::IDENTITY, pitch * facet][i],
                    ..Pose::IDENTITY
                },
            );
            def.mass = BodyMass::Density(density);
            let e = spawn_body(w, def, &[BodyShape::new(ShapeSource::convex(0))]).unwrap();
            let props = *w.require::<MassProps3D>(e);
            // The hull's centroid is the axis to within rounding.
            assert!(props.local_centre.iter().all(|c| c.abs() < 1e-6 * radius));
            // The hull's mass path agrees with the prism's closed form.
            let close = |a, b: f64| assert!((f64::from(a) - b).abs() < 2e-5 * b, "{a} {b}");
            close(props.inv_mass, 1. / mass);
            for (a, b) in props.inv_inertia.into_iter().zip([
                transverse.recip(),
                axial.recip(),
                transverse.recip(),
                0.,
                0.,
                0.,
            ]) {
                if b == 0. {
                    // Products of inertia vanish to within rounding.
                    assert!(f64::from(a.abs()) < 1e-5 * axial.recip(), "{a}");
                } else {
                    close(a, b);
                }
            }
            e
        })
    });
    let mut slept = [0; 2];
    for tick in 1..=120 {
        game.step(1);
        for (sleep, entity) in slept.iter_mut().zip(held) {
            if *sleep == 0 && game.world().get::<Velocity3D>(entity).unwrap().flags == FLAG_ASLEEP {
                *sleep = tick;
            }
        }
    }
    assert!(
        slept.iter().all(|&tick| tick != 0),
        "first sleep ticks {slept:?}"
    );
    let manifolds = game.edit(|w| {
        let parts = held.map(|e| EntityKey::from_entity(body_parts(w, e).next().unwrap()));
        let metas = w.resource::<ManifoldMetas3D>();
        parts.map(|part| {
            metas
                .0
                .iter()
                .find(|(key, _)| key.low == part || key.high == part)
                .map_or(0, |(_, meta)| meta.count)
        })
    });
    assert_eq!(manifolds, [4, 4], "cap and side manifold counts");
    let poses = held.map(|e| game.world().get::<Transform>(e).unwrap().0);
    let bytes = game.save();
    let mut loaded = Sim::load::<Scene>(&bytes).unwrap();
    assert_eq!(loaded.save(), bytes);
    for _ in 0..600 {
        game.step(1);
        loaded.step(1);
        assert_eq!(game.hash(), loaded.hash());
        assert_eq!(
            held.map(|e| game.world().get::<Transform>(e).unwrap().0),
            poses
        );
        assert_eq!(
            held.map(|e| game.world().get::<Velocity3D>(e).unwrap().flags),
            [FLAG_ASLEEP; 2]
        );
    }
    println!("prism sleeps at {slept:?}, mass {mass}, axial {axial}, transverse {transverse}");
}

fn side_impact(swept: bool) -> Option<Impact> {
    let mut game = scene();
    game.edit(|w| {
        w.insert_resource(Gravity3D::default());
        w.insert_resource(
            Shapes3D::seal(vec![ConvexHull3D::prism(0.5, 1.).unwrap()], vec![]).unwrap(),
        );
        spawn_body(
            w,
            BodyDef::new(Motion::Static, Pose::IDENTITY),
            &[BodyShape::new(ShapeSource::convex(0))],
        )
        .unwrap();
        let mut def = BodyDef::new(
            Motion::Dynamic,
            Pose {
                translation: Vec3::new(-2., 0., 0.),
                ..Pose::IDENTITY
            },
        );
        def.linear_velocity = Vec3::new(180., 0., 0.);
        def.swept = swept;
        spawn_body(w, def, &[BodyShape::new(Shape::Sphere { radius: 0.1 })]).unwrap();
    });
    game.step(1);
    let world = game.world();
    let impacts = world.resource::<Impacts>();
    assert!(impacts.as_slice().len() <= 1);
    impacts.as_slice().first().copied()
}

#[test]
fn a_swept_ball_hits_the_prism_side() {
    let good = |impact: Option<Impact>| impact.is_some_and(|hit| hit.normal[0].abs() > 0.98);
    assert!(good(side_impact(true)));
    assert!(
        !good(side_impact(false)),
        "the seed omits the sweep from the same encounter"
    );
}

#[cfg(debug_assertions)]
fn cylinder_queries_work(retained: u32, visit_all: bool) -> [u64; 2] {
    let mut game = scene();
    game.edit(|w| {
        w.insert_resource(
            Shapes3D::seal(vec![ConvexHull3D::prism(0.5, 0.5).unwrap()], vec![]).unwrap(),
        );
        for i in 0..retained {
            let at = Pose {
                translation: Vec3::X * (10. * i as f32),
                ..Pose::IDENTITY
            };
            spawn_body(
                w,
                BodyDef::new(Motion::Static, at),
                &[BodyShape::new(ShapeSource::convex(0))],
            )
            .unwrap();
        }
    });
    game.step(1);
    let start = std::time::Instant::now();
    let counted = {
        let mut count = [0; 2];
        for i in 0..if visit_all { retained } else { 1 } {
            let (hits, work) = query_counted(
                &mut game,
                Query::Nearest {
                    point: Vec3::new(10. * i as f32 + 1., 0.125, 0.),
                    max_distance: 1.,
                },
                QueryFilter::ALL,
                1,
            )
            .unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].distance, 0.5);
            count[0] += work.parts;
            count[1] += work.feature_tests;
        }
        count
    };
    println!("{retained} cylinders: {counted:?}, {:?}", start.elapsed());
    counted
}

#[cfg(debug_assertions)]
fn has_local_cylinder_query_work(counts: [[u64; 2]; 2]) -> bool {
    counts[0] == counts[1] && counts[0][0] == 1 && (1..=512).contains(&counts[0][1])
}

#[cfg(debug_assertions)]
#[test]
fn a_nearest_query_tests_only_the_cylinder_it_reaches() {
    assert!(has_local_cylinder_query_work(
        [8, 64].map(|n| cylinder_queries_work(n, false))
    ));
    assert!(!has_local_cylinder_query_work(
        [8, 64].map(|n| cylinder_queries_work(n, true))
    ));
}

/// A prism laid along a slope a third of the way between two sides rocks
/// onto a side. At the default friction it stops there on slopes up to 3
/// degrees; from 4 degrees the rocking carries it over the next corner and it
/// rolls away.
fn on_a_slope(degrees: f32) -> (f32, bool) {
    let mut game = scene();
    let slope = Quat::from_axis_angle(Vec3::Z, degrees.to_radians());
    let held = game.edit(|w| {
        w.insert_resource(
            Shapes3D::seal(vec![ConvexHull3D::prism(0.4, 0.6).unwrap()], vec![]).unwrap(),
        );
        let ground = spawn_body(
            w,
            BodyDef::new(
                Motion::Static,
                Pose {
                    rotation: slope,
                    ..Pose::IDENTITY
                },
            ),
            &[BodyShape::new(Shape::Box {
                half: Vec3::new(40., 0.5, 4.),
            })],
        )
        .unwrap();
        let _ = ground;
        // Lying along Z, turned a third of the way between two sides.
        let lying = Quat::from_axis_angle(Vec3::X, std::f32::consts::FRAC_PI_2)
            * Quat::from_axis_angle(Vec3::Y, std::f32::consts::PI / 36.);
        let up = slope.rotate(Vec3::Y);
        let def = BodyDef::new(
            Motion::Dynamic,
            Pose {
                translation: up * (0.5 + 0.41),
                rotation: slope * lying,
                ..Pose::IDENTITY
            },
        );
        spawn_body(w, def, &[BodyShape::new(ShapeSource::convex(0))]).unwrap()
    });
    let mut asleep = false;
    for _ in 0..600 {
        game.step(1);
        asleep |= game.world().get::<Velocity3D>(held).unwrap().flags == FLAG_ASLEEP;
    }
    let at = game.world().get::<Transform>(held).unwrap().0.translation;
    (at.length(), asleep)
}

#[test]
fn an_unseated_prism_stops_on_a_side_on_a_shallow_slope() {
    for degrees in [0., 3.] {
        let (moved, slept) = on_a_slope(degrees);
        println!("{degrees} degrees: moved to {moved}, asleep {slept}");
        assert!(slept && moved < 1., "{degrees} degrees: {moved} {slept}");
    }
    // The control: from 4 degrees the same start rolls away.
    let (moved, slept) = on_a_slope(4.);
    println!("4 degrees: moved to {moved}, asleep {slept}");
    assert!(!slept && moved > 5., "{moved} {slept}");
}

/// Each added hull replaces the part of a sleeping block that a sleeping
/// crate rests on, beside a sleeper elsewhere: the call succeeds, names the
/// new hull, and the next step wakes exactly the block and its passenger.
/// Replacing a part of a body that is gone is refused with the rows intact.
#[test]
fn an_added_hull_replacing_a_supporting_part_wakes_exactly_what_it_touches() {
    for (ordinal, name) in [(1u32, "prism"), (2, "point hull")] {
        let mut game = scene();
        let [block, passenger, far] = game.edit(|w| {
            floor(w);
            let cloud = vec![
                Vec3::new(-0.5, -0.5, -0.5),
                Vec3::new(0.5, -0.5, -0.5),
                Vec3::new(-0.5, -0.5, 0.5),
                Vec3::new(0.5, -0.5, 0.5),
                Vec3::new(0., 0.5, 0.),
            ];
            let hulls = vec![
                ConvexHull3D::prism(0.5, 0.5).unwrap(),
                ConvexHull3D::prism(0.45, 0.5).unwrap(),
                ConvexHull3D::from_points(cloud).unwrap(),
            ];
            w.insert_resource(Shapes3D::seal(hulls, vec![]).unwrap());
            let at = |x: f32, y: f32| Pose {
                translation: Vec3::new(x, y, 0.),
                ..Pose::IDENTITY
            };
            let solid = |w: &mut World, x, y, shape: BodyShape| {
                spawn_body(w, BodyDef::new(Motion::Dynamic, at(x, y)), &[shape]).unwrap()
            };
            let block = solid(w, 0., 0.5, BodyShape::new(ShapeSource::convex(0)));
            let crate_box = Shape::Box {
                half: Vec3::splat(0.2),
            };
            let passenger = solid(w, 0., 1.2, BodyShape::new(crate_box));
            let far = solid(w, 6., 0.2, BodyShape::new(crate_box));
            [block, passenger, far]
        });
        let asleep =
            |game: &Sim, e: Entity| game.world().get::<Velocity3D>(e).unwrap().flags == FLAG_ASLEEP;
        let mut ticks = 0;
        while ![block, passenger, far].iter().all(|&e| asleep(&game, e)) {
            assert!(ticks < 600, "{name}: the scene never sleeps");
            game.step(1);
            ticks += 1;
        }
        let before = game.save();
        let gone = game.edit(|w| {
            let e = w.spawn(());
            replace_shape(
                w,
                e,
                0,
                BodyShape::new(ShapeSource::convex(ordinal)),
                BodyMass::Density(1.),
            )
        });
        assert_eq!(gone, Err(StepError::Invalid("body root")), "{name}");
        game.edit(|w| {
            let result = replace_shape(
                w,
                block,
                0,
                BodyShape::new(ShapeSource::convex(ordinal)),
                BodyMass::Density(1.),
            );
            assert_eq!(result, Ok(()), "{name}");
            let part = body_parts(w, block).next().unwrap();
            assert_eq!(
                *w.require::<ShapeRef>(part),
                ShapeRef {
                    table_kind: 1,
                    ordinal
                },
                "{name}"
            );
        });
        assert_ne!(game.save(), before, "{name}: the edit is in the save");
        game.step(1);
        let woken: Vec<bool> = [block, passenger, far]
            .iter()
            .map(|&e| !asleep(&game, e))
            .collect();
        println!("{name}: slept after {ticks} ticks; woken block, passenger, far: {woken:?}");
        assert_eq!(woken, [true, true, false], "{name}");
    }
}

#[test]
fn unrepresentable_prism_dimensions_name_the_repair() {
    for (radius, half_height) in [
        (0., 1.),
        (1., f32::INFINITY),
        (1e-30, 1e-30),
        (f32::MAX, 1.),
    ] {
        assert!(matches!(
            ConvexHull3D::prism(radius, half_height),
            Err(StepError::Invalid(reason)) if reason.contains("prism") && reason.contains(". ")
        ));
    }
}

/// Inspect the sealed vertices, independently of the recipe's trigonometry.
/// The farthest corner and nearest side bound every horizontal direction.
#[test]
fn every_prism_side_meets_the_recorded_radial_error() {
    use exact_game_data::{Data, Reader};
    for radius in [0.03125, 0.4, 8., 1024.] {
        let height = radius * 0.75;
        let hull = ConvexHull3D::prism(radius, height).unwrap();
        let bytes = exact_game_data::encode(&hull);
        let mut reader = Reader::new(&bytes);
        let vertices = Vec::<Vec3>::decode(&mut reader).unwrap();
        let faces = Vec::<Vec<u32>>::decode(&mut reader).unwrap();
        assert_eq!((vertices.len(), faces.len()), (48, 26));
        let r = f64::from(radius);
        let allowance = 4. * f64::from(f32::EPSILON) * r;
        let inradius = r * (std::f64::consts::PI / 24.).cos();
        for (i, &v) in vertices[..24].iter().enumerate() {
            let next = vertices[(i + 1) % 24];
            let [x, z, u, w] = [v.x, v.z, next.x, next.z].map(f64::from);
            assert!((x.hypot(z) - r).abs() <= allowance);
            let mid_side = (x * w - z * u).abs() / (u - x).hypot(w - z);
            assert!((mid_side - inradius).abs() <= allowance);
            assert_eq!(v.y, -height);
            assert_eq!(vertices[i + 24], Vec3::new(v.x, height, v.z));
        }
    }
}
