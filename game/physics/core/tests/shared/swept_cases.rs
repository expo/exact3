//! Identical motions on the XY plane of each tier.
use super::*;

pub(super) fn configure(w: &mut World, dt: f32) {
    no_gravity(w);
    let mut c = w.resource_mut::<PhysicsConfig>();
    c.dt = dt;
    c.substeps = 1;
    c.quiet_ticks = u16::MAX.into();
    c.contact_hertz = (0.2 / dt).min(30.);
}

pub(super) fn mover(w: &mut World, at: [f32; 2], shape: Shape, v: [f32; 2]) -> Entity {
    let e = body(w, at[0], at[1], MotionKind::DYNAMIC, shape);
    let mut r = *w.require::<Rigid>(e);
    r.ccd_mode = CcdMode::SWEPT;
    set(w, e, r);
    velocity(w, e, v[0], v[1]);
    e
}

fn position(sim: &Sim, e: Entity) -> Vec3 {
    sim.world().require::<Transform>(e).0.translation
}

#[test]
fn a_thin_pair_keeps_its_side() {
    let mut crossed = Vec::new();
    for (name, shape, half, offset) in [
        ("round", circle(0.0005), 0.0005, 0.),
        ("plates", block(0.001, 0.5), 0.001, 0.),
        ("grazing plates", block(0.001, 0.5), 0.001, 0.95),
        (
            "capsules",
            Shape::Capsule {
                radius: 0.001,
                half_height: 0.5,
            },
            0.001,
            0.,
        ),
        (
            "grazing capsules",
            Shape::Capsule {
                radius: 0.001,
                half_height: 0.5,
            },
            0.001,
            0.95,
        ),
    ] {
        let mut sim = scene();
        let [a, b] = sim.edit(|w| {
            configure(w, 1. / 60.);
            [
                mover(w, [-0.003 - half, offset], shape, [0.27, 0.]),
                mover(w, [0.003 + half, 0.], shape, [-0.27, 0.]),
            ]
        });
        sim.step(1);
        let side = position(&sim, b).x - position(&sim, a).x;
        println!("{name} centre separation {side}");
        if side <= 0. || side > 2. * half + 0.0001 {
            crossed.push((name, side));
        }
    }
    assert!(crossed.is_empty(), "crossed: {crossed:?}");
}

#[test]
fn a_rebounding_body_closes_the_geometric_gap() {
    let mut sim = scene();
    let e = sim.edit(|w| {
        configure(w, 0.001);
        let floor = floor(w);
        let e = mover(w, [0., 0.254], circle(0.25), [0., -2.]);
        for b in [floor, e] {
            w.insert(
                b,
                Material {
                    friction: 0.,
                    restitution: 1.,
                },
            );
        }
        e
    });
    for tick in 1..=6 {
        sim.step(1);
        let gap = position(&sim, e).y - 0.25;
        let v = sim.world().require::<Speed>(e).linear[1];
        let expected = (0.004 - tick as f32 * 0.002).abs();
        println!("tick {tick} gap {gap} speed {v}");
        assert!(
            (gap - expected).abs() < 2e-5 && (tick != 1 || v < -1.99),
            "tick {tick} gap {gap} speed {v}"
        );
    }
}

#[test]
fn both_redirected_paths_reach_the_middle() {
    let mut sim = scene();
    let [a, b] = sim.edit(|w| {
        configure(w, 1. / 60.);
        [-1., 1.].map(|sign| {
            let e = mover(w, [sign, 0.], circle(0.05), [0., 144.]);
            // Project (0,144) on the diagonal tangent: both move 1.2
            // horizontally and vertically, short of the other's old X.
            let pivot = body(w, sign * 11., 10., MotionKind::STATIC, circle(0.05));
            let j = w.spawn(());
            set(
                w,
                j,
                Joint {
                    endpoints: [pivot, e].map(EntityKey::from_entity),
                    rest_length: 200f32.sqrt(),
                    hertz: 0.,
                    damping_ratio: 1.,
                    ..Default::default()
                },
            );
            e
        })
    });
    sim.step(1);
    let (a, b) = (position(&sim, a), position(&sim, b));
    let side = b.x - a.x;
    println!("two redirected bodies: {a:?}, {b:?}");
    assert!(
        (0.095..0.11).contains(&side) && a.y > 0.9 && b.y > 0.9,
        "side {side}"
    );
}

#[test]
fn slow_contact_with_a_clamped_blocker() {
    let mut failures = Vec::new();
    let mut carried = None;
    for (rate, incoming, tangent) in [
        (0., 0., 5.),
        (0.1, -0.08, 0.),
        (0.1, 0., 0.),
        (0.1, 0., -5.),
        (0.1, 0., 5.),
    ] {
        let mut sim = scene();
        let e = sim.edit(|w| {
            configure(w, 0.05);
            w.resource_mut::<PhysicsConfig>().max_push_out_speed = 0.;
            let wall = body(
                w,
                0.,
                0.,
                if rate == 0. {
                    MotionKind::STATIC
                } else {
                    MotionKind::KINEMATIC
                },
                block(0.1, 2.),
            );
            w.insert(
                wall,
                Material {
                    friction: 0.,
                    restitution: 0.,
                },
            );
            if rate != 0. {
                w.insert(
                    wall,
                    KinematicTarget {
                        active: 1,
                        pose: Pose {
                            rotation: Quat::from_axis_angle(Vec3::Z, rate * 0.05),
                            ..Pose::IDENTITY
                        },
                    },
                );
            }
            let blocker = mover(
                w,
                [-0.33, 0.],
                Shape::Capsule {
                    radius: 0.25,
                    half_height: 0.003,
                },
                [0.02, tangent],
            );
            spin(w, blocker, 4.);
            mover(w, [-0.84, 0.], circle(0.25), [0.5, incoming])
        });
        sim.step(1);
        let speed = sim.world().require::<Speed>(e).linear[1];
        let hits = sim.world().resource::<Impacts>().as_slice().len();
        let clamps = sim.world().resource::<SolverDiagnostics>().clamped_ccd;
        // The contact is at most the blocker's centre offset plus its
        // radius, core half-length and normal travel from the carrier pivot.
        let surface = rate * (0.33 + 0.25 + 0.003 + 0.02 * 0.05);
        // The moving carrier supplies the contact-point speed after
        // attachment. Neither sign of the blocker's former tangent survives.
        let bound = incoming.abs().max(surface);
        let wrong_direction = rate > 0. && speed > 1e-5;
        if rate > 0. && incoming == 0. {
            let reference = *carried.get_or_insert(speed);
            assert!((reference - speed).abs() <= 1e-5);
        }
        println!("carrier {rate} tangent {tangent} incoming {incoming} outgoing {speed}, bound {bound}, {hits} impacts, {clamps} clamps");
        if hits == 0 || clamps == 0 || speed.abs() > bound + 1e-5 || wrong_direction {
            failures.push((rate, speed, hits, clamps));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn touching_nonturning_pair_emits_no_impact() {
    let mut sim = scene();
    sim.edit(|w| {
        configure(w, 1. / 240.);
        mover(w, [0., 0.], circle(0.25), [0.01, 0.]);
        body(w, 0.5, 0., MotionKind::STATIC, circle(0.25));
    });
    sim.step(1);
    let hits = sim.world().resource::<Impacts>().as_slice().len();
    let contacts = sim.world().resource::<PublishedContacts>().0.len();
    println!("touching pair: {hits} impacts, {contacts} contact events");
    assert_eq!((hits, contacts), (0, 1));
}

#[test]
fn a_stationary_box_keeps_sleepers_out_of_its_pairs() {
    let mut sim = scene();
    let sleepers = sim.edit(|w| {
        configure(w, 1. / 60.);
        mover(w, [0., 0.], block(5., 0.1), [0., 0.]);
        [(-3., 2.), (0., -1.5), (2., 2.)].map(|(x, y)| {
            let e = body(w, x, y, MotionKind::DYNAMIC, circle(0.2));
            set(
                w,
                e,
                Speed {
                    flags: FLAG_ASLEEP,
                    ..Default::default()
                },
            );
            e
        })
    });
    let initial = sim.save();
    sim.step(1);
    let awake = sleepers
        .iter()
        .filter(|&&e| sim.world().require::<Speed>(e).flags & FLAG_ASLEEP == 0)
        .count();
    let report = tool_report(&mut sim).report;
    println!(
        "{awake} sleepers woken, {} active bodies",
        report.active_bodies
    );
    assert_eq!((awake, report.active_bodies), (0, 1));
    // Admission charges each active pair. A successful repeat at quota
    // zero proves the exact count, including pairs without manifolds.
    let mut sim = Sim::load::<Scene>(&initial).unwrap();
    sim.edit(|w| w.resource_mut::<Limits>().max_active_pairs = 0);
    sim.step(1);
}

#[derive(Clone, Copy, PartialEq)]
enum LandingMotion {
    Free,
    Frozen,
    Launched,
}

fn short_face(degrees: f32, swept: bool, motion: LandingMotion) -> (f32, f32, f32) {
    let mut sim = scene();
    let tilt = degrees.to_radians();
    let e = sim.edit(|w| {
        body(w, 0., -0.5, MotionKind::STATIC, block(0.59, 0.5));
        let e = mover(
            w,
            [0., 0.2 + 0.4 * tilt.sin()],
            Shape::Capsule {
                radius: 0.2,
                half_height: 0.4,
            },
            [0., 0.],
        );
        if !swept {
            let mut r = *w.require::<Rigid>(e);
            r.ccd_mode = 0;
            set(w, e, r);
        }
        let mut pose = w.require::<Transform>(e).0;
        pose.rotation = Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2 + tilt);
        w.insert(e, Transform(pose));
        e
    });
    let first = sim.world().require::<Transform>(e).0;
    let mut launched = false;
    let mut nearest = f32::INFINITY;
    let mut depth = 0f32;
    let mut lift = 0f32;
    for _ in 0..90 {
        sim.step(1);
        let mut pose = sim.world().require::<Transform>(e).0;
        if motion == LandingMotion::Frozen {
            pose = first;
            sim.edit(|w| w.insert(e, Transform(pose)));
        }
        if motion == LandingMotion::Launched
            && !launched
            && pose.rotation.rotate(Vec3::Y).y.abs() <= 0.5
        {
            pose.translation.y += 1.;
            sim.edit(|w| w.insert(e, Transform(pose)));
            launched = true;
        }
        let ends = [-0.4, 0.4].map(|y| pose.transform(Vec3::Y * y));
        for end in ends {
            if end.x.abs() <= 0.59 {
                depth = depth.max(0.2 - end.y);
            }
        }
        let high = ends[0].y.max(ends[1].y) - 0.2;
        lift = lift.max(high - 0.8 * tilt.sin());
        if ends.iter().all(|p| p.x.abs() <= 0.59) {
            nearest = nearest.min(high);
        }
    }
    println!("angle {degrees} swept {swept} nearest {nearest} depth {depth} lift {lift}");
    (nearest, depth, lift)
}

fn judge_short_face((nearest, depth, lift): (f32, f32, f32)) -> Result<(), &'static str> {
    if lift > 0.01 {
        Err("lift")
    } else if depth > 0.008 {
        Err("depth")
    } else if nearest > 0.008 {
        Err("missed")
    } else {
        Ok(())
    }
}

#[test]
fn a_tilted_capsule_settles_on_a_short_face() {
    for degrees in [29.9, 30.1] {
        for swept in [false, true] {
            assert_eq!(
                judge_short_face(short_face(degrees, swept, LandingMotion::Free)),
                Ok(())
            );
        }
    }
}

#[test]
fn a_capsule_frozen_or_launched_at_the_angle_change_is_refused() {
    for (motion, reason) in [
        (LandingMotion::Frozen, "missed"),
        (LandingMotion::Launched, "lift"),
    ] {
        assert_eq!(
            judge_short_face(short_face(30.1, true, motion)),
            Err(reason)
        );
    }
}

#[test]
fn a_second_plane_that_stops_the_root_also_stops_its_velocity() {
    let mut sim = scene();
    let ball = sim.edit(|w| {
        configure(w, 0.25);
        w.resource_mut::<Limits>().max_ccd_advances = 0;
        body(w, -0.1, 0., MotionKind::STATIC, block(0.1, 2.));
        body(w, 0., -0.1, MotionKind::STATIC, block(2., 0.1));
        mover(w, [0.3, 0.4], circle(0.1), [-2., -4.])
    });
    sim.step(1);
    let at = position(&sim, ball);
    assert!((at.x - 0.1).abs() < 0.005 && (at.y - 0.1).abs() < 0.005);
    let v = sim.world().require::<Speed>(ball).linear;
    assert!(v.into_iter().all(|x| x == 0.), "{v:?}");
}
