use super::*;
use exact_game_core::{ForkBudget, Game, Identity, Input, Sim};
use exact_game_physics_core::query::geometry::Point;
use exact_game_spatial::Aabb;

struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        register(Registration::new())
    }
    fn setup(w: &mut World, _: &()) {
        initialize(
            w,
            Some(Limits {
                max_bodies: 128,
                max_colliders: 128,
                max_entity_slots: 256,
                max_active_pairs: 256,
                max_manifolds: 256,
                max_touching_pairs: 256,
                max_map_row_slots: 256,
                max_constraint_rows: 512,
                max_scratch_bytes: 1 << 20,
                ..Limits::default()
            }),
        );
        crate::query_test_shapes::install_shapes(w);
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        step(w).unwrap();
    }
}

const SHAPES: [ShapeSource; 5] = [
    ShapeSource::Primitive(Shape::Sphere { radius: 0.5 }),
    ShapeSource::Primitive(Shape::Capsule {
        radius: 0.25,
        half_height: 0.5,
    }),
    ShapeSource::Primitive(Shape::Box {
        half: Vec3::new(0.5, 0.5, 0.5),
    }),
    ShapeSource::Sealed(ShapeRef {
        table_kind: 1,
        ordinal: 0,
    }),
    ShapeSource::Sealed(ShapeRef {
        table_kind: 2,
        ordinal: 0,
    }),
];

fn at(x: f32, y: f32, turn: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, y, 0.),
        rotation: exact_game_math::Quat::from_axis_angle(Vec3::Z, turn),
        ..Pose::IDENTITY
    }
}

fn add(w: &mut World, source: ShapeSource, pose: Pose) -> Entity {
    spawn_body(
        w,
        BodyDef::new(Motion::Static, pose),
        &[BodyShape::new(source)],
    )
    .unwrap()
}

fn task(point: Vec3) -> Vec<Query> {
    let mut requests = vec![
        Query::Ray {
            origin: point - Vec3::X * 3.,
            direction: Vec3::X,
            max_distance: 6.,
        },
        Query::OverlapPoint(point),
        Query::OverlapRegion {
            min: point - Vec3::splat(0.375),
            max: point + Vec3::splat(0.375),
        },
        Query::Nearest {
            point,
            max_distance: 0.75,
        },
    ];
    for shape in SHAPES.into_iter().take(4) {
        let pose = at(point.x, point.y, 0.12);
        requests.push(Query::OverlapShape { shape, pose });
        requests.push(Query::Sweep {
            shape,
            pose: Pose {
                translation: pose.translation - Vec3::X * 3.,
                ..pose
            },
            delta: Vec3::X * 6.,
        });
    }
    requests
}

fn all(w: &World, request: Query, budget: usize, work: &mut Work) -> Vec<QueryHit> {
    let key = w.capability::<Physics>().key;
    let mut rebuilt = Derived::default();
    rebuilt.refresh(w, &key, &mut Vec::new(), false).unwrap();
    let request = Request::new(request, PLANAR_QUERY, |source, pose| {
        cast_shape(w, source, pose)
    })
    .unwrap();
    let mut hits = Vec::new();
    let all_space = Aabb {
        min: Vec3::splat(-f32::MAX),
        max: Vec3::splat(f32::MAX),
    };
    // No leaf or triangle is culled, and the final selection is sorted in one pass.
    for id in rebuilt.ids() {
        let p = rebuilt.get(id).unwrap();
        #[cfg(debug_assertions)]
        {
            work.counts.candidates += 1;
        }
        if p.collider.is_none() {
            continue;
        }
        let mut best: Option<Witness> = None;
        query_parts(p, all_space, |part| {
            if let Some(hit) = request.against(&part, work) {
                if best.is_none_or(|other| hit.travel < other.travel) {
                    best = Some(hit);
                }
            }
        });
        hits.extend(best.map(|hit| request.hit(p.id, p.body.id, hit)));
    }
    hits.sort_unstable_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then(a.collider.cmp(&b.collider))
    });
    hits.truncate(budget);
    hits
}

#[test]
#[ignore = "the generated query comparison runs hourly"]
fn rebuilt_and_retained_indices_match_every_query() {
    let mut worlds = 0;
    let mut compared = 0;
    let mut hits = 0;
    for seed in 0..32 {
        let mut sim = Sim::new::<Scene>((), seed, Identity::default()).unwrap();
        sim.hold_confirmation();
        let roots = sim.edit(|w| {
            (0..10)
                .map(|i| {
                    let x = 2.5 * (i % 5) as f32;
                    let y = 2.75 * (i / 5) as f32;
                    let turn = ((seed * 17 + i as u64 * 7) % 32) as f32 * 0.02;
                    add(
                        w,
                        SHAPES[(i + seed as usize) % SHAPES.len()],
                        at(x, y, turn),
                    )
                })
                .collect::<Vec<_>>()
        });
        sim.step(1);
        let checkpoint = sim.checkpoint();
        let read = |sim: &mut Sim, hits: &mut usize, compared: &mut usize| {
            let before = sim.save();
            let mut observations = Vec::new();
            sim.edit(|w| {
                for i in 0..5 {
                    let point = Vec3::new(2.5 * i as f32, 0.75, 0.);
                    for request in task(point) {
                        let got = query(w, request, QueryFilter::ALL, 3).unwrap();
                        let wanted = all(w, request, 3, &mut Work::default());
                        assert_eq!(got, wanted, "seed {seed} request {request:?}");
                        *hits += got.len();
                        *compared += 1;
                        observations.push(got);
                    }
                }
            });
            assert_eq!(sim.save(), before, "query changes the save at seed {seed}");
            observations
        };
        let before = read(&mut sim, &mut hits, &mut compared);
        sim.edit(|w| {
            begin_cold_rebuild(w);
            remove_body(w, roots[0]).unwrap();
            add(w, SHAPES[0], at(0.5, 0.75, 0.));
            w.insert(roots[1], Transform(at(2.75, 1., 0.20)));
        });
        let mut fork = sim
            .fork(ForkBudget {
                ticks: 8,
                bytes: 1 << 20,
            })
            .unwrap();
        let mut load = Sim::load::<Scene>(&sim.save()).unwrap();
        let changed = read(&mut sim, &mut hits, &mut compared);
        assert_eq!(read(&mut fork, &mut hits, &mut compared), changed);
        assert_eq!(read(&mut load, &mut hits, &mut compared), changed);
        // Exercise an intermediate step, still inside the cold cursor's walk.
        for sim in [&mut sim, &mut fork, &mut load] {
            sim.step(1);
        }
        let pending = sim.world().resource::<RebuildState>().pending;
        assert_eq!(pending, 1);
        let changed = read(&mut sim, &mut hits, &mut compared);
        assert_eq!(read(&mut fork, &mut hits, &mut compared), changed);
        assert_eq!(read(&mut load, &mut hits, &mut compared), changed);
        assert_eq!(sim.save(), load.save());
        sim.restore(&checkpoint).unwrap();
        assert_eq!(read(&mut sim, &mut hits, &mut compared), before);
        worlds += 1;
    }
    println!("{worlds} worlds, {compared} indexed-versus-full-scan answers, {hits} hits");
    assert_eq!(compared, 32 * 8 * 5 * 12);
    assert!(
        hits > 7000,
        "the generator must exercise successful answers"
    );
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "the counted query comparison runs hourly"]
fn offscreen_colliders_do_not_enter_the_narrow_query() {
    for count in [8u64, 64] {
        let mut sim = Sim::new::<Scene>((), 42, Identity::default()).unwrap();
        let first = sim.edit(|w| {
            let bodies: Vec<_> = (0..count)
                .map(|i| add(w, SHAPES[2], at(20. * i as f32, 0., 0.)))
                .collect();
            bodies[0]
        });
        sim.step(1);
        sim.edit(|w| {
            for request in task(Vec3::ZERO) {
                let nodes = |w: &World| query_node_visits(&w.capability::<Physics>().state.0);
                let grid = |w: &World| query_grid_work(&w.capability::<Physics>().state.0);
                let previous = nodes(w);
                let prev_grid = grid(w);
                let start = std::time::Instant::now();
                let (hits, work) = query_counted_in(w, request, QueryFilter::ALL, 1).unwrap();
                let visits = nodes(w).zip(previous).map(|(now, before)| now - before);
                let grid_delta = grid(w).zip(prev_grid).map(|((ac, ae), (bc, be))| (ac - bc, ae - be));
                println!(
                    "{count} bodies {request:?} {work:?} nodes {visits:?} grid {grid_delta:?} {} ns",
                    start.elapsed().as_nanos()
                );
                if let Some((cells, entries)) = grid_delta {
                    assert!(
                        cells > 0 && cells <= 12 && entries <= 16,
                        "offscreen planar grid traversal probed {cells} cells and tested {entries} entries"
                    );
                }
                if let Some(visits) = visits {
                    // The local query reaches the paths of one root and its collider.
                    let ceiling = 4 * u64::from((count * 2).ilog2()) + 8;
                    assert!(visits > 0 && visits <= ceiling, "{visits} visited nodes");
                    let before = nodes(w).unwrap();
                    for _ in 0..4 {
                        assert_eq!(query(w, request, QueryFilter::ALL, 1).unwrap(), hits);
                    }
                    assert!(
                        nodes(w).unwrap() - before > ceiling,
                        "repeated traversal meets the node cap"
                    );
                }
                assert_eq!(hits.len(), 1);
                let law = |work: QueryWork| {
                    work.refreshed == 0
                        && work.movers == 0
                        && work.candidates <= 2
                        && work.parts == 1
                        && work.feature_tests <= 2200
                };
                assert!(law(work));
                let mut seed = Work::default();
                assert_eq!(all(w, request, 1, &mut seed), hits);
                assert_eq!(seed.counts.candidates, 2 * count);
                assert!(
                    !law(seed.counts),
                    "full-scan seed passes the same count law"
                );
            }
        });
        // One edit since the accepted step: the query reads that body's two
        // rows beside the retained index, at either size.
        let moved = sim.edit(|w| {
            w.insert(first, Transform(at(0.25, 0., 0.)));
            first
        });
        sim.edit(|w| {
            let edited =
                |work: QueryWork| work.refreshed <= 2 && work.candidates <= 4 && work.parts <= 2;
            for request in task(Vec3::ZERO) {
                let start = std::time::Instant::now();
                let mut counted = Work::default();
                let hits = run(w, request, QueryFilter::ALL, 1, &mut counted, false).unwrap();
                println!(
                    "{count} bodies, one edited, {request:?} {:?} {} ns",
                    counted.counts,
                    start.elapsed().as_nanos()
                );
                assert_eq!(hits.len(), 1);
                assert_eq!(hits[0].body.to_entity(), moved);
                assert!(edited(counted.counts), "{:?}", counted.counts);
                let mut seed = Work::default();
                let full = run(w, request, QueryFilter::ALL, 1, &mut seed, true).unwrap();
                assert_eq!(full, hits);
                assert!(
                    !edited(seed.counts),
                    "a full read passes the edited-query law"
                );
            }
        });
    }
}

#[test]
#[ignore = "atomic query refusal runs hourly"]
fn refused_index_refresh_leaves_the_step_retry_unchanged() {
    let mut sim = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
    sim.hold_confirmation();
    let root = sim.edit(|w| add(w, SHAPES[0], at(2., 0., 0.)));
    sim.step(1);
    sim.edit(|w| {
        w.insert(
            root,
            Transform(Pose {
                scale: Vec3::splat(2.),
                ..at(2., 0., 0.)
            }),
        );
    });
    let before = sim.save();
    let mut control = sim
        .fork(ForkBudget {
            ticks: 5,
            bytes: 1 << 20,
        })
        .unwrap();
    sim.edit(|w| {
        let error = query(
            w,
            Query::OverlapPoint(Point([2., 0., 0.]).to_vec()),
            QueryFilter::ALL,
            1,
        );
        assert_eq!(error, Err(StepError::Invalid("rigid pose")));
    });
    assert_eq!(sim.save(), before);
    for sim in [&mut sim, &mut control] {
        sim.edit(|w| w.insert(root, Transform(at(3., 0., 0.))));
        sim.step(1);
    }
    assert_eq!(sim.save(), control.save());
}

/// A request over a floor of many colliders: the traversal delivers each
/// collider whose leaf meets the request once and no other, probes only the
/// grid cells covering the request (verified with a full-scan seed in 2D), and
/// tests only their entries, at 8 and 64; a budget of one keeps the nearest.
#[cfg(debug_assertions)]
fn check_floor_traversal(w: &World, count: usize) -> Result<(), String> {
    let length = 1.25 * count as f32;
    let index = &w.capability::<Physics>().state.0;
    for (request, covered) in [
        (
            Query::Ray {
                origin: Vec3::new(-2., 0.25, 0.),
                direction: Vec3::X,
                max_distance: length + 4.,
            },
            count,
        ),
        (
            Query::OverlapRegion {
                min: Vec3::new(-1., -1., -1.),
                max: Vec3::new(length, 1., 1.),
            },
            count,
        ),
        (Query::OverlapPoint(Vec3::new(2.5, 0., 0.)), 1),
    ] {
        let built = Request::new(request, PLANAR_QUERY, |source, pose| {
            cast_shape(w, source, pose)
        })
        .unwrap();
        let meeting = index
            .ids()
            .filter(|&id| index.get(id).unwrap().bound.intersects(&built.bounds))
            .count() as u64;
        let before = query_grid_work(index);
        let (hits, work) = query_counted_in(w, request, QueryFilter::ALL, 1).unwrap();
        let grid = query_grid_work(index)
            .zip(before)
            .map(|((ac, ae), (bc, be))| (ac - bc, ae - be));
        println!(
            "{count} colliders {request:?}: {work:?}, {meeting} leaves meet it, grid={grid:?}"
        );
        if hits.len() != 1 {
            return Err(format!("expected 1 hit, got {}", hits.len()));
        }
        if work.candidates != meeting {
            return Err(format!(
                "each meeting leaf once, no other: candidates {} != {meeting}",
                work.candidates
            ));
        }
        // Each body is a root leaf and a collider leaf.
        if meeting as usize > 2 * covered + 2 {
            return Err(format!("{meeting} leaves for {covered}"));
        }
        if work.parts > work.candidates {
            return Err(format!(
                "parts {} > candidates {}",
                work.parts, work.candidates
            ));
        }
        if let Some((cells, entries)) = grid {
            let y_rows = u64::from(built.bounds.min.y < 0.0) + u64::from(built.bounds.max.y >= 0.0);
            let cell_cap = y_rows.max(1) * (covered as u64 + 2);
            let entry_cap = y_rows.max(1) * (3 * covered as u64 + 4);
            if cells == 0 || cells > cell_cap || entries > entry_cap {
                return Err(format!(
                    "planar grid traversal cost exceeded: {cells} cells (cap {cell_cap}), {entries} entries (cap {entry_cap})"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
#[ignore = "the counted query comparison runs hourly"]
fn a_request_over_a_floor_visits_only_the_leaves_it_meets() {
    for count in [8usize, 64] {
        let mut sim = Sim::new::<Scene>((), 43, Identity::default()).unwrap();
        sim.edit(|w| {
            for i in 0..count {
                add(w, SHAPES[2], at(1.25 * i as f32, 0., 0.));
            }
        });
        sim.step(1);
        sim.edit(|w| check_floor_traversal(w, count).unwrap());
        sim.edit(|w| {
            if inject_grid_scan_seed(&mut w.capability_mut::<Physics>().state.0) {
                let err = check_floor_traversal(w, count)
                    .expect_err("full-scan grid seed must fail planar traversal cost law");
                assert!(
                    err.contains("planar grid traversal cost exceeded"),
                    "unexpected refusal: {err}"
                );
            }
        });
    }
}
