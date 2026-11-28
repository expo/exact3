//! A save written by a build of `main`: bodies of every convex kind resting
//! and sliding with friction on a mesh of many triangles, with warm-started
//! contacts on interior edges, vertices and faces. Loaded here, it continues
//! as `main` continued it, to the bounds stated below; the difference is the
//! mesh repair (a body crossing a cluster meets its faces, named by the
//! cluster's face), and a saved contact's impulse survives the renaming.
#[path = "../../hulls/src/hulls.rs"]
#[allow(dead_code)]
mod added_hulls;
use added_hulls::AddedHulls;

mod common;
use common::*;
use exact_game_math::Quat;

/// Written by a build of `main` (`record_mesh_save`, run there).
const SAVE: &str = include_str!("main-mesh/mesh.save.hex");
const MAIN: &str = include_str!("main-mesh/mesh.obs");
const TICKS: usize = 40;
/// How far this build's continuation may differ from `main`'s through every
/// tick, measured, as (position, velocity). Unswept resting bodies keep
/// their warm start and continue as `main` did. The unswept sliders depart
/// where they cross interior vertices `main` clipped a patch at (the hull,
/// at tick 25). Swept bodies differ from the first tick: one touching a mesh
/// within the slop is certified against that floor where `main` stopped it
/// at each substep's end.
const RESTING: (f32, f32) = (2e-5, 1e-6);
const SLIDING: (f32, f32) = (0.02, 0.35);
const SWEPT: (f32, f32) = (0.5, 2.5);

/// Grid vertex `(x, z)` of the mesh, interior ones moved in its plane.
fn vertex(x: u32, z: u32) -> Vec3 {
    let inner = x > 0 && z > 0 && x < 8 && z < 8;
    let k = (x * 13 + z * 7) as f32;
    let (jx, jz) = if inner {
        ((k * 0.61).sin() * 0.3, (k * 0.29).cos() * 0.3)
    } else {
        (0., 0.)
    };
    Vec3::new(x as f32 - 4. + jx, 0., z as f32 - 4. + jz)
}

fn mesh() -> TriMesh3D {
    let mut v = Vec::new();
    let n = 8u32;
    for x in 0..=n {
        for z in 0..=n {
            v.push(vertex(x, z));
        }
    }
    let id = |x: u32, z: u32| x * (n + 1) + z;
    let mut t = Vec::new();
    for x in 0..n {
        for z in 0..n {
            let [a, b, c, d] = [id(x, z), id(x, z + 1), id(x + 1, z), id(x + 1, z + 1)];
            if (x + z) % 2 == 0 {
                t.extend([[a, b, c], [c, b, d]]);
            } else {
                t.extend([[a, b, d], [a, d, c]]);
            }
        }
    }
    TriMesh3D::seal(v, t).unwrap()
}

fn hex_prism() -> ConvexHull3D {
    let mut v = Vec::new();
    for y in [-0.15f32, 0.15] {
        for k in 0..6 {
            let a = k as f32 * std::f32::consts::FRAC_PI_3;
            v.push(Vec3::new(0.2 * a.cos(), y, 0.2 * a.sin()));
        }
    }
    let mut faces = vec![(0..6).collect::<Vec<u32>>(), (6..12).rev().collect()];
    for k in 0..6 {
        let j = (k + 1) % 6;
        faces.push(vec![k, k + 6, j + 6, j]);
    }
    ConvexHull3D::seal(v, faces).unwrap()
}

/// Twelve bodies: each kind resting centred over an interior vertex, and
/// each kind sliding at 1.5 units/s from one, friction 0.5, alternately
/// swept; the scene runs 30 ticks before the save.
fn scene_before_save() -> Sim {
    let mut sim = scene();
    sim.edit(|w| {
        let cloud = [[1., 1., 1.], [-1., -1., 1.], [1., -1., -1.], [-1., 1., -1.]]
            .map(|[x, y, z]| Vec3::new(x, y, z) * 0.15)
            .to_vec();
        w.insert_resource(
            Shapes3D::seal(
                vec![
                    hex_prism(),
                    ConvexHull3D::prism(0.15, 0.15).unwrap(),
                    ConvexHull3D::from_points(cloud).unwrap(),
                ],
                vec![mesh()],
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
        let kinds: [(Shape, Option<u32>, f32); 6] = [
            (circle(0.2), None, 0.2),
            (
                Shape::Capsule {
                    radius: 0.12,
                    half_height: 0.2,
                },
                None,
                0.12,
            ),
            (
                Shape::Box {
                    half: Vec3::new(0.25, 0.15, 0.2),
                },
                None,
                0.15,
            ),
            (circle(1.), Some(0), 0.15),
            (circle(1.), Some(1), 0.15),
            (circle(1.), Some(2), 0.15),
        ];
        for (i, &(shape, hull, rest)) in kinds.iter().enumerate() {
            for sliding in [false, true] {
                let at = vertex(1 + i as u32, if sliding { 5 } else { 2 });
                let e = body(w, at.x, rest + 0.01, MotionKind::DYNAMIC, shape);
                let mut pose = w.require::<Transform>(e).0;
                pose.translation.z = at.z;
                // The point hull rests on a face; the capsule lies down.
                pose.rotation = match i {
                    1 => Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2),
                    5 => {
                        Quat::from_axis_angle(Vec3::new(1., 0., -1.).normalize_or_zero(), 0.9553166)
                    }
                    _ => Quat::from_axis_angle(Vec3::Y, 0.3 * i as f32),
                };
                w.insert(e, Transform(pose));
                if let Some(ordinal) = hull {
                    w.insert(
                        e,
                        ShapeRef {
                            table_kind: 1,
                            ordinal,
                        },
                    );
                }
                if (i + usize::from(sliding)) % 2 == 1 {
                    let mut r = *w.require::<RigidBody3D>(e);
                    r.ccd_mode = CcdMode::SWEPT;
                    set(w, e, r);
                }
                if sliding {
                    velocity(w, e, 0.9, 0.);
                    let mut v = *w.require::<Velocity3D>(e);
                    v.linear[2] = 1.2;
                    set(w, e, v);
                }
            }
        }
    });
    sim.step(30);
    sim
}

/// Each tick's step report and every body's position and velocity.
fn observe(sim: &mut Sim, ticks: usize) -> Vec<String> {
    let mut bodies = Vec::new();
    sim.world().query::<&RigidBody3D>().for_each_entity(|e, r| {
        if r.motion_kind == MotionKind::DYNAMIC {
            bodies.push(e)
        }
    });
    (0..ticks)
        .map(|tick| {
            sim.step(1);
            let w = sim.world();
            let mut line = format!(
                "{tick} impacts {} contacts {}",
                w.resource::<Impacts>().as_slice().len(),
                w.resource::<ManifoldMetas3D>().0.iter().count()
            );
            for &e in &bodies {
                let p = w.require::<Transform>(e).0.translation;
                let v = w.require::<Velocity3D>(e).linear;
                line += &format!(
                    " {:?} {:?} {:?} {:?} {:?} {:?}",
                    p.x, p.y, p.z, v[0], v[1], v[2]
                );
            }
            line
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    let digits: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    digits
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}
fn unhex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    digits
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
        .collect()
}

#[test]
#[ignore = "records the fixture from the build that saves it"]
fn record_mesh_save() {
    let sim = scene_before_save();
    let save = sim.save();
    let mut loaded = Sim::load::<Scene>(&save).unwrap();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/main-mesh");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mesh.save.hex"), hex(&save)).unwrap();
    std::fs::write(
        dir.join("mesh.obs"),
        observe(&mut loaded, TICKS).join("\n") + "\n",
    )
    .unwrap();
}

/// Each body's largest position and velocity difference from `main`'s at
/// each tick, bodies in spawn order.
fn differences(lines: &[String]) -> Vec<Vec<(f32, f32)>> {
    lines
        .iter()
        .zip(MAIN.lines())
        .map(|(ours, theirs)| {
            let numbers = |l: &str| -> Vec<f32> {
                l.split_whitespace()
                    .skip(5)
                    .map(|x| x.parse().unwrap())
                    .collect()
            };
            let (a, b) = (numbers(ours), numbers(theirs));
            assert_eq!(a.len(), b.len());
            a.chunks(6)
                .zip(b.chunks(6))
                .map(|(x, y)| {
                    let d = |r: std::ops::Range<usize>| {
                        r.map(|k| (x[k] - y[k]).abs()).fold(0f32, f32::max)
                    };
                    (d(0..3), d(3..6))
                })
                .collect()
        })
        .collect()
}

/// Body `b` is kind `b / 2`, sliding when odd, and swept when the two
/// differ in parity: 0 resting unswept, 1 sliding unswept, 2 swept.
fn class(b: usize) -> usize {
    if (b / 2 + b % 2) % 2 == 1 {
        2
    } else {
        b % 2
    }
}

/// The worst position and velocity difference over every tick of each
/// class of body.
fn worst(lines: &[String]) -> [(f32, f32); 3] {
    let mut out = [(0f32, 0f32); 3];
    for tick in differences(lines) {
        for (b, (dp, dv)) in tick.into_iter().enumerate() {
            let w = &mut out[class(b)];
            *w = (w.0.max(dp), w.1.max(dv));
        }
    }
    out
}

/// The save holds contacts `main` named by interior edges and vertices of
/// the mesh's one cluster, so loading it exercises their renaming.
#[test]
fn a_main_save_holds_contacts_on_interior_edges_and_vertices() {
    let loaded = Sim::load::<Scene>(&unhex(SAVE)).unwrap();
    let w = loaded.world();
    let edges = w
        .resource::<ManifoldMetas3D>()
        .0
        .iter()
        .flat_map(|(_, m)| m.features[..usize::from(m.count)].to_vec())
        .filter(|f| f[0] % 7 < 6)
        .count();
    assert!(edges > 0, "no saved contact names an edge or vertex");
}

#[test]
fn a_main_save_on_a_mesh_continues_as_main_continued_it() {
    let mut loaded = Sim::load::<Scene>(&unhex(SAVE)).unwrap();
    let lines = observe(&mut loaded, TICKS);
    assert_eq!(lines.len(), MAIN.lines().count());
    let found = worst(&lines);
    println!("resting, sliding, swept: {found:?}");
    for (got, bound) in found.into_iter().zip([RESTING, SLIDING, SWEPT]) {
        assert!(got.0 <= bound.0 && got.1 <= bound.1, "{found:?}");
    }
}

/// Seed: the same save with every saved contact's features renamed beyond
/// any triangle, so no impulse is matched, takes the resting bodies past
/// their stated bound.
#[test]
fn a_save_whose_contacts_lose_their_warm_start_is_refused() {
    let mut loaded = Sim::load::<Scene>(&unhex(SAVE)).unwrap();
    loaded.edit(|w| {
        let mut metas = w.resource_mut::<ManifoldMetas3D>();
        let all: Vec<_> = metas.0.iter().map(|(k, m)| (*k, *m)).collect();
        for (k, mut m) in all {
            for f in m.features.iter_mut() {
                f[0] = u32::MAX - f[0];
            }
            metas.0.insert(k, m);
        }
    });
    let lines = observe(&mut loaded, TICKS);
    let [resting, ..] = worst(&lines);
    assert!(
        resting.0 > RESTING.0 || resting.1 > RESTING.1,
        "the cold start stayed within the bound: {resting:?}"
    );
}
