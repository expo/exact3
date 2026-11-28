//! What one body-terrain pair costs a tick on a field that is not flat, at
//! sizes eightfold apart: the parts the narrow phase visits, the terrain tree
//! nodes and triangles a contact walks, the regions a sweep certifies, the
//! candidates a cold rebuild walks, and each query kind's parts and feature
//! tests. A field's work is the cells a body covers, at any size.
use crate::fallback_tests::common::{block, body, circle, scene, velocity, Sim};
use crate::*;
use exact_game_collide::Shape;

/// A corrugated grid of `nx` by `nz` unit cells centred on the origin: its
/// heights, row by row along +X.
pub(crate) fn corrugated(nx: u32, nz: u32) -> Vec<f32> {
    let mut heights = Vec::new();
    for j in 0..=nz {
        for i in 0..=nx {
            let (x, z) = (i as f32, j as f32);
            heights.push(
                0.3 * (x * 0.9).sin() * (z * 0.7).cos() + 0.05 * ((i * 7 + j * 3) % 5) as f32,
            );
        }
    }
    heights
}

/// The same grid sealed as one triangle mesh, each cell split along the
/// diagonal from its least corner to its greatest.
pub(crate) fn corrugated_mesh(nx: u32, nz: u32) -> TriMesh3D {
    let heights = corrugated(nx, nz);
    let (ox, oz) = (nx as f32 * 0.5, nz as f32 * 0.5);
    let mut v = Vec::new();
    for j in 0..=nz {
        for i in 0..=nx {
            v.push(V::new(
                i as f32 - ox,
                heights[(j * (nx + 1) + i) as usize],
                j as f32 - oz,
            ));
        }
    }
    let id = |i: u32, j: u32| j * (nx + 1) + i;
    let mut t = Vec::new();
    for j in 0..nz {
        for i in 0..nx {
            let [a, b, c, d] = [id(i, j), id(i + 1, j), id(i, j + 1), id(i + 1, j + 1)];
            t.extend([[a, c, d], [a, d, b]]);
        }
    }
    TriMesh3D::seal(v, t).unwrap()
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Ground {
    Mesh,
}

/// A world with one terrain body of `nx` by `nz` cells, a ball rolling on
/// it, a block left to sleep on it and a swept ball landing on it.
fn world(ground: Ground, (nx, nz): (u32, u32)) -> (Sim, [Entity; 3]) {
    let mut sim = scene();
    let bodies = sim.edit(|w| {
        match ground {
            Ground::Mesh => {
                w.insert_resource(Shapes3D::seal(vec![], vec![corrugated_mesh(nx, nz)]).unwrap());
                let floor = body(w, 0., 0., 0, circle(1.));
                w.insert(
                    floor,
                    ShapeRef {
                        table_kind: 2,
                        ordinal: 0,
                    },
                );
            }
        }
        let ball = body(w, -2., 1.2, 2, circle(0.3));
        velocity(w, ball, 2., 0.);
        let block = body(w, 2., 1.0, 2, block(0.4, 0.4));
        let swept = body(w, 0., 2.5, 2, circle(0.2));
        let mut r = *w.require::<RigidBody3D>(swept);
        r.ccd_mode = CcdMode::SWEPT;
        set(w, swept, r);
        velocity(w, swept, 1., -30.);
        [ball, block, swept]
    });
    (sim, bodies)
}

/// One tick's counts: narrow-phase part visits, tree node visits, triangle
/// tests, sweep regions and cold-rebuild visits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Counts {
    pub parts: u64,
    pub nodes: u64,
    pub triangles: u64,
    pub regions: u64,
    pub cold: u64,
}
fn counted(sim: &mut Sim) -> Counts {
    sim.edit(|w| {
        let s = &mut w.capability_mut::<Physics3D>().state.2;
        for g in [&mut s.geometry, &mut s.ccd.geometry] {
            g.node_visits = 0;
            g.triangle_tests = 0;
            g.region_visits = 0;
        }
    });
    sim.step(1);
    sim.edit(|w| {
        let (_, b, s) = &w.capability::<Physics3D>().state;
        let g = [&s.geometry, &s.ccd.geometry];
        Counts {
            parts: b.part_visits,
            nodes: g.iter().map(|g| g.node_visits).sum(),
            triangles: g.iter().map(|g| g.triangle_tests).sum(),
            regions: g.iter().map(|g| g.region_visits).sum(),
            cold: b.cold_visits as u64,
        }
    })
}

/// The counts of each operation on one field: awake ticks, a tick with the
/// block asleep, the tick a cold rebuild begins, the first tick after a
/// load, and each query kind's parts and feature tests.
pub(crate) fn readings(ground: Ground, size: (u32, u32)) -> Vec<(&'static str, Counts)> {
    let (mut sim, [ball, block, _]) = world(ground, size);
    let mut out = Vec::new();
    out.push(("first", counted(&mut sim)));
    sim.step(3);
    out.push(("awake", counted(&mut sim)));
    for _ in 0..240 {
        sim.step(1);
        let asleep = sim.world().require::<Velocity3D>(block).flags & FLAG_ASLEEP != 0;
        if asleep {
            break;
        }
    }
    // The ball is held still so the tick counts the sleeping block alone.
    sim.edit(|w| {
        let pose = Pose {
            translation: V::new(0., 10., 0.),
            ..Pose::IDENTITY
        };
        w.insert(ball, Transform(pose));
        set(w, ball, Velocity3D::default());
    });
    sim.step(1);
    out.push(("asleep", counted(&mut sim)));
    sim.edit(begin_cold_rebuild);
    out.push(("cold rebuild", counted(&mut sim)));
    let mut loaded = Sim::load::<crate::fallback_tests::common::Scene>(&sim.save()).unwrap();
    out.push(("loaded", counted(&mut loaded)));
    let at = sim.world().require::<Transform>(block).0.translation;
    let sphere = ShapeSource::Primitive(Shape::Sphere { radius: 0.3 });
    let pose = Pose {
        translation: at + V::new(0., 0.5, 0.),
        ..Pose::IDENTITY
    };
    let queries = [
        (
            "ray",
            Query::Ray {
                origin: at + V::new(0., 3., 0.),
                direction: V::new(0., -1., 0.),
                max_distance: 6.,
            },
        ),
        (
            "sweep",
            Query::Sweep {
                shape: sphere,
                pose,
                delta: V::new(0., -2., 0.),
            },
        ),
        ("point", Query::OverlapPoint(at)),
        (
            "shape",
            Query::OverlapShape {
                shape: sphere,
                pose,
            },
        ),
        (
            "region",
            Query::OverlapRegion {
                min: at - V::splat(0.5),
                max: at + V::splat(0.5),
            },
        ),
        (
            "nearest",
            Query::Nearest {
                point: at + V::new(0., 1., 0.),
                max_distance: 2.,
            },
        ),
    ];
    for (name, q) in queries {
        let (_, work) = sim
            .edit(|w| query_counted(w, q, QueryFilter::ALL, 64))
            .unwrap();
        out.push((
            name,
            Counts {
                parts: work.parts,
                triangles: work.feature_tests,
                ..Default::default()
            },
        ));
    }
    out
}

/// The two sizes, 256 and 2,048 cells.
pub(crate) const SIZES: [(u32, u32); 2] = [(16, 16), (64, 32)];

#[test]
#[ignore = "hourly: the terrain cost readings"]
fn a_mesh_fields_work_is_recorded_at_two_sizes() {
    let [small, large] = SIZES.map(|s| readings(Ground::Mesh, s));
    for ((name, a), (_, b)) in small.iter().zip(&large) {
        println!(
            "mesh {name:>12}: 256 cells {a:?}\n{:>19} 2048 cells {b:?}",
            ""
        );
    }
    assert!(
        small.iter().any(|(_, c)| c.parts > 0),
        "nothing was counted"
    );
}
