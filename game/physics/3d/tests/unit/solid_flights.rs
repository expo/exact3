//! The judge receives the authored surface and convex recipes separately from
//! the simulation. Heights and positions are dyadic, including the coarse shift.
use super::{
    common::*,
    field::{field_scene, Heightfield},
    generated,
};
use crate::added_hulls::AddedHulls;
use crate::capture::{self, Capture, Part, Solid};

const H: f32 = 0.25;
const R: f32 = 0.375;

#[derive(Clone, Copy)]
enum Mover {
    Ball,
    Cylinder,
    Cloud,
}

fn cloud() -> ConvexHull3D {
    let mut p = vec![Vec3::ZERO];
    for z in [-R, R] {
        p.extend([
            Vec3::new(R, -H, z),
            Vec3::new(0., H, z),
            Vec3::new(-R, -H, z),
        ]);
    }
    p.push(p[3]);
    ConvexHull3D::from_points(p).unwrap()
}

fn field(slope: f32, ridge: bool) -> (TriMesh3D, Vec<[Vec3; 3]>) {
    let mut v = Vec::new();
    for z in -2..=2 {
        for x in -2..=2 {
            let rise = if ridge && (x + z) % 2 != 0 {
                0.0625
            } else {
                0.
            };
            v.push(Vec3::new(
                x as f32 * 4.,
                rise + slope * x as f32,
                z as f32 * 4.,
            ));
        }
    }
    let mut faces = Vec::new();
    for z in 0..4 {
        for x in 0..4 {
            let a = x + 5 * z;
            faces.extend([[a, a + 5, a + 6], [a, a + 6, a + 1]]);
        }
    }
    let triangles = faces.iter().map(|t| t.map(|i| v[i as usize])).collect();
    let heights: Vec<_> = v.iter().map(|p| p.y).collect();
    (
        TriMesh3D::heightfield([4, 4], [-8.; 2], [4.; 2], &heights).unwrap(),
        triangles,
    )
}

fn run(mover: Mover) {
    for seed in (0..10).filter(|&i| capture::selected(i)) {
        let case = seed % 5;
        let offset = if seed >= 5 || case == 3 { 65536. } else { 0. };
        let elevation = if case == 3 || seed == 9 { 65536. } else { 0. };
        let slope = if case == 1 && seed >= 5 { 0.125 } else { 0. };
        for div in generated::divisions() {
            let mut sim = field_scene();
            let ids = sim.edit(|w| {
                let mut cfg = w.resource_mut::<PhysicsConfig>();
                cfg.dt = (1. / 60.) / div as f32;
                cfg.substeps = 1;
                cfg.contact_hertz = 12.;
                drop(cfg);
                let (mesh, mut triangles) = field(slope, case == 2 && seed >= 5);
                let hulls = match mover {
                    Mover::Cylinder => vec![ConvexHull3D::prism(R, H).unwrap()],
                    Mover::Cloud => vec![cloud()],
                    Mover::Ball => vec![],
                };
                w.insert_resource(Shapes3D::seal(hulls, vec![mesh]).unwrap());
                let ground = body(w, offset, elevation, 0, circle(H));
                w.insert(
                    ground,
                    ShapeRef {
                        table_kind: 2,
                        ordinal: 0,
                    },
                );
                for p in triangles.iter_mut().flatten() {
                    p.x += offset;
                    p.y += elevation;
                }
                let mut solids = vec![Solid(
                    ground.index,
                    w.require::<Transform>(ground).0,
                    vec![],
                )];
                let mut ids = vec![ground];
                let gradient = slope / 4.;
                let height = match case {
                    2 | 3 => 2.,
                    1 if matches!(mover, Mover::Ball) => {
                        -gradient + H * (1. + gradient * gradient).sqrt()
                    }
                    1 => -gradient + H + R * gradient.abs(),
                    _ => H,
                };
                for i in 0..if case == 4 { 3 } else { 1 } {
                    let x = offset + if case == 1 { -1. } else { 0.5 };
                    let e = body(w, x, elevation + height + i as f32 * 2. * H, 2, circle(H));
                    let (kind, dims) = match mover {
                        Mover::Ball => (0, [f64::from(H), 0., 0.]),
                        Mover::Cylinder => (4, [R, H, R].map(f64::from)),
                        Mover::Cloud => (3, [R, H, R].map(f64::from)),
                    };
                    if kind != 0 {
                        w.insert(
                            e,
                            ShapeRef {
                                table_kind: 1,
                                ordinal: 0,
                            },
                        );
                    }
                    select_sweep(w, e, true);
                    let speed = if case == 1 { 9. } else { 0. };
                    let down = if matches!(case, 2 | 3) { -240. } else { 0. };
                    velocity(w, e, speed, down);
                    let pose = w.require::<Transform>(e).0;
                    solids.push(Solid(e.index, pose, vec![Part(kind, dims, Pose::IDENTITY)]));
                    ids.push(e);
                }
                w.capability_mut::<Physics3D>().state.2.ccd.audit.record =
                    Capture::open(seed, div, solids, triangles);
                ids
            });
            let mut strike_time = None;
            for tick in 0..(if case == 4 { 6 } else { 3 }) * div {
                sim.step(1);
                if let Some(hit) = sim.world().resource::<Impacts>().as_slice().first() {
                    strike_time.get_or_insert(
                        (tick as f64 + f64::from(f32::from_bits(hit.toi_bits)))
                            / (60. * div as f64),
                    );
                }
                sim.edit(|w| {
                    let pp: Vec<_> = ids.iter().map(|&e| w.require::<Transform>(e).0).collect();
                    generated::end(w, &pp);
                });
            }
            let w = sim.world();
            let bottom = w.require::<Transform>(ids[1]).0.translation;
            if matches!(case, 2 | 3) {
                // The centre falls from 2 at 240 units/s. The horizontal cap,
                // sphere or cloud first reaches the sampled surface at y = H
                // plus a height in [0, 1/16]. Allow one contact slop either way.
                let hit = strike_time.expect("fast fall published no strike");
                let rise = if case == 2 && seed >= 5 { 0.0625 } else { 0. };
                let first = (2. - f64::from(H) - rise - 0.005) / 240.2;
                let last = (2. - f64::from(H) + 0.005) / 240.;
                assert!(
                    (first..=last).contains(&hit),
                    "seed {seed} division {div} struck at {hit}"
                );
            } else {
                assert!(
                    (bottom.y - elevation - H).abs() < 0.12,
                    "seed {seed} division {div}: {bottom:?}"
                );
            }
            if case == 1 {
                assert!(bottom.x > offset - 0.9, "slide held at {bottom:?}");
            }
            if case == 4 {
                let top = w.require::<Transform>(*ids.last().unwrap()).0.translation;
                assert!(
                    top.y - bottom.y > 3.5 * H,
                    "pile lost its support: {bottom:?} {top:?}"
                );
            }
        }
    }
}

#[test]
#[ignore = "run by the sweep replay"]
fn heightfields() {
    run(Mover::Ball);
}
#[test]
#[ignore = "run by the sweep replay"]
fn cylinders() {
    run(Mover::Cylinder);
}
#[test]
#[ignore = "run by the sweep replay"]
fn built_hulls() {
    run(Mover::Cloud);
}
