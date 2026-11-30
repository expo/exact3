//! Swept bodies of every convex kind (sphere, capsule, box, hull, prism and
//! point hull) against meshes: a tessellated floor, a faceted bowl, a floor
//! meeting a wall, and two triangles 2^20 apart. They fall at speeds up to
//! tunnelling, graze at shallow angles, spin, settle under gravity from a
//! hair above, are pushed across creases and swing on a joint. Each tick is
//! judged in binary64 from the authored geometry: a support point more than
//! twice the slop behind a face it lies over, while the body's centre is in
//! front of that face, is a body sunk into the mesh; a centre that passes
//! from the front of a face to behind it, within the face, is a crossing.
#[path = "../../hulls/src/hulls.rs"]
#[allow(dead_code)]
mod added_hulls;
use added_hulls::AddedHulls;

mod common;
#[path = "common/field.rs"]
mod field;
use common::*;
use exact_game_math::Quat;
use field::{field_scene, Heightfield};

const SLOP: f64 = 0.005;
/// How far behind a face a support point may sit: twice the depth a resting
/// contact holds.
const WRONG_SIDE: f64 = 2. * SLOP;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Sphere,
    Capsule,
    Box,
    Hull,
    Prism,
    PointHull,
}
const KINDS: [Kind; 6] = [
    Kind::Sphere,
    Kind::Capsule,
    Kind::Box,
    Kind::Hull,
    Kind::Prism,
    Kind::PointHull,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ground {
    Field,
    SampledBowl,
    /// 16 by 16 unit cells at height zero, interior vertices moved in plane.
    Floor,
    /// A bowl of strips 0.75 wide on a circle of radius 10.
    Bowl,
    /// A floor of four quads meeting a wall at x = 2.
    Corner,
    /// An upward right triangle with legs of `leg` and another 2^20 away
    /// along X.
    Far,
}
const GROUNDS: [Ground; 4] = [Ground::Floor, Ground::Bowl, Ground::Corner, Ground::Far];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    /// Thrown down at `speed`, a third of it sideways, spinning.
    Fall,
    /// Thrown from just above at `speed`, a degree or five below the
    /// horizontal.
    Graze,
    /// Released two hundredths above the surface, at rest, under gravity.
    Settle,
    /// Resting and pushed sideways by a constant force across the creases.
    Push,
    /// Swung into the surface on a distance joint from a second body.
    Joint,
}
const MOTIONS: [Motion; 5] = [
    Motion::Fall,
    Motion::Graze,
    Motion::Settle,
    Motion::Push,
    Motion::Joint,
];
const SPEEDS: [f32; 4] = [4., 30., 120., 240.];

#[derive(Clone, Copy, Debug)]
struct Case {
    kind: Kind,
    ground: Ground,
    motion: Motion,
    speed: f32,
    seed: u32,
}

/// A seeded wrong step through the same judge: at tick 5 the body is put
/// with its support 0.05 below the surface it is over, or 0.6 below it, its
/// centre then behind the face.
#[derive(Clone, Copy, PartialEq)]
enum Seed {
    None,
    Buried,
    Through,
}

struct Lcg(u64);
impl Lcg {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Triangles in binary64, each with its front normal.
struct Faces(Vec<([[f64; 3]; 3], [f64; 3])>);

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn wide(v: Vec3) -> [f64; 3] {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

impl Faces {
    fn new(v: &[Vec3], t: &[[u32; 3]]) -> Self {
        Self(
            t.iter()
                .map(|tri| {
                    let p = tri.map(|i| wide(v[i as usize]));
                    let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                    let l = dot(n, n).sqrt();
                    (p, n.map(|x| x / l))
                })
                .collect(),
        )
    }
    /// The signed distance of `p` from each face whose prism holds it.
    fn over(&self, p: [f64; 3]) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.0.iter().enumerate().filter_map(move |(i, (t, n))| {
            let inside = (0..3).all(|k| {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                dot(cross(sub(b, a), sub(p, a)), *n) >= -1e-12
            });
            inside.then(|| (i, dot(sub(p, t[0]), *n)))
        })
    }
}

fn ground(which: Ground, leg: f32) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let mut v = Vec::new();
    let mut t = Vec::new();
    let mut grid = |v: &mut Vec<Vec3>, nx: u32, nz: u32, at: &dyn Fn(u32, u32) -> Vec3| {
        let base = v.len() as u32;
        for x in 0..=nx {
            for z in 0..=nz {
                v.push(at(x, z));
            }
        }
        let id = |x: u32, z: u32| base + x * (nz + 1) + z;
        for x in 0..nx {
            for z in 0..nz {
                let [a, b, c, d] = [id(x, z), id(x, z + 1), id(x + 1, z), id(x + 1, z + 1)];
                if (x + z) % 2 == 0 {
                    t.extend([[a, b, c], [c, b, d]]);
                } else {
                    t.extend([[a, b, d], [a, d, c]]);
                }
            }
        }
    };
    match which {
        Ground::Floor => {
            let mut rng = Lcg(7);
            grid(&mut v, 16, 16, &|x, z| {
                let edge = x == 0 || z == 0 || x == 16 || z == 16;
                let j = if edge { 0. } else { 0.3 };
                let (jx, jz) = {
                    // In-plane moves, fixed by the vertex's place.
                    let k = (x * 17 + z * 31) as f32;
                    ((k * 0.37).sin() * j, (k * 0.71).cos() * j)
                };
                Vec3::new(x as f32 - 8. + jx, 0., z as f32 - 8. + jz)
            });
            let _ = rng.unit();
        }
        Ground::Field => grid(&mut v, 16, 16, &|x, z| {
            let x = x as f32 - 8.;
            Vec3::new(x, x.abs() * 0.0625, z as f32 - 8.)
        }),
        Ground::Bowl | Ground::SampledBowl => grid(&mut v, 20, 8, &|x, z| {
            let px = (x as f32 - 10.) * 0.75;
            Vec3::new(px, 10. - (100. - px * px).sqrt(), z as f32 - 4.)
        }),
        Ground::Corner => {
            grid(&mut v, 4, 4, &|x, z| {
                Vec3::new(x as f32 - 2., 0., z as f32 - 2.)
            });
            // The wall at x = 2 faces -X, toward the floor.
            grid(&mut v, 4, 4, &|y, z| Vec3::new(2., y as f32, z as f32 - 2.));
        }
        Ground::Far => {
            let far = (1u32 << 20) as f32;
            for x in [0., far] {
                let base = v.len() as u32;
                v.extend([
                    Vec3::new(x, 0., 0.),
                    Vec3::new(x, 0., leg),
                    Vec3::new(x + leg, 0., 0.),
                ]);
                t.push([base, base + 1, base + 2]);
            }
        }
    }
    (v, t)
}

/// The body's shape, its support points in its own frame and its rounding.
fn shape(kind: Kind) -> (Shape, Vec<Vec3>, f32) {
    match kind {
        Kind::Sphere => (circle(0.1), vec![Vec3::ZERO], 0.1),
        Kind::Capsule => (
            Shape::Capsule {
                radius: 0.08,
                half_height: 0.15,
            },
            (0..=8)
                .map(|i| Vec3::new(0., -0.15 + 0.3 * i as f32 / 8., 0.))
                .collect(),
            0.08,
        ),
        Kind::Box => (
            Shape::Box {
                half: Vec3::new(0.15, 0.1, 0.12),
            },
            (0..8)
                .map(|i| {
                    let s = |b: u32, h: f32| if i & b == 0 { -h } else { h };
                    Vec3::new(s(1, 0.15), s(2, 0.1), s(4, 0.12))
                })
                .collect(),
            0.,
        ),
        Kind::Hull => (circle(1.), hex_points(), 0.),
        Kind::Prism => (circle(1.), prism_points(), 0.),
        Kind::PointHull => (circle(1.), point_hull_points(), 0.),
    }
}
fn hex_points() -> Vec<Vec3> {
    let mut v = Vec::new();
    for y in [-0.1f32, 0.1] {
        for k in 0..6 {
            let a = k as f32 * std::f32::consts::FRAC_PI_3;
            v.push(Vec3::new(0.14 * a.cos(), y, 0.14 * a.sin()));
        }
    }
    v
}
fn hex() -> ConvexHull3D {
    let mut faces = vec![(0..6).collect::<Vec<u32>>(), (6..12).rev().collect()];
    for k in 0..6 {
        let j = (k + 1) % 6;
        faces.push(vec![k, k + 6, j + 6, j]);
    }
    ConvexHull3D::seal(hex_points(), faces).unwrap()
}
fn prism_points() -> Vec<Vec3> {
    (0..48)
        .map(|i| {
            let a = (i % 24) as f32 * std::f32::consts::TAU / 24.;
            let y = if i < 24 { -0.12 } else { 0.12 };
            Vec3::new(0.1 * a.cos(), y, 0.1 * a.sin())
        })
        .collect()
}
fn point_hull_points() -> Vec<Vec3> {
    [[1., 1., 1.], [-1., -1., 1.], [1., -1., -1.], [-1., 1., -1.]]
        .map(|[x, y, z]| Vec3::new(x, y, z) * 0.1)
        .to_vec()
}
fn hull_ordinal(kind: Kind) -> Option<u32> {
    match kind {
        Kind::Hull => Some(0),
        Kind::Prism => Some(1),
        Kind::PointHull => Some(2),
        _ => None,
    }
}

fn spawn(w: &mut World, kind: Kind, at: Vec3, turn: Quat, swept: bool) -> Entity {
    let (s, ..) = shape(kind);
    let e = body(w, at.x, at.y, MotionKind::DYNAMIC, s);
    w.insert(
        e,
        Transform(Pose {
            translation: at,
            rotation: turn,
            ..Pose::IDENTITY
        }),
    );
    if let Some(ordinal) = hull_ordinal(kind) {
        w.insert(
            e,
            ShapeRef {
                table_kind: 1,
                ordinal,
            },
        );
    }
    if swept {
        let mut r = *w.require::<RigidBody3D>(e);
        r.ccd_mode = CcdMode::SWEPT;
        set(w, e, r);
    }
    e
}

/// Where a case starts: over the ground's middle, or over the first far
/// triangle's interior.
fn origin(g: Ground) -> Vec3 {
    match g {
        Ground::Far => Vec3::new(1.5, 0., 1.5),
        Ground::Corner => Vec3::new(1.0, 0., 0.3),
        Ground::Bowl | Ground::SampledBowl => Vec3::new(-2.0, 10. - (100f32 - 4.).sqrt(), 0.3),
        Ground::Field | Ground::Floor => Vec3::new(0.2, 0., -0.3),
    }
}

/// What a run saw: its failures and whether it touched the mesh.
struct Run {
    failures: Vec<String>,
    touched: bool,
}

fn run(case: Case, seed: Seed) -> Run {
    let (v, t) = ground(case.ground, 6.);
    let faces = Faces::new(&v, &t);
    let mut rng = Lcg(u64::from(case.seed) * 2654435761 + 1);
    let field = matches!(case.ground, Ground::Field | Ground::SampledBowl);
    let mut sim = if field { field_scene() } else { scene() };
    let mesh = match case.ground {
        Ground::Field => {
            let heights: Vec<_> = (0..=16)
                .flat_map(|_| (-8i32..=8).map(|x| x.abs() as f32 * 0.0625))
                .collect();
            TriMesh3D::heightfield([16; 2], [-8.; 2], [1.; 2], &heights).unwrap()
        }
        Ground::SampledBowl => {
            // The reference enumerates strips down Z. The recipe consumes rows along X.
            let heights: Vec<_> = (0..=8)
                .flat_map(|z| (0..=20).map(move |x| (x, z)))
                .map(|(x, z)| v[9 * x + z].y)
                .collect();
            TriMesh3D::heightfield([20, 8], [-7.5, -4.], [0.75, 1.], &heights).unwrap()
        }
        _ => TriMesh3D::seal(v, t).unwrap(),
    };
    let base = origin(case.ground);
    let swept = true;
    let (bodies, ticks) = sim.edit(|w| {
        w.insert_resource(
            Shapes3D::seal(
                vec![
                    hex(),
                    ConvexHull3D::prism(0.1, 0.12).unwrap(),
                    ConvexHull3D::from_points(point_hull_points()).unwrap(),
                ],
                vec![mesh],
            )
            .unwrap(),
        );
        let ground = body(w, 0., 0., MotionKind::STATIC, circle(1.));
        w.insert(
            ground,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        let turn = Quat::from_axis_angle(
            Vec3::new(rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5).normalize_or_zero(),
            rng.unit() * std::f32::consts::TAU,
        );
        let side = Vec3::new(rng.unit() - 0.5, 0., rng.unit() - 0.5).normalize_or_zero()
            * (case.speed / 3.);
        let spin = Vec3::new(rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5) * 30.;
        let (lift, linear, angular, ticks) = match case.motion {
            Motion::Fall => (1.0, Vec3::new(side.x, -case.speed, side.z), spin, 40),
            Motion::Graze => {
                let down = (1. + 4. * rng.unit()).to_radians();
                let dir = Vec3::new(1., 0., 0.3).normalize_or_zero();
                let v = dir * (case.speed * down.cos());
                (
                    0.02,
                    Vec3::new(v.x, -case.speed * down.sin(), v.z),
                    Vec3::ZERO,
                    40,
                )
            }
            Motion::Settle => (0.02, Vec3::ZERO, Vec3::ZERO, 90),
            Motion::Push | Motion::Joint => (0.3, Vec3::ZERO, Vec3::ZERO, 90),
        };
        let at = base + Vec3::new(0., 0.25 + lift, 0.);
        let e = spawn(w, case.kind, at, turn, swept);
        set(
            w,
            e,
            Velocity3D {
                linear: [linear.x, linear.y, linear.z],
                angular: [angular.x, angular.y, angular.z],
                ..Default::default()
            },
        );
        let mut bodies = vec![e];
        match case.motion {
            Motion::Push => {
                let f = Vec3::new(1., 0., 0.4).normalize_or_zero() * (2. + case.speed);
                set(
                    w,
                    e,
                    Forces3D {
                        force: [f.x, 0., f.z],
                        torque: [0.; 3],
                    },
                );
            }
            Motion::Joint => {
                let other = spawn(w, Kind::Sphere, at + Vec3::new(-0.6, 0.4, 0.), turn, swept);
                set(
                    w,
                    other,
                    Velocity3D {
                        linear: [case.speed, -case.speed * 0.5, 0.],
                        ..Default::default()
                    },
                );
                let joint = w.spawn(());
                set(
                    w,
                    joint,
                    Joint3D {
                        endpoints: [e, other].map(EntityKey::from_entity),
                        rest_length: 0.7,
                        hertz: 6.,
                        damping_ratio: 0.5,
                        ..Default::default()
                    },
                );
                bodies.push(other);
            }
            _ => {}
        }
        (bodies, ticks)
    });
    let kinds: Vec<Kind> = std::iter::once(case.kind)
        .chain((bodies.len() > 1).then_some(Kind::Sphere))
        .collect();
    let mut out = Run {
        failures: Vec::new(),
        touched: false,
    };
    let centres = |sim: &Sim| -> Vec<[f64; 3]> {
        bodies
            .iter()
            .map(|&e| wide(sim.world().require::<Transform>(e).0.translation))
            .collect()
    };
    let mut before = centres(&sim);
    for tick in 0..ticks {
        sim.step(1);
        if seed != Seed::None && tick == 5 {
            let e = bodies[0];
            sim.edit(|w| {
                let mut pose = w.require::<Transform>(e).0;
                let low = support_low(case.kind, pose, &faces);
                // Every body reaches at most 0.3 from its centre.
                let drop = match seed {
                    Seed::Buried => low + 0.05,
                    _ => low + 0.6,
                };
                pose.translation.y -= drop as f32;
                w.insert(e, Transform(pose));
            });
        }
        let now = centres(&sim);
        for (b, (&e, &kind)) in bodies.iter().zip(&kinds).enumerate() {
            let pose = sim.world().require::<Transform>(e).0;
            let (_, points, round) = shape(kind);
            for &p in &points {
                let p = wide(pose.transform(p));
                for (i, d) in faces.over(p) {
                    let d = d - f64::from(round);
                    let centre = dot(sub(now[b], faces.0[i].0[0]), faces.0[i].1);
                    out.touched |= d < 0.02;
                    if centre > 0. && d < -WRONG_SIDE {
                        out.failures
                            .push(format!("tick {tick} body {b} sunk {d:.4} behind face {i}"));
                    }
                }
            }
            for (i, h1) in faces.over(now[b]) {
                let h0 = dot(sub(before[b], faces.0[i].0[0]), faces.0[i].1);
                if h0 > 0. && h1 < 0. {
                    out.failures
                        .push(format!("tick {tick} body {b} crossed face {i}"));
                }
            }
        }
        before = now;
        if !out.failures.is_empty() {
            break;
        }
    }
    out
}

/// The lowest support point's height above the faces it is over.
fn support_low(kind: Kind, pose: Pose, faces: &Faces) -> f64 {
    let (_, points, round) = shape(kind);
    points
        .iter()
        .flat_map(|&p| faces.over(wide(pose.transform(p))).map(|(_, d)| d))
        .fold(f64::INFINITY, f64::min)
        - f64::from(round)
}

fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    let mut seed = 1;
    for &kind in &KINDS {
        for &ground in &GROUNDS {
            for &motion in &MOTIONS {
                for &speed in &SPEEDS {
                    // Settling and pushing do not need four speeds of throw.
                    if matches!(motion, Motion::Settle) && speed != SPEEDS[0] {
                        continue;
                    }
                    out.push(Case {
                        kind,
                        ground,
                        motion,
                        speed,
                        seed,
                    });
                    seed += 1;
                }
            }
        }
    }
    out
}

/// The generated corpus; the hourly row runs it in release.
#[test]
#[ignore = "hourly: the mesh sweep corpus"]
fn no_generated_sweep_crosses_or_sinks_into_a_mesh() {
    let all = cases();
    let (mut failed, mut touched) = (Vec::new(), 0);
    for &case in &all {
        let r = run(case, Seed::None);
        touched += usize::from(r.touched);
        if !r.failures.is_empty() {
            failed.push(format!("{case:?}: {}", r.failures[0]));
        }
    }
    println!(
        "{} runs, {touched} touched a mesh, {} failed",
        all.len(),
        failed.len()
    );
    assert!(failed.is_empty(), "{failed:#?}");
    assert!(
        touched * 10 >= all.len() * 9,
        "only {touched} runs met a mesh"
    );
}

/// Seeds: on every ground, a settling body of every kind put with its
/// support 0.05 under the surface is refused as sunk, and one put with its
/// centre under it as a crossing.
#[test]
fn the_judge_refuses_a_buried_and_a_crossed_body() {
    for kind in KINDS {
        for ground in GROUNDS
            .into_iter()
            .chain([Ground::Field, Ground::SampledBowl])
        {
            let case = Case {
                kind,
                ground,
                motion: Motion::Settle,
                speed: 4.,
                seed: 3,
            };
            for (seed, word) in [(Seed::Buried, "sunk"), (Seed::Through, "crossed")] {
                let r = run(case, seed);
                assert!(
                    r.failures.iter().any(|f| f.contains(word)),
                    "{case:?} {word}: {:?}",
                    r.failures
                );
            }
        }
    }
}

/// A radius-0.1 sphere falling at 240 units/s from height 2 onto an upward
/// unit right triangle at (x, z) = (0.25, 0.25), with a second triangle of
/// the same mesh at x = 2^20, lands on the first and never crosses it.
#[test]
fn a_sphere_falls_onto_a_triangle_of_a_mesh_with_a_far_triangle() {
    let (v, t) = ground(Ground::Far, 1.);
    let faces = Faces::new(&v, &t);
    let mut sim = scene();
    let ball = sim.edit(|w| {
        w.insert_resource(Shapes3D::seal(vec![], vec![TriMesh3D::seal(v, t).unwrap()]).unwrap());
        let g = body(w, 0., 0., MotionKind::STATIC, circle(1.));
        w.insert(
            g,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        let e = spawn(
            w,
            Kind::Sphere,
            Vec3::new(0.25, 2., 0.25),
            Quat::IDENTITY,
            true,
        );
        set(
            w,
            e,
            Velocity3D {
                linear: [0., -240., 0.],
                ..Default::default()
            },
        );
        e
    });
    for _ in 0..30 {
        sim.step(1);
        let p = sim.world().require::<Transform>(ball).0.translation;
        let low = support_low(
            Kind::Sphere,
            Pose {
                translation: p,
                ..Pose::IDENTITY
            },
            &faces,
        );
        assert!(
            p.y > 0. && low > -WRONG_SIDE,
            "the sphere crossed: {p:?} {low}"
        );
    }
    let p = sim.world().require::<Transform>(ball).0.translation;
    assert!((p.y - 0.1).abs() < 0.01, "the sphere rests at {p:?}");
}

/// A swept sphere of radius 0.01 four binary32 units in the last place above
/// a flat face, gravity and damping off, closing at 9e-7 units/s: its support
/// stays within the slop of the face and its centre in front of it.
#[test]
fn a_sphere_four_ulps_above_a_face_closing_slowly_stays_on_it() {
    let (v, t) = ground(Ground::Floor, 1.);
    let faces = Faces::new(&v, &t);
    let mut sim = scene();
    let r = 0.01f32;
    let mut y = r;
    for _ in 0..4 {
        y = f32::from_bits(y.to_bits() + 1);
    }
    let ball = sim.edit(|w| {
        no_gravity(w);
        w.insert_resource(Shapes3D::seal(vec![], vec![TriMesh3D::seal(v, t).unwrap()]).unwrap());
        let g = body(w, 0., 0., MotionKind::STATIC, circle(1.));
        w.insert(
            g,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        let e = body(w, 0.2, y, MotionKind::DYNAMIC, circle(r));
        let mut b = *w.require::<RigidBody3D>(e);
        b.ccd_mode = CcdMode::SWEPT;
        b.linear_damping = 0.;
        b.angular_damping = 0.;
        set(w, e, b);
        set(
            w,
            e,
            Velocity3D {
                linear: [0., -9e-7, 0.],
                ..Default::default()
            },
        );
        e
    });
    let mut lowest = f64::INFINITY;
    for _ in 0..120 {
        sim.step(1);
        let p = sim.world().require::<Transform>(ball).0.translation;
        let low = wide(p)[1] - f64::from(r);
        lowest = lowest.min(low);
        assert!(p.y > 0., "the centre crossed the face: {p:?}");
        assert!(faces.over(wide(p)).count() > 0);
    }
    println!("lowest support {lowest:e}");
    assert!(lowest > -SLOP, "the support reached {lowest}");
}

/// A sphere of radius 0.25 centred at (1.10, 0.24, 0.50) beside a flat unit
/// square split along its diagonal clears the square's rim by 0.01: the
/// diagonal gives it no contact, and nothing pushes it.
#[test]
fn an_interior_diagonal_gives_no_support_beyond_an_exposed_rim() {
    let v = vec![
        Vec3::new(0., 0., 0.),
        Vec3::new(0., 0., 1.),
        Vec3::new(1., 0., 1.),
        Vec3::new(1., 0., 0.),
    ];
    let t = vec![[0, 1, 2], [0, 2, 3]];
    let mut sim = scene();
    let ball = sim.edit(|w| {
        no_gravity(w);
        w.insert_resource(Shapes3D::seal(vec![], vec![TriMesh3D::seal(v, t).unwrap()]).unwrap());
        let g = body(w, 0., 0., MotionKind::STATIC, circle(1.));
        w.insert(
            g,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        let e = body(w, 1.10, 0.24, MotionKind::DYNAMIC, circle(0.25));
        let mut pose = w.require::<Transform>(e).0;
        pose.translation.z = 0.5;
        w.insert(e, Transform(pose));
        e
    });
    sim.step(1);
    let w = sim.world();
    let v = w.require::<Velocity3D>(ball).linear;
    assert_eq!(v, [0.; 3], "the sphere was pushed");
    assert_eq!(
        w.require::<Transform>(ball).0.translation,
        Vec3::new(1.10, 0.24, 0.5)
    );
}

#[test]
#[ignore = "hourly: the heightfield sweep corpus"]
fn no_generated_sweep_crosses_or_sinks_into_a_field() {
    let (mut count, mut touched) = (0, 0);
    for mut case in cases() {
        case.ground = match case.ground {
            Ground::Floor => Ground::Field,
            Ground::Bowl => Ground::SampledBowl,
            _ => continue,
        };
        let result = run(case, Seed::None);
        assert!(
            result.failures.is_empty(),
            "{case:?}: {:?}",
            result.failures
        );
        count += 1;
        touched += usize::from(result.touched);
    }
    println!("{touched} of {count} runs touched the field");
    assert!(count > 0 && touched * 10 >= count * 9);
}
