//! A binary64 reference over all eighteen triangles, using the predecessor's diagonal.
use exact_game_core::{math::Vec3, Sim, World};
use exact_game_lantern_isle::{landing, LanternIsle, IDENTITY};

type Point = [f64; 3];
type Triangle = [Point; 3];

fn triangles(engine_half: Option<usize>) -> Vec<Triangle> {
    // The predecessor's seed-seven level, sampled at X and Z = -6, -2, 2, 6.
    const HEIGHTS: [[f64; 4]; 4] = [
        [0.25, 0.75, 2.25, 2.25],
        [0., 0.5, 2., 2.],
        [0.375, 0.875, 2.375, 2.375],
        [0.125, 0.625, 2.125, 2.125],
    ];
    let vertex = |x: usize, z: usize| [4. * x as f64 - 6., HEIGHTS[z][x], 4. * z as f64 - 6.];
    let mut faces = Vec::new();
    for z in 0..3 {
        for x in 0..3 {
            let (a, b) = (vertex(x, z), vertex(x + 1, z));
            let (c, d) = (vertex(x, z + 1), vertex(x + 1, z + 1));
            if let Some(i) = engine_half {
                faces.push([[a, c, d], [a, d, b]][i]);
            } else {
                faces.extend([[a, c, b], [c, d, b]]);
            }
        }
    }
    faces
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

fn dot(a: Point, b: Point) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn edges([a, b, c]: Triangle) -> [(Point, Point); 3] {
    [(a, b), (b, c), (c, a)]
}

fn inside(t: Triangle, p: Point, n: Point) -> bool {
    edges(t)
        .into_iter()
        .all(|(a, b)| dot(cross(sub(b, a), sub(p, a)), n) >= -1e-12)
}

fn ray(t: Triangle, x: f64, z: f64) -> Option<f64> {
    let [a, b, c] = t;
    let n = cross(sub(b, a), sub(c, a));
    let y = a[1] - (n[0] * (x - a[0]) + n[2] * (z - a[2])) / n[1];
    inside(t, [x, y, z], n).then_some(y)
}

/// The orthogonal projection when inside, otherwise the nearest point on the three segments.
fn distance2(t: Triangle, p: Point) -> f64 {
    let [a, b, c] = t;
    let n = cross(sub(b, a), sub(c, a));
    if inside(t, p, n) {
        return dot(sub(p, a), n).powi(2) / dot(n, n);
    }
    edges(t)
        .into_iter()
        .map(|(a, b)| {
            let v = sub(b, a);
            let k = (dot(sub(p, a), v) / dot(v, v)).clamp(0., 1.);
            let d = sub(sub(p, a), v.map(|c| c * k));
            dot(d, d)
        })
        .fold(f64::INFINITY, f64::min)
}

fn ray_height(faces: &[Triangle], x: f64, z: f64) -> Option<f64> {
    faces.iter().filter_map(|&t| ray(t, x, z)).reduce(f64::max)
}

/// The nearest XZ point on the rectangular island brackets first contact from below.
fn reference(faces: &[Triangle], x: f64, z: f64, radius: f64) -> Option<f64> {
    if radius == 0. {
        return ray_height(faces, x, z);
    }
    let (px, pz) = (x.clamp(-6., 6.), z.clamp(-6., 6.));
    if (x - px).powi(2) + (z - pz).powi(2) > radius * radius {
        return None;
    }
    let mut lo = ray_height(faces, px, pz)?;
    let mut hi = 10.;
    for _ in 0..50 {
        let y = (lo + hi) / 2.;
        if faces
            .iter()
            .any(|&t| distance2(t, [x, y, z]) <= radius * radius)
        {
            lo = y;
        } else {
            hi = y;
        }
    }
    Some(lo)
}

fn agrees(actual: Option<f32>, reference: Option<f64>) -> bool {
    match (actual, reference) {
        (Some(a), Some(b)) => (f64::from(a) - b).abs() < 0.0001,
        (None, None) => true,
        _ => false,
    }
}

const PROBES: &[(f32, f32)] = &[
    (-5., -3.),
    (-3., -5.),
    (-4., -4.),
    (0., 0.),
    (4., 4.),
    (-4., 0.),
    (-2., 1.),
    (2., -2.),
    (5.8, 5.8),
];

fn compare(w: &mut World) {
    let faces = triangles(None);
    for &(x, z) in PROBES {
        for radius in [None, Some(0.2)] {
            let found = landing(w, Vec3::new(x, 10., z), radius);
            let expected = reference(&faces, x.into(), z.into(), radius.unwrap_or(0.).into());
            assert!(
                agrees(found, expected),
                "at {x},{z} radius {radius:?}: {found:?}, expected {expected:?}"
            );
        }
    }
    for (x, radius, hits) in [
        (6.05, None, false),
        (6.1, Some(0.2), true),
        (6.25, Some(0.2), false),
        (7., None, false),
        (7., Some(0.2), false),
    ] {
        let expected = reference(&faces, x.into(), 0., radius.unwrap_or(0f32).into());
        assert_eq!(expected.is_some(), hits);
        let found = landing(w, Vec3::new(x, 10., 0.), radius);
        assert!(
            agrees(found, expected),
            "rim {x} {radius:?}: {found:?}, expected {expected:?}"
        );
    }
}

#[test]
fn rays_and_spheres_agree_with_all_triangles_before_a_step_after_a_step_and_after_load() {
    let mut sim = Sim::new::<LanternIsle>(Default::default(), 7, IDENTITY).unwrap();
    sim.edit(compare);
    sim.step(1);
    sim.edit(compare);
    Sim::load::<LanternIsle>(&sim.save()).unwrap().edit(compare);
}

#[test]
fn seeded_wrong_ray_position_and_smaller_sphere_are_refused_by_the_reference() {
    let mut sim = Sim::new::<LanternIsle>(Default::default(), 7, IDENTITY).unwrap();
    sim.edit(|w| {
        let faces = triangles(None);
        assert!(!agrees(
            landing(w, Vec3::new(-3., 10., -4.), None),
            reference(&faces, -4., -4., 0.)
        ));
        assert!(!agrees(
            landing(w, Vec3::new(-4., 10., 0.), Some(0.1)),
            reference(&faces, -4., 0., 0.2)
        ));
    });
}

#[test]
fn seeded_rays_skipping_either_engine_half_miss_an_interior_probe() {
    let mut sim = Sim::new::<LanternIsle>(Default::default(), 7, IDENTITY).unwrap();
    sim.edit(|w| {
        for half in [0, 1] {
            let faces = triangles(Some(half));
            assert!(
                PROBES.iter().any(|&(x, z)| {
                    let actual = landing(w, Vec3::new(x, 10., z), None);
                    !agrees(actual, ray_height(&faces, x.into(), z.into()))
                }),
                "rays keeping only half {half} still agree"
            );
        }
    });
}

#[test]
fn the_fourth_lantern_falls_across_the_save_and_settles_on_the_slope() {
    use exact_game_core::Transform;
    use exact_game_lantern_isle::Piece;
    use exact_game_physics_3d::{MotionKind, RigidBody3D, Velocity3D};
    let mut sim = Sim::new::<LanternIsle>(Default::default(), 7, IDENTITY).unwrap();
    let state = |sim: &Sim| {
        sim.world()
            .query::<(&Piece, &Transform, &RigidBody3D, &Velocity3D)>()
            .iter()
            .find_map(|(_, (piece, at, body, velocity))| {
                (*piece == Piece::Lantern(3)).then(|| {
                    assert_eq!(body.motion_kind, MotionKind::DYNAMIC);
                    (at.0.translation, *velocity)
                })
            })
            .expect("the fourth lantern has a dynamic sphere body")
    };
    let (start, _) = state(&sim);
    sim.step(30);
    let (mid, falling) = state(&sim);
    assert!(falling.linear[1] < 0. && mid.y < start.y);
    sim.step(30);
    let (end, resting) = state(&sim);
    assert!(mid.y > end.y);
    assert_eq!(resting.linear, [0.; 3]);
    assert_eq!(resting.angular, [0.; 3]);
    assert_ne!(resting.flags & Velocity3D::FLAG_ASLEEP, 0);
    // The sweep already includes the sphere's radius; this lantern has no extra clearance.
    let contact = reference(&triangles(None), -4., 0., 0.2).unwrap();
    assert!((contact - 0.6399267).abs() < 0.0000001);
    assert!(
        (f64::from(end.y) - contact).abs() < 0.0001,
        "{end:?}, contact {contact}"
    );
    sim.step(1);
    assert_eq!(state(&sim), (end, resting));
}
