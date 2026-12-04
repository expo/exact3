mod common;
#[path = "../../core/tests/shared/benchmark_timing.rs"]
mod timing;
use common::*;
#[cfg(physics_profile)]
use exact_game_physics_2d::Profile;
use std::time::Instant;
#[cfg(not(debug_assertions))]
fn pages(_: &Sim) -> u64 {
    0
}
#[cfg(debug_assertions)]
fn pages(sim: &Sim) -> u64 {
    let world = sim.world();
    let hot = world.resource::<ManifoldImpulses2D>();
    let cold = world.resource::<ManifoldMetas2D>();
    let work = [
        hot.0.work(),
        hot.0.directory_work(),
        cold.0.work(),
        cold.0.directory_work(),
        world.resource::<TouchingSet>().0.work(),
    ];
    sim.counters().pages_copied()
        + work
            .iter()
            .map(|w| w.counters().pages_copied())
            .sum::<u64>()
}
#[test]
#[ignore = "native timing fixture"]
fn benchmark() {
    let mut sim = scene();
    sim.edit(|w| {
        resting(w, 8000);
    });
    sim.step(2);
    timing::checkpoint_idle(&mut sim, pages);
    let idle = tool_report(&mut sim);
    assert_eq!(
        (idle.report.active_bodies, idle.work.constraint_rows),
        (0, 0)
    );

    #[cfg(not(physics_lanes_check))]
    {
        let mut packed = packed_8000();
        timing::measure_rebuild_8000::<Scene>(&mut packed, |s| {
            let r = tool_report(s);
            assert_eq!(r.indices, Indices::Rebuilt);
            assert_eq!(r.report.active_bodies, 0);
        });
    }

    for (width, height) in [(25, 20), (50, 10)] {
        let mut stack = Pile::new(width, height, false);
        timing::measure([&format!("active {width}x{height}")], 0, |_, tick| {
            stack.sample(tick, false, true)
        });
        stack.print_counts();
    }
    let mut piles = [Pile::new(100, 20, true), Pile::new(100, 20, true)];
    let p50 = timing::measure(
        ["active 100x20", "active 100x20 stepped twice"],
        120,
        |i, tick| piles[i].sample(tick, i == 1, tick >= 120),
    );
    for (pile, doubled) in piles.iter().zip([false, true]) {
        pile.print_counts();
        assert!(
            meets_density(pile.min_manifolds, pile.min_points),
            "active contact density"
        );
        timing::check_work("constraint rows", pile.max_rows, 15_524, doubled);
    }
    #[cfg(physics_profile)]
    print_profile(
        std::mem::take(&mut piles[0].profiles),
        ["box", "sphere", "capsule", "polygon", "chain"],
    );
    timing::check_ratio(p50);
}

fn spawn_packed_8000(w: &mut World, asleep: bool) {
    body(w, 0., -0.5, MotionKind::STATIC, block(300., 0.5));
    for block_x in 0..4 {
        let offset_x = block_x as f32 * 120. - 180.;
        for layer in 0..20 {
            for x in 0..100 {
                let px = offset_x + (x as f32 + (layer % 2) as f32 * 0.5) * 1.04;
                let e = body(
                    w,
                    px,
                    layer as f32 + 0.5,
                    MotionKind::DYNAMIC,
                    block(0.5, 0.5),
                );
                if asleep {
                    set(
                        w,
                        e,
                        Velocity2D {
                            flags: FLAG_ASLEEP,
                            quiet_ticks: 30,
                            ..Default::default()
                        },
                    );
                }
            }
        }
    }
}

fn packed_8000() -> Sim {
    let mut active = scene();
    active.edit(|w| spawn_packed_8000(w, false));
    active.step(1);
    let (metas, impulses, touching) = {
        let w = active.world();
        (
            w.resource::<ManifoldMetas2D>().clone(),
            w.resource::<ManifoldImpulses2D>().clone(),
            w.resource::<TouchingSet>().clone(),
        )
    };
    let mut packed = scene();
    packed.edit(|w| {
        spawn_packed_8000(w, true);
        w.insert_resource(metas);
        w.insert_resource(impulses);
        w.insert_resource(touching);
    });
    packed.step(2);
    assert!(packed.world().resource::<ManifoldMetas2D>().0.len() >= 15_000);
    packed
}

#[test]
#[ignore = "native timing comparison"]
fn rebuild_8000() {
    let mut packed = packed_8000();
    timing::measure_rebuild_8000::<Scene>(&mut packed, |s| {
        let r = tool_report(s);
        assert_eq!(r.indices, Indices::Rebuilt);
        assert_eq!(r.report.active_bodies, 0);
    });
}

struct Pile {
    sim: Sim,
    floor: Entity,
    boxes: usize,
    moving_floor: bool,
    min_manifolds: u64,
    min_points: u64,
    max_rows: u64,
    #[cfg(physics_profile)]
    profiles: Vec<(u128, Profile, ToolReport)>,
}

impl Pile {
    fn new(width: usize, height: usize, moving_floor: bool) -> Self {
        let mut sim = scene();
        let (floor, boxes) = sim.edit(|w| {
            w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
            stack(w, width, height, moving_floor)
        });
        assert_eq!(boxes.len(), width * height);
        Self {
            sim,
            floor,
            boxes: boxes.len(),
            moving_floor,
            min_manifolds: u64::MAX,
            min_points: u64::MAX,
            max_rows: 0,
            #[cfg(physics_profile)]
            profiles: Vec::new(),
        }
    }

    fn sample(&mut self, tick: usize, doubled: bool, measured: bool) -> (u128, u64) {
        let sim = &mut self.sim;
        let before = pages(sim);
        let held = sim.checkpoint();
        let mut start = Instant::now();
        if self.moving_floor {
            sim.edit(|w| pile_floor(w, self.floor, tick));
        }
        let mut elapsed = 0;
        let mut rows = 0;
        for _ in 0..if doubled { 2 } else { 1 } {
            sim.step(1);
            elapsed += start.elapsed().as_nanos();
            let report = tool_report(sim);
            #[cfg(physics_profile)]
            {
                let phase = sim.edit(|w| w.capability_mut::<Physics2D>().take_profile());
                if measured && self.moving_floor && !doubled {
                    self.profiles.push((elapsed, phase, report));
                }
            }
            if measured {
                assert_eq!(report.report.active_bodies, self.boxes as u64);
                self.min_manifolds = self.min_manifolds.min(report.report.manifolds);
                self.min_points = self.min_points.min(report.report.points);
                rows += report.work.constraint_rows;
            }
            start = Instant::now();
        }
        self.max_rows = self.max_rows.max(rows);
        drop(held);
        (elapsed, pages(sim) - before)
    }

    fn print_counts(&self) {
        println!(
            "minimum manifolds={} points={}, peak constraint rows={}",
            self.min_manifolds, self.min_points, self.max_rows
        );
    }
}

fn meets_density(manifolds: u64, points: u64) -> bool {
    manifolds >= 3500 && points >= 6500
}

#[test]
fn seeded_full_saved_map_cannot_qualify_an_idle_step() {
    let mut sim = scene();
    sim.edit(|w| {
        let bodies = resting(w, 2000);
        let mut metas = w.resource_mut::<ManifoldMetas2D>();
        for i in 0..3500 {
            let low = EntityKey::from_entity(bodies[i / 2]);
            let high = EntityKey::from_entity(bodies[i / 2 + 1 + i % 2]);
            metas.0.insert(
                ManifoldKey {
                    low,
                    high,
                    ..Default::default()
                },
                ManifoldMeta2D {
                    count: 2,
                    ..Default::default()
                },
            );
        }
    });
    sim.step(1);
    let report = tool_report(&mut sim);
    let world = sim.world();
    let metas = world.resource::<ManifoldMetas2D>();
    assert!(meets_density(
        metas.0.len() as u64,
        metas.0.iter().map(|(_, m)| u64::from(m.count)).sum()
    ));
    assert_eq!(report.report.active_bodies, 0);
    assert!(!meets_density(
        report.report.manifolds,
        report.report.points
    ));
}

#[cfg(physics_profile)]
fn print_profile(mut profiles: Vec<(u128, Profile, ToolReport)>, shapes: [&str; 5]) {
    assert_eq!(profiles.len(), 600);
    profiles.sort_unstable_by_key(|p| p.0);
    let (elapsed, profile, report) = &profiles[569];
    profile.check_pile(
        report.report.manifolds,
        report.report.points,
        report.work.constraint_rows,
    );
    profile.print(&shapes, *elapsed);
}

#[cfg(physics_profile)]
#[test]
#[ignore = "runs with the pile profile"]
#[should_panic(expected = "velocity pass 0 must account for every coordinate")]
fn benchmark_seeded_skipped_solver_row_is_refused() {
    // The solver skips one row of its first velocity pass and keeps the timer.
    let mut sim = scene();
    sim.edit(|w| {
        floor(w);
        body(w, 0., 0.5, 2, block(0.5, 0.5));
    });
    let profile = sim.edit(|w| {
        step(w).unwrap();
        w.capability_mut::<Physics2D>().take_profile()
    });
    let report = tool_report(&mut sim);
    profile.check_pile(
        report.report.manifolds,
        report.report.points,
        report.work.constraint_rows,
    );
    let profile = sim.edit(|w| {
        w.capability_mut::<Physics2D>().seed_skip_solver_row();
        step(w).unwrap();
        w.capability_mut::<Physics2D>().take_profile()
    });
    let report = tool_report(&mut sim);
    profile.check_pile(
        report.report.manifolds,
        report.report.points,
        report.work.constraint_rows,
    );
}
