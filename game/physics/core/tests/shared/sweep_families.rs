//! Each case drives the ordinary step, then replays it at 1/64 of the tick.
//! The judge sees root poses and authored surfaces. It has no access to a
//! contact, direction, separation, time of impact or support query.
use super::*;
use exact_game_math::Quat;

const H: f32 = 1. / 60.;
type Point = [f64; 3];
fn xyz(v: Vec3) -> Point {
    [v.x.into(), v.y.into(), v.z.into()]
}
fn dot(a: Point, b: Point) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Matrix from the quaternion's orientation, including a non-unit representative.
struct Frame {
    origin: Point,
    rows: [Point; 3],
}
impl Frame {
    fn at(p: Pose) -> Self {
        let q = p.rotation;
        let [w, x, y, z] = [q.w, q.x, q.y, q.z].map(f64::from);
        let s = 2. / (w * w + x * x + y * y + z * z);
        Self {
            origin: xyz(p.translation),
            rows: [
                [
                    1. - s * (y * y + z * z),
                    s * (x * y - w * z),
                    s * (x * z + w * y),
                ],
                [
                    s * (x * y + w * z),
                    1. - s * (x * x + z * z),
                    s * (y * z - w * x),
                ],
                [
                    s * (x * z - w * y),
                    s * (y * z + w * x),
                    1. - s * (x * x + y * y),
                ],
            ],
        }
    }
    fn world(&self, p: Point) -> Point {
        std::array::from_fn(|i| self.origin[i] + dot(self.rows[i], p))
    }
}

#[derive(Clone, Copy)]
struct Object {
    shape: Shape,
    hull: bool,
    pose: Pose,
    child: Option<Pose>,
    centre: Vec3,
    velocity: Vec3,
    spin: Vec3,
    mobile: bool,
}
fn object(shape: Shape, at: Vec3) -> Object {
    Object {
        shape,
        hull: false,
        pose: Pose {
            translation: at,
            ..Pose::IDENTITY
        },
        child: None,
        centre: Vec3::ZERO,
        velocity: Vec3::ZERO,
        spin: Vec3::ZERO,
        mobile: false,
    }
}
fn cuboid(x: f32, y: f32, z: f32) -> Shape {
    Shape::Box {
        half: Vec3::new(x, y, z),
    }
}
fn angle(v: f32) -> Quat {
    Quat::from_axis_angle(Vec3::Z, v)
}

#[derive(Clone, Copy)]
enum Surface {
    // An upward triangle with tips (0,+/-width) and (-length,0) in x,z,
    // optionally split at its midpoint to add an interior edge.
    Triangle {
        length: f32,
        width: f32,
        split: bool,
    },
    Chain {
        width: f32,
    },
    Volumes,
}
#[derive(Clone, Copy)]
struct Case {
    parts: [Object; 2],
    surface: Surface,
    cap: u32,
    refuse: bool,
    ticks: usize,
}
fn fall(width: f32, depth: f32, mover: Shape, at: Vec3, distance: f32) -> Case {
    let fixed = object(cuboid(width, 0.5, depth), Vec3::new(-width, -0.5, 0.));
    let mut moving = object(mover, at);
    moving.mobile = true;
    moving.velocity = -Vec3::Y * (distance / H);
    Case {
        parts: [fixed, moving],
        surface: Surface::Volumes,
        cap: 16,
        refuse: false,
        ticks: 4,
    }
}

fn rec(
    w: &mut World,
    i: usize,
    div: usize,
    ids: &[Entity],
    objects: &[Object],
    surface: Surface,
    mut ts: Vec<[Vec3; 3]>,
) {
    if std::env::var_os("SWEEP_RECORD").is_none() {
        return;
    }
    use crate::capture::{Capture, Part, Solid};
    if let Surface::Triangle {
        length: l,
        width: m,
        ..
    } = surface
    {
        ts.push([
            Vec3::new(0., 0., -m),
            Vec3::new(-l, 0., 0.),
            Vec3::new(0., 0., m),
        ]);
    }
    if let Surface::Chain { width: m } = surface {
        let v = [
            Vec3::new(-m, 0., -10.),
            Vec3::new(-m, 0., 10.),
            Vec3::new(m, 0., 10.),
            Vec3::new(m, 0., -10.),
        ];
        ts.extend([[v[0], v[1], v[2]], [v[0], v[2], v[3]]]);
    }
    let mut solids = Vec::<Solid>::new();
    for (j, (o, e)) in objects.iter().zip(ids).enumerate() {
        let l = o.child.unwrap_or(Pose::IDENTITY);
        let part = match o.shape {
            Shape::Box { half: h } => Part(if o.hull { 3 } else { 2 }, xyz(h), l),
            Shape::Sphere { radius: r } => Part(0, [r as f64, 0., 0.], l),
            Shape::Capsule {
                radius: r,
                half_height: h,
            } => Part(1, [r as f64, h as f64, 0.], l),
            _ => unreachable!(),
        };
        if let Some(solid) = solids.iter_mut().find(|s| s.0 == e.index) {
            solid.2.push(part);
        } else {
            solids.push(Solid(
                e.index,
                o.pose,
                if j == 0 && !ts.is_empty() {
                    vec![]
                } else {
                    vec![part]
                },
            ));
        }
    }
    w.capability_mut::<Tier>().state.2.ccd.audit.record = Capture::open(i, div, solids, ts);
}
pub(super) fn end(w: &mut World, pp: &[Pose]) {
    if let Some(c) = &mut w.capability_mut::<Tier>().state.2.ccd.audit.record {
        c.end(pp)
    }
}
pub(super) fn divisions() -> Vec<usize> {
    std::env::var("SWEEP_DIVISIONS").map_or_else(|_| vec![1, 64], |s| vec![s.parse().unwrap()])
}
fn simulate(idx: usize, case: Case, divisions: usize) -> Result<(), StepError> {
    simulate_observed(idx, case, divisions, |_, _, _| {})
}
fn simulate_observed(
    idx: usize,
    case: Case,
    divisions: usize,
    mut observe: impl FnMut(&Sim, Entity, usize),
) -> Result<(), StepError> {
    let mut sim = scene();
    let ids = sim.edit(|w| {
        no_gravity(w);
        {
            let mut c = w.resource_mut::<PhysicsConfig>();
            c.dt = H / divisions as f32;
            c.substeps = 1;
            c.contact_hertz = 12.;
        }
        w.resource_mut::<Limits>().max_ccd_advances = case.cap;
        let mut make = |index: usize| {
            let o = case.parts[index];
            let e = body(
                w,
                o.pose.translation.x,
                o.pose.translation.y,
                if o.mobile { 2 } else { 0 },
                o.shape,
            );
            w.insert(e, Transform(o.pose));
            if o.centre != Vec3::ZERO {
                mass_centre(w, e, o.centre);
            }
            w.insert(
                e,
                Material {
                    friction: 0.,
                    restitution: 0.,
                },
            );
            if o.hull {
                let Shape::Box { half } = o.shape else {
                    unreachable!()
                };
                install_hull(w, e, half);
            }
            if let Some(local) = o.child {
                w.remove::<Collider>(e);
                let child = w.spawn((
                    Transform(local),
                    Collider::new(o.shape),
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                ));
                w.set_parent(child, Some(e)).unwrap();
            }
            if index == 0 {
                if let Surface::Triangle {
                    length,
                    width,
                    split,
                } = case.surface
                {
                    terrain(w, e, length, width, split);
                }
                if let Surface::Chain { width } = case.surface {
                    chain(w, e, width);
                }
            }
            select_sweep(w, e, true);
            motion(w, e, o.velocity, o.spin);
            e
        };
        let ids = [make(0), make(1)];
        ids
    });
    sim.edit(|w| rec(w, idx, divisions, &ids, &case.parts, case.surface, vec![]));
    for tick in 1..=case.ticks * divisions {
        sim.edit(step)?;
        publish(&mut sim, ids);
        observe(&sim, ids[1], tick);
    }
    Ok(())
}

fn publish<const N: usize>(sim: &mut Sim, ids: [Entity; N]) -> [Pose; N] {
    let poses = ids.map(|e| sim.world().require::<Transform>(e).0);
    sim.edit(|w| end(w, &poses));
    poses
}

fn check(cases: Vec<Case>) {
    for (i, case) in cases
        .into_iter()
        .enumerate()
        .filter(|(i, _)| crate::capture::selected(*i))
    {
        for divisions in divisions() {
            let result = simulate(i, case, divisions);
            if case.refuse {
                assert!(
                    matches!(result, Err(StepError::Invalid("rigid pose"))),
                    "case {i}: {result:?}"
                );
            } else {
                result.unwrap_or_else(|e| panic!("case {i}: {e:?}"));
            }
        }
    }
}

#[test]
#[ignore = "run by the sweep replay"]
fn platform_edges() {
    let mut cases = vec![];
    for tilt in [0.17, 0.41, 0.70] {
        for yaw in [-8., 0., 17.] {
            for over in [0.01, 0.10, 0.22] {
                let q = angle(-tilt);
                let corner = q.rotate(Vec3::new(0.5, -0.5, 0.));
                let mut c = fall(
                    5.,
                    5.,
                    cuboid(0.5, 0.5, 0.5),
                    Vec3::new(over - corner.x, 1. - corner.y, 0.),
                    1.03,
                );
                c.parts[1].pose.rotation = q;
                c.parts[1].velocity.x = -0.20 / H;
                c.parts[1].spin = if PLANAR { Vec3::Z } else { Vec3::Y } * yaw;
                cases.push(c);
            }
        }
    }
    check(cases);
}
#[test]
#[ignore = "run by the sweep replay"]
fn stored_rotations() {
    let mut cases = vec![];
    for s in [
        0.5, 0.99992, 0.999995, 1., 1.000005, 1.00004, 1.00009, 1.02, 4.,
    ] {
        for x in [2., 2000., 20000.] {
            let mut c = fall(x * 1.5, 2., circle(0.5), Vec3::new(x, 1.5, 0.), 0.75);
            c.parts[0].pose = Pose {
                rotation: Quat {
                    x: 0.,
                    y: 0.,
                    z: s,
                    w: 0.,
                },
                ..Pose::IDENTITY
            };
            c.surface = Surface::Volumes;
            c.refuse = (s - 1.).abs() > 0.0001;
            cases.push(c);
        }
    }
    check(cases);
}
#[test]
#[ignore = "run by the sweep replay"]
fn unused_extents() {
    let mut cases = vec![];
    for extent in [0.001, 0.03125, 0.5, 8., 4096., 32768., 100000.] {
        for tilt in [0., 0.25, 0.52] {
            let transverse = if PLANAR {
                &[(extent, 1.)][..]
            } else {
                &[(5., extent), (extent, 1.)][..]
            };
            for &(x, z) in transverse {
                let mut c = fall(
                    x,
                    z,
                    cuboid(0.4, 0.5, 0.5),
                    Vec3::new(-x.min(0.2), 1.5, 0.),
                    1.1,
                );
                c.parts[1].pose.rotation = angle(tilt);
                cases.push(c);
            }
        }
    }
    check(cases);
}
#[allow(dead_code)]
pub(super) fn mesh_cases() {
    let mut cases = vec![];
    for strip in [0.00002, 0.001, 0.004, 0.01, 0.3] {
        for width in [0.001, 0.3, 2.] {
            for split in [false, true] {
                let mut c = fall(
                    2.,
                    width,
                    cuboid(0.5, 0.5, 0.5),
                    Vec3::new(0.5 - strip, 1.5, 0.),
                    3.,
                );
                c.surface = Surface::Triangle {
                    length: 4.,
                    width,
                    split,
                };
                c.parts[0].pose = Pose::IDENTITY;
                cases.push(c);
            }
        }
    }
    check(cases);
}
fn pair(a: Object, b: Object) -> Case {
    Case {
        parts: [a, b],
        surface: Surface::Volumes,
        cap: 16,
        refuse: false,
        ticks: 2,
    }
}
#[test]
#[ignore = "run by the sweep replay"]
fn moving_spinners() {
    let mut cases = vec![];
    for spin in [2., 30., 120.] {
        for lever in [0., 0.4, 1.2] {
            for sense in [-1., 1.] {
                let mut a = object(cuboid(0.35, 0.16, 0.25), Vec3::new(-1.4, 0., 0.));
                let mut b = object(
                    Shape::Capsule {
                        radius: 0.14,
                        half_height: 0.32,
                    },
                    Vec3::new(1., 0., 0.),
                );
                a.mobile = true;
                b.mobile = true;
                a.velocity = Vec3::new(80., 2., 0.);
                b.velocity = Vec3::new(-70., -1., 0.);
                a.spin = Vec3::Z * spin;
                b.spin = Vec3::Z * (sense * spin * 0.81);
                if lever > 0. {
                    a.child = Some(Pose {
                        translation: Vec3::X * lever,
                        rotation: angle(0.69),
                        ..Pose::IDENTITY
                    });
                }
                cases.push(pair(a, b));
            }
        }
    }
    check(cases);
}
#[test]
#[ignore = "run by the sweep replay"]
fn thin_edge_on() {
    let mut cases = vec![];
    for half in [0.001, 0.004, 0.01] {
        for tilt in [0., 0.02, 0.1] {
            for speed in [0.9, 4.] {
                let mut c = fall(
                    5.,
                    2.,
                    cuboid(half, 0.63, 0.08),
                    Vec3::new(-1., 1.4, 0.),
                    speed,
                );
                c.parts[1].pose.rotation = angle(tilt);
                cases.push(c);
            }
        }
    }
    check(cases);
}
#[test]
#[ignore = "run by the sweep replay"]
fn separates_then_closes() {
    let mut cases = vec![];
    for spin in [42., 85., 150., 360.] {
        for drift in [0.12, 0.25, 0.4] {
            for sense in [-1., 1.] {
                let mut bar = object(cuboid(0.5, 0.02, 0.35), Vec3::ZERO);
                bar.mobile = true;
                bar.velocity = -Vec3::Y * drift;
                bar.spin = Vec3::Z * (spin * sense);
                cases.push(pair(bar, object(circle(0.05), Vec3::Y * 0.07)));
            }
        }
    }
    check(cases);
}
#[test]
#[ignore = "run by the sweep replay"]
fn zero_time_clamps() {
    let mut cases = vec![];
    for cap in [0, 1, 2, 4] {
        for dx in [0., 0.3] {
            for spin in [0., 4.] {
                let mut c = fall(4., 2., cuboid(0.4, 0.5, 0.3), Vec3::new(-1., 0.5, 0.), 0.06);
                c.cap = cap;
                c.parts[1].velocity.x = dx;
                c.parts[1].spin = Vec3::Z * spin;
                cases.push(c);
            }
        }
    }
    check(cases);
}

#[test]
#[ignore = "run by the sweep replay"]
fn coarse_world_coordinates() {
    let mut cases = vec![];
    for y in [131072., 262144., 524288., 1048576.] {
        let spacing = f32::from_bits(f32::to_bits(y) + 1) - y;
        for fraction in [0.51, 0.64, 0.85] {
            let radius = 0.125 - spacing * 0.88;
            let mut c = fall(
                1.,
                1.,
                circle(radius),
                Vec3::new(-0.5, y + 0.625, 0.),
                spacing * fraction,
            );
            c.parts[0].pose.translation.y = y;
            c.surface = Surface::Volumes;
            cases.push(c);
        }
    }
    for (seed, case) in cases
        .into_iter()
        .enumerate()
        .filter(|(i, _)| crate::capture::selected(*i))
    {
        for div in divisions() {
            simulate_observed(seed, case, div, |world, e, tick| {
                if div == 1 && seed >= 6 {
                    assert_eq!(
                        world.world().require::<Transform>(e).0.translation,
                        case.parts[1].pose.translation,
                        "seed {seed} tick {tick}"
                    );
                    assert_eq!(
                        world.world().require::<Velocity>(e).linear[1],
                        0.,
                        "seed {seed} tick {tick}"
                    );
                }
            })
            .unwrap();
        }
    }
}

#[test]
#[ignore = "run by the sweep replay"]
fn convex_part_pairs() {
    let mut cases = vec![];
    let build = |kind, x| {
        let h = Vec3::new(0.22, 0.17, 0.13);
        let mut o = object(
            match kind {
                0 => circle(0.19),
                1 => Shape::Capsule {
                    radius: 0.11,
                    half_height: 0.15,
                },
                _ => Shape::Box { half: h },
            },
            Vec3::X * x,
        );
        o.hull = kind == 3;
        if kind == 4 {
            o.child = Some(Pose {
                translation: Vec3::new(0.13, 0.09, 0.),
                rotation: angle(0.76),
                ..Pose::IDENTITY
            });
        }
        o
    };
    for a in 0..5 {
        for b in 0..5 {
            for both in [false, true] {
                for spin in 0..4 {
                    if !both && spin & 2 != 0 {
                        continue;
                    }
                    let mut a = build(a, -0.95);
                    let mut b = build(b, 0.95);
                    a.pose.rotation = angle(-0.37);
                    b.pose.rotation = angle(0.26);
                    a.mobile = true;
                    a.velocity = Vec3::X * (2.1 / H);
                    b.mobile = both;
                    if both {
                        b.velocity = Vec3::new(-0.3 / H, 1., 0.);
                    }
                    if spin & 1 != 0 {
                        a.spin = Vec3::Z * 44.;
                    }
                    if spin & 2 != 0 && both {
                        b.spin = if PLANAR { Vec3::Z } else { Vec3::Y } * (-63.);
                    }
                    cases.push(pair(a, b));
                }
            }
        }
    }
    check(cases);
}

// With no swept mover initially gathered, the solve sends an unswept body
// along a new path to a swept static collider.
#[test]
#[ignore = "run by the sweep replay"]
fn swept_blocker_after_the_solve() {
    for i in 0..24 {
        if !crate::capture::selected(i) {
            continue;
        }
        let height = 0.8 + 0.1 * (i % 12) as f32;
        let mut c = fall(2., 2., circle(0.12), Vec3::new(-1., height, 0.), 0.);
        if i >= 12 {
            c.parts[0].pose = Pose::IDENTITY;
            c.surface = if PLANAR {
                Surface::Chain { width: 3. }
            } else {
                Surface::Triangle {
                    length: 4.,
                    width: 2.,
                    split: i % 2 == 0,
                }
            };
        }
        for divisions in divisions() {
            let mut sim = scene();
            let ids = sim.edit(|w| {
                no_gravity(w);
                let mut cfg = w.resource_mut::<PhysicsConfig>();
                cfg.substeps = 1;
                cfg.dt = H / divisions as f32;
                cfg.max_push_out_speed = 240.;
                cfg.contact_hertz = 12.;
                drop(cfg);
                let p = c.parts[0].pose.translation;
                let ground = body(w, p.x, p.y, 0, c.parts[0].shape);
                match c.surface {
                    Surface::Chain { width } => chain(w, ground, width),
                    Surface::Triangle {
                        length,
                        width,
                        split,
                    } => terrain(w, ground, length, width, split),
                    _ => {}
                }
                select_sweep(w, ground, true);
                let ball = body(w, -1., height, 2, c.parts[1].shape);
                let anchor = body(w, -1., -3., 0, circle(0.05));
                let joint = w.spawn(());
                set(
                    w,
                    joint,
                    Joint {
                        endpoints: [anchor, ball].map(EntityKey::from_entity),
                        rest_length: 1.,
                        hertz: 0.,
                        damping_ratio: 1.,
                        ..Default::default()
                    },
                );
                let ids = [ground, ball];
                rec(w, i, divisions, &ids, &c.parts, c.surface, vec![]);
                ids
            });
            for _ in 0..divisions {
                sim.step(1);
                publish(&mut sim, ids);
            }
        }
    }
}

/// A prescribed wall approaches a stationary ball. With no attempts, a
/// clamp must retire the ball while the wall finishes its prescription.
#[test]
#[ignore = "run by the sweep replay"]
fn prescribed_zero_time() {
    for i in 0..12 {
        if !crate::capture::selected(i) {
            continue;
        }
        let direction = if i % 2 == 0 { 1. } else { -1. };
        let travel = direction * (0.6 + (i / 2) as f32 * 0.11);
        let wall = object(cuboid(0.125, 0.7, 0.5), Vec3::ZERO);
        let ball = object(circle(0.125), Vec3::X * (direction * 0.28));
        for divisions in divisions() {
            let mut sim = scene();
            let ids = sim.edit(|w| {
                no_gravity(w);
                let mut c = w.resource_mut::<PhysicsConfig>();
                c.substeps = 1;
                c.dt = H / divisions as f32;
                c.contact_hertz = 12.;
                drop(c);
                w.resource_mut::<Limits>().max_ccd_advances = 0;
                let a = body(w, 0., 0., 1, wall.shape);
                let b = body(w, ball.pose.translation.x, 0., 2, ball.shape);
                select_sweep(w, b, true);
                rec(
                    w,
                    i,
                    divisions,
                    &[a, b],
                    &[wall, ball],
                    Surface::Volumes,
                    vec![],
                );
                [a, b]
            });
            for j in 1..=divisions {
                let at = travel * j as f32 / divisions as f32;
                sim.edit(|w| {
                    let pose = Pose {
                        translation: Vec3::X * at,
                        ..Pose::IDENTITY
                    };
                    w.insert(ids[0], KinematicTarget { active: 1, pose });
                });
                sim.step(1);
                let after = publish(&mut sim, ids);
                assert_eq!(after[0].translation.x, at);
                assert!(direction * (after[1].translation.x - at) >= 0.);
            }
        }
    }
}

#[allow(dead_code)]
pub(super) fn chain_cases() {
    let mut cases = vec![];
    for width in [0.25, 2., 100.] {
        for x in [-0.99, 0., 0.99] {
            for omega in [0., 9.] {
                let mut c = fall(
                    width,
                    1.,
                    cuboid(0.15, 0.25, 0.2),
                    Vec3::new(width * x, 0.9, 0.),
                    2.,
                );
                c.parts[1].pose.rotation = angle(0.37);
                c.parts[1].spin = Vec3::Z * omega;
                c.parts[0].pose = Pose::IDENTITY;
                c.surface = Surface::Chain { width };
                cases.push(c);
            }
        }
    }
    check(cases);
}

#[test]
#[ignore = "run by the sweep replay"]
fn far_rotated_children() {
    let mut cases = vec![];
    for extent in [4096., 65536., 100000.] {
        for theta in [0.21, 0.46, 0.71, 0.85] {
            for sign in [-1., 1.] {
                for offset in [0., 0.012] {
                    let mut platform = object(cuboid(extent, 0.25, 2.), Vec3::ZERO);
                    platform.pose.rotation = angle(-theta);
                    platform.child = Some(Pose {
                        rotation: angle(theta),
                        ..Pose::IDENTITY
                    });
                    let mut ball = object(
                        circle(0.125),
                        Vec3::new(extent * sign * 0.94, 0.75 + offset, 0.),
                    );
                    ball.mobile = true;
                    ball.velocity = Vec3::new(0., -0.44 / H, 0.);
                    let mut c = pair(platform, ball);
                    c.ticks = 3;
                    cases.push(c);
                }
            }
        }
    }
    check(cases);
}

/// A prescribed long arm lifts a sphere at its tip. In the central footprint
/// the exact lowest sphere point is one radius below its centre along the
/// arm's normal. Also inspect the sphere's sampled surface on every flight.
#[test]
#[ignore = "run by the sweep replay"]
fn prescribed_rotating_arms() {
    let mut cases = 0;
    for length in [64., 32768., 100000.] {
        for initial in [0., 0.43, 0.87] {
            for turn in [0.017, 0.13, 0.7] {
                for sign in [-1., 1.] {
                    if !crate::capture::selected(cases) {
                        cases += 1;
                        continue;
                    }
                    let rotation = angle(initial);
                    let arm = Object {
                        pose: Pose {
                            rotation,
                            ..Pose::IDENTITY
                        },
                        ..object(cuboid(length, 0.125, 1.), Vec3::ZERO)
                    };
                    let tip =
                        Frame::at(arm.pose).world([f64::from(sign * length * 0.9), 0.253, 0.]);
                    let ball = object(circle(0.125), Vec3::new(tip[0] as f32, tip[1] as f32, 0.));
                    for divisions in divisions() {
                        let mut sim = scene();
                        let ids = sim.edit(|w| {
                            no_gravity(w);
                            let mut c = w.resource_mut::<PhysicsConfig>();
                            c.substeps = 1;
                            c.dt = H / divisions as f32;
                            c.contact_hertz = 12.;
                            drop(c);
                            w.resource_mut::<Limits>().max_ccd_advances = 0;
                            let a = body(w, 0., 0., 1, arm.shape);
                            w.insert(a, Transform(arm.pose));
                            let b = body(
                                w,
                                ball.pose.translation.x,
                                ball.pose.translation.y,
                                2,
                                ball.shape,
                            );
                            select_sweep(w, b, true);
                            rec(
                                w,
                                cases,
                                divisions,
                                &[a, b],
                                &[arm, ball],
                                Surface::Volumes,
                                vec![],
                            );
                            [a, b]
                        });
                        for j in 1..=divisions {
                            let target = Pose {
                                rotation: angle(
                                    initial + sign * turn * j as f32 / divisions as f32,
                                ),
                                ..Pose::IDENTITY
                            };
                            sim.edit(|w| {
                                w.insert(
                                    ids[0],
                                    KinematicTarget {
                                        active: 1,
                                        pose: target,
                                    },
                                );
                            });
                            sim.step(1);
                            assert_eq!(publish(&mut sim, ids)[0], target);
                        }
                    }
                    cases += 1;
                }
            }
        }
    }
}

/// Two boxes end inside the resting band, or cross it. The second box
/// can be static, prescribed to stay still, or closing from the other side.
fn prescribed_boxes(case: usize, div: usize) {
    let mode = (case - 24) % 3;
    let accepts = (case - 24) % 6 < 3;
    let depth = match (accepts, case >= 30) {
        (false, _) => 0.025,
        (true, false) => 0.0005,
        (true, true) => 0.004999,
    };
    let mut sim = scene();
    let (ids, starts) = sim.edit(|w| {
        no_gravity(w);
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.substeps = 1;
        c.dt = H / div as f32;
        c.contact_hertz = 12.;
        drop(c);
        let shape = cuboid(0.5, 0.5, 0.5);
        let starts = [-2., 0.];
        let a = body(w, starts[0], 0., MotionKind::KINEMATIC, shape);
        let kind = if mode == 0 {
            MotionKind::STATIC
        } else {
            MotionKind::KINEMATIC
        };
        let b = body(w, starts[1], 0., kind, shape);
        select_sweep(w, a, true);
        select_sweep(w, b, mode != 0);
        rec(
            w,
            case,
            div,
            &[a, b],
            &starts.map(|x| object(shape, Vec3::X * x)),
            Surface::Volumes,
            vec![],
        );
        ([a, b], starts)
    });
    let share = if mode == 2 { 0.5 } else { 1. };
    for j in 1..=div {
        let fraction = j as f32 / div as f32;
        let travel = (1. + depth) * fraction;
        let mut poses = [
            starts[0] + travel * share,
            starts[1] - travel * (1. - share),
        ]
        .map(|x| Pose {
            translation: Vec3::X * x,
            ..Pose::IDENTITY
        });
        if case >= 30 {
            let turn = angle(0.3 * fraction);
            let extent = 0.5 * (turn.rotate(Vec3::X).x.abs() + turn.rotate(Vec3::Y).x.abs());
            poses[0].rotation = turn;
            poses[0].translation.x -= extent - 0.5;
        }
        sim.edit(|w| {
            for k in 0..if mode == 0 { 1 } else { 2 } {
                w.insert(
                    ids[k],
                    KinematicTarget {
                        active: 1,
                        pose: poses[k],
                    },
                );
            }
        });
        let before = sim.save();
        match sim.edit(step) {
            Ok(_) => assert_eq!(publish(&mut sim, ids), poses),
            Err(error) => {
                assert!(!accepts, "within-slop corridor {case}: {error:?}");
                let [a, b] = ids.map(EntityKey::from_entity);
                assert_eq!(
                    error,
                    StepError::IncompatiblePrescribedPaths(Pair::new(a, b).unwrap())
                );
                assert_eq!(sim.save(), before);
                return;
            }
        }
    }
    assert!(accepts, "crossed the resting floor in corridor {case}");
}

/// A prescribed wall carries a swept sphere into a second, fixed wall.
/// The sphere starts between the walls. A signed distance at every accepted
/// step detects passage even after it emerges at the far side.
#[test]
#[ignore = "run by the sweep replay"]
fn prescribed_corridors() {
    for i in (24..36).filter(|i| crate::capture::selected(*i)) {
        for div in divisions() {
            prescribed_boxes(i, div);
        }
    }
    for i in 0..24 {
        if !crate::capture::selected(i) {
            continue;
        }
        let sign = if i % 2 == 0 { 1. } else { -1. };
        let distance = 0.7 + 0.16 * ((i / 2) % 3) as f32;
        let travel = distance * if i < 12 { 1.7 } else { 0.23 };
        for divisions in divisions() {
            let mut refused = false;
            let mut sim = scene();
            let ids = sim.edit(|w| {
                no_gravity(w);
                let mut c = w.resource_mut::<PhysicsConfig>();
                c.substeps = 1;
                c.dt = H / divisions as f32;
                c.contact_hertz = 12.;
                drop(c);
                w.resource_mut::<Limits>().max_ccd_advances = u32::from(i % 12 >= 6);
                let wall = cuboid(0.1, 2., 2.);
                let a = body(w, 0., 0., 1, wall);
                let b = body(w, 0.25 * sign, 0., 2, circle(0.12));
                let c = body(w, distance * sign, 0., 0, wall);
                select_sweep(w, b, true);
                rec(
                    w,
                    i,
                    divisions,
                    &[a, b, c],
                    &[
                        object(wall, Vec3::ZERO),
                        object(circle(0.12), Vec3::X * (0.25 * sign)),
                        object(wall, Vec3::X * (distance * sign)),
                    ],
                    Surface::Volumes,
                    vec![],
                );
                [a, b, c]
            });
            for j in 1..=divisions {
                let pose = Pose {
                    translation: Vec3::X * (sign * travel * j as f32 / divisions as f32),
                    ..Pose::IDENTITY
                };
                sim.edit(|w| w.insert(ids[0], KinematicTarget { active: 1, pose }));
                let before = sim.save();
                match sim.edit(step) {
                    Ok(_) => assert_eq!(publish(&mut sim, ids)[0], pose),
                    Err(StepError::PrescribedSqueeze { contact, sources }) => {
                        let [carrier, body, wall] = ids.map(EntityKey::from_entity);
                        assert_eq!(contact, Pair::new(body, wall).unwrap());
                        assert_eq!(sources, [carrier, wall]);
                        assert_eq!(sim.save(), before, "partial publication in corridor {i}");
                        refused = true;
                        break;
                    }
                    Err(e) => panic!("corridor {i}: {e:?}"),
                }
            }
            assert_eq!(refused, i < 12, "corridor {i}, divisions {divisions}");
        }
    }
}

/// The root pose is near the surface while the rounded centre of mass is
/// thousands of metres away. Include front-facing finite surface regions.
#[test]
#[ignore = "run by the sweep replay"]
fn remote_mass_centres() {
    let mut cases = vec![];
    for lever in [4096., 131072., 524288., 8388608.] {
        for side in [-1., 1.] {
            for travel in [0.15, 0.48, 1.2] {
                for surface in [false, true] {
                    let mut c = fall(2., 1., circle(0.125), Vec3::new(-0.75, 0.603, 0.), travel);
                    c.parts[1].centre = Vec3::new(0., side * lever, 0.);
                    if surface {
                        c.parts[0].pose = Pose::IDENTITY;
                        c.surface = if PLANAR {
                            Surface::Chain { width: 2. }
                        } else {
                            Surface::Triangle {
                                length: 4.,
                                width: 1.,
                                split: true,
                            }
                        };
                    }
                    cases.push(c);
                }
            }
        }
    }
    check(cases);
}

/// Two approaching convex parts sample unrelated orientations, angular
/// velocities, mass centres and child frames. Each index has its own seed.
#[test]
#[ignore = "run by the sweep replay"]
fn mixed_convex_sweeps() {
    let mut cases = vec![];
    for i in 0..512u32 {
        let mut seed = i.wrapping_add(1).wrapping_mul(0x9e37_79b9);
        let mut draw = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) as f32) * (1. / 16_777_216.)
        };
        let vector = |x, y, z| Vec3::new(x, y, if PLANAR { 0. } else { z });
        let orient = |x, y, z, a| {
            let axis = if PLANAR {
                Vec3::Z
            } else {
                Vec3::new(x, y, z).normalize_or_zero()
            };
            Quat::from_axis_angle(axis, a)
        };
        let mut build = |side: u32| {
            let kind = (i / if side == 0 { 1 } else { 5 }) % 5;
            let h = Vec3::new(
                0.035 + draw() * 0.7,
                0.04 + draw() * 0.42,
                0.04 + draw() * 0.39,
            );
            let shape = match kind {
                0 => circle(h.y),
                1 => Shape::Capsule {
                    radius: h.y,
                    half_height: h.x,
                },
                3 => cuboid(0.31, 0.27, 0.23),
                _ => Shape::Box { half: h },
            };
            let sign = if side == 0 { -1. } else { 1. };
            let mut o = object(
                shape,
                vector(sign * 2., draw() * 0.54 - 0.27, draw() * 0.48 - 0.24),
            );
            o.pose.rotation = orient(draw() - 0.5, draw() - 0.5, draw() - 0.5, 6. * draw() - 3.);
            o.hull = kind == 3;
            if kind == 4 {
                o.child = Some(Pose {
                    translation: vector(draw() - 0.5, draw() - 0.5, draw() - 0.5),
                    rotation: orient(draw() - 0.5, draw() - 0.5, draw() - 0.5, 6. * draw() - 3.),
                    ..Pose::IDENTITY
                });
            }
            o.mobile = side == 0 || i % 3 != 0;
            if o.mobile {
                o.velocity = vector(
                    -sign * (90. + 180. * draw()),
                    15. * (draw() - 0.5),
                    15. * (draw() - 0.5),
                );
                o.spin = if PLANAR {
                    Vec3::Z * (380. * (draw() - 0.5))
                } else {
                    Vec3::new(draw() - 0.5, draw() - 0.5, draw() - 0.5) * 380.
                };
                o.centre = vector(draw() - 0.5, draw() - 0.5, draw() - 0.5);
            }
            o
        };
        let mut c = pair(build(0), build(1));
        c.cap = [0, 2, 8, 32][(i % 4) as usize];
        cases.push(c);
    }
    check(cases);
}

#[allow(dead_code)]
pub(super) fn sliver_rec(
    w: &mut World,
    i: usize,
    div: usize,
    ids: [Entity; 2],
    ts: [Vec3; 3],
    p: Vec3,
) {
    rec(
        w,
        i,
        div,
        &ids,
        &[object(circle(0.1), Vec3::ZERO), object(circle(0.25), p)],
        Surface::Volumes,
        vec![ts],
    );
}

#[test]
fn crossing_prescribed_targets_refuse_the_whole_tick() {
    let mut sim = scene();
    sim.edit(|w| {
        no_gravity(w);
        let mut config = w.resource_mut::<PhysicsConfig>();
        config.substeps = 1;
        config.contact_hertz = 12.;
        drop(config);
        for sign in [-1., 1.] {
            let e = body(w, sign, 0., MotionKind::KINEMATIC, circle(0.2));
            select_sweep(w, e, true);
            let mut target = w.require::<Transform>(e).0;
            target.translation.x = -sign;
            w.insert(
                e,
                KinematicTarget {
                    active: 1,
                    pose: target,
                },
            );
        }
    });
    let before = sim.save();
    for _ in 0..2 {
        let answer = sim.edit(step);
        assert!(
            matches!(answer, Err(StepError::IncompatiblePrescribedPaths(_))),
            "{answer:?}"
        );
        assert_eq!(sim.save(), before);
    }
}

#[test]
fn a_prescribed_turn_checks_the_arc_between_touching_endpoints() {
    let mut sim = scene();
    let pair = sim.edit(|w| {
        no_gravity(w);
        let mut config = w.resource_mut::<PhysicsConfig>();
        config.substeps = 1;
        config.contact_hertz = 12.;
        drop(config);
        let shape = cuboid(0.5, 0.5, 0.5);
        let moving = body(w, -0.9995, 0., MotionKind::KINEMATIC, shape);
        let fixed = body(w, 0., 0., MotionKind::STATIC, shape);
        select_sweep(w, moving, true);
        let mut pose = w.require::<Transform>(moving).0;
        // The box presents a face at either end and the diagonal halfway round.
        pose.rotation = angle(std::f32::consts::FRAC_PI_2);
        w.insert(moving, KinematicTarget { active: 1, pose });
        Pair::new(
            EntityKey::from_entity(moving),
            EntityKey::from_entity(fixed),
        )
        .unwrap()
    });
    let before = sim.save();
    assert_eq!(
        sim.edit(step).unwrap_err(),
        StepError::IncompatiblePrescribedPaths(pair)
    );
    assert_eq!(sim.save(), before);
}

#[test]
fn a_zero_time_clamp_keeps_tangent_motion() {
    let mut sim = scene();
    let ball = sim.edit(|w| {
        no_gravity(w);
        w.resource_mut::<Limits>().max_ccd_advances = 0;
        let mut config = w.resource_mut::<PhysicsConfig>();
        config.dt = H;
        config.substeps = 1;
        config.contact_hertz = 12.;
        drop(config);
        let floor = body(w, 0., -0.25, MotionKind::STATIC, cuboid(4., 0.25, 1.));
        let ball = body(w, 0., 0.125, MotionKind::DYNAMIC, circle(0.125));
        for e in [floor, ball] {
            w.insert(
                e,
                Material {
                    friction: 0.,
                    restitution: 0.,
                },
            );
        }
        select_sweep(w, ball, true);
        motion(w, ball, Vec3::new(6., -12., 0.), Vec3::ZERO);
        ball
    });
    sim.step(1);
    let p = sim.world().require::<Transform>(ball).0.translation;
    assert!((p.x - 6. * H).abs() < 1e-5 && p.y >= 0.12, "{p:?}");
}

/// At height 0.132 the zero-budget flight clamped at time zero on twelve
/// consecutive ticks (eleven retries), leaving the sphere at its launch point.
#[test]
fn a_stationary_clamp_does_not_repeat_on_following_ticks() {
    let mut sim = scene();
    let ball = sim.edit(|w| {
        no_gravity(w);
        w.resource_mut::<Limits>().max_ccd_advances = 0;
        w.resource_mut::<PhysicsConfig>().substeps = 1;
        w.resource_mut::<PhysicsConfig>().contact_hertz = 12.;
        let floor = body(w, 0., -0.25, 0, cuboid(4., 0.25, 0.5));
        let e = body(w, 0., 0.132, 2, circle(0.125));
        for k in [floor, e] {
            w.insert(
                k,
                Material {
                    friction: 0.,
                    restitution: 0.,
                },
            );
        }
        select_sweep(w, e, true);
        motion(w, e, Vec3::new(6., -12., 0.), Vec3::ZERO);
        e
    });
    sim.step(1);
    let clamps = sim.world().resource::<SolverDiagnostics>().clamped_ccd;
    assert!(clamps > 0);
    for _ in 1..12 {
        sim.step(1);
        assert_eq!(
            sim.world().resource::<SolverDiagnostics>().clamped_ccd,
            clamps
        );
    }
    assert!((sim.world().require::<Transform>(ball).0.translation.x - 1.2).abs() < 1e-5);
}

/// A tilted capsule enters a finite face at its open rim while a second
/// sphere rides a prescribed press. Reload only one of the two trajectories.
#[test]
fn saving_each_tick_preserves_the_front_and_the_held_trajectory() {
    for seed in 0..8 {
        let mut straight = scene();
        let (edge, capsule, press, pressed) = straight.edit(|w| {
            no_gravity(w);
            w.resource_mut::<Limits>().max_ccd_advances = 0;
            w.resource_mut::<PhysicsConfig>().substeps = 1;
            w.resource_mut::<PhysicsConfig>().contact_hertz = 12.;
            let edge = body(w, if PLANAR { -1. } else { 0. }, 0., 0, circle(0.1));
            if PLANAR {
                chain(w, edge, 1.);
            } else {
                terrain(w, edge, 2., 2., false);
            }
            let e = body(
                w,
                0.25 + 0.01 * seed as f32,
                0.01,
                2,
                Shape::Capsule {
                    radius: 0.04,
                    half_height: 0.8,
                },
            );
            let mut p = w.require::<Transform>(e).0;
            p.rotation = angle(std::f32::consts::FRAC_PI_4);
            w.insert(e, Transform(p));
            select_sweep(w, e, true);
            velocity(w, e, 0., -3.4 - 0.05 * seed as f32);
            let press = body(w, 8., 0., 1, cuboid(0.25, 1., 1.));
            let ball = body(w, 8.375, 0., 2, circle(0.125));
            select_sweep(w, ball, true);
            (edge, e, press, ball)
        });
        let mut resumed = Sim::load::<Scene>(&straight.save()).unwrap();
        let mut joined = false;
        for tick in 1..=12 {
            for world in [&mut straight, &mut resumed] {
                world.edit(|w| {
                    let mut pose = w.require::<Transform>(press).0;
                    pose.translation.x += 0.05;
                    w.insert(press, KinematicTarget { active: 1, pose });
                    let audit = &mut w.capability_mut::<Tier>().state.2.ccd.audit;
                    audit.watched_body = Some(EntityKey::from_entity(pressed));
                    audit.held_intervals = 0;
                });
                world.step(1);
            }
            let front = |sim: &Sim| {
                sim.world()
                    .resource::<Metas>()
                    .0
                    .iter()
                    .find(|(k, m)| {
                        k.low == EntityKey::from_entity(edge)
                            && k.high == EntityKey::from_entity(capsule)
                            && m.count == 0
                    })
                    .map(|(k, m)| (*k, m.normal))
            };
            let live = front(&straight);
            if let Some((_, n)) = live {
                assert_eq!(n[1], 1.);
                joined |=
                    straight.edit(|w| w.capability::<Tier>().state.2.ccd.audit.held_intervals > 0);
            }
            let bytes = resumed.save();
            assert_eq!(bytes, straight.save(), "seed {seed}, tick {tick}");
            resumed = Sim::load::<Scene>(&bytes).unwrap();
            assert_eq!(
                front(&resumed),
                live,
                "loaded front, seed {seed}, tick {tick}"
            );
            assert_eq!(resumed.save(), bytes);
        }
        assert!(
            joined,
            "seed {seed} never held a body beside a retained front"
        );
    }
}

include!("prescribed_families.rs");
include!("contact_product.rs");

include!("drawn_reductions.rs");
