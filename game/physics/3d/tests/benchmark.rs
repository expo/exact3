mod common;
#[path = "../../core/tests/shared/benchmark_timing.rs"]
mod timing;
use common::*;
#[cfg(physics_profile)]
use exact_game_physics_3d::Profile;
use std::time::Instant;
#[cfg(not(debug_assertions))]
fn pages(_: &Sim) -> u64 {
    0
}
#[cfg(debug_assertions)]
fn pages(sim: &Sim) -> u64 {
    let world = sim.world();
    let hot = world.resource::<ManifoldImpulses3D>();
    let cold = world.resource::<ManifoldMetas3D>();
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

    let mut original = Pile::new(false);
    timing::measure(["active 20x10x10 four-layer offsets"], 120, |_, tick| {
        original.sample(tick, false)
    });
    original.check(488_080, false);

    let mut piles = [Pile::new(true), Pile::new(true)];
    let p50 = timing::measure(
        [
            "active 20x10x10 diagonal offsets",
            "active 20x10x10 diagonal offsets stepped twice",
        ],
        120,
        |i, tick| piles[i].sample(tick, i == 1),
    );
    for (pile, doubled) in piles.into_iter().zip([false, true]) {
        pile.check(DIAGONAL_VISITS, doubled);
    }
    timing::check_ratio(p50);
}

// The balanced bias changes which contacts support the diagonal pile.
const DIAGONAL_VISITS: u64 = 656_944;

#[test]
#[ignore = "native timing comparison"]
fn diagonal_pile() {
    let mut pile = Pile::new(true);
    timing::measure(["active 20x10x10 diagonal offsets"], 120, |_, tick| {
        pile.sample(tick, false)
    });
    pile.check(DIAGONAL_VISITS, false);
}

fn spawn_packed_8000(w: &mut World, asleep: bool) {
    body(
        w,
        0.,
        -0.5,
        MotionKind::STATIC,
        Shape::Box {
            half: Vec3::new(200., 0.5, 200.),
        },
    );
    for block_x in 0..4 {
        let offset_x = block_x as f32 * 40. - 70.;
        for layer in 0..10 {
            for x in 0..20 {
                for z in 0..10 {
                    let px = offset_x + (x as f32 + (layer % 2) as f32 * 0.5) * 1.04;
                    let pz = z as f32 * 1.04 + (layer % 2) as f32 * 0.52;
                    let e = body(
                        w,
                        px,
                        layer as f32 + 0.5,
                        MotionKind::DYNAMIC,
                        block(0.5, 0.5),
                    );
                    let mut pose = w.require::<Transform>(e).0;
                    pose.translation.z = pz;
                    w.insert(e, Transform(pose));
                    if asleep {
                        set(
                            w,
                            e,
                            Velocity3D {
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
}

fn packed_8000() -> Sim {
    let raise_limits = |w: &mut World| {
        let l = &mut w.resource_mut::<Limits>();
        l.max_constraint_rows = 512_000;
        l.max_scratch_bytes = 128 << 20;
    };
    let mut active = scene();
    active.edit(|w| {
        raise_limits(w);
        spawn_packed_8000(w, false);
    });
    active.step(1);
    let (metas, impulses, touching) = {
        let w = active.world();
        (
            w.resource::<ManifoldMetas3D>().clone(),
            w.resource::<ManifoldImpulses3D>().clone(),
            w.resource::<TouchingSet>().clone(),
        )
    };
    let mut packed = scene();
    packed.edit(|w| {
        raise_limits(w);
        spawn_packed_8000(w, true);
        w.insert_resource(metas);
        w.insert_resource(impulses);
        w.insert_resource(touching);
    });
    packed.step(2);
    assert!(packed.world().resource::<ManifoldMetas3D>().0.len() >= 20_000);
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
    minimum: [u64; 4],
    peak_visits: u64,
    #[cfg(physics_profile)]
    profiles: Vec<(u128, Profile, ToolReport)>,
}

impl Pile {
    fn new(diagonal: bool) -> Self {
        let mut sim = scene();
        let (floor, boxes) = sim.edit(|w| {
            if diagonal {
                return measured_pile(w);
            }
            w.resource_mut::<PhysicsConfig>().quiet_ticks = u16::MAX.into();
            stack(w, 20, 10, true)
        });
        assert_eq!(boxes.len(), 2000);
        Self {
            sim,
            floor,
            minimum: [u64::MAX; 4],
            peak_visits: 0,
            #[cfg(physics_profile)]
            profiles: Vec::new(),
        }
    }

    fn sample(&mut self, tick: usize, doubled: bool) -> (u128, u64) {
        let sim = &mut self.sim;
        let before = pages(sim);
        let held = sim.checkpoint();
        let mut start = Instant::now();
        sim.edit(|w| pile_floor(w, self.floor, tick));
        let mut elapsed = 0;
        let mut visits = 0;
        for _ in 0..if doubled { 2 } else { 1 } {
            sim.step(1);
            elapsed += start.elapsed().as_nanos();
            let tools = tool_report(sim);
            let r = tools.report;
            #[cfg(physics_profile)]
            {
                let phase = sim.edit(|w| w.capability_mut::<Physics3D>().take_profile());
                if !doubled && tick >= 120 {
                    self.profiles.push((elapsed, phase, tools));
                }
            }
            if tick >= 120 {
                assert_eq!(r.active_bodies, 2000);
                visits += r.scalar_visits;
                let observed = [
                    r.support_manifolds,
                    r.support_points,
                    r.scalar_visits,
                    tools.work.written_rows + r.changed_manifold_rows,
                ];
                for (low, now) in self.minimum.iter_mut().zip(observed) {
                    *low = (*low).min(now);
                }
            }
            start = Instant::now();
        }
        self.peak_visits = self.peak_visits.max(visits);
        drop(held);
        (elapsed, pages(sim) - before)
    }

    fn check(self, limit: u64, doubled: bool) {
        let [manifolds, points, visits, rows] = self.minimum;
        println!("minimum support manifolds={manifolds} support points={points} scalar visits={visits} changed body and manifold rows={rows}, peak scalar visits per tick={}", self.peak_visits);
        check_density(manifolds, points);
        timing::check_work("scalar visits", self.peak_visits, limit, doubled);
        #[cfg(physics_profile)]
        if !doubled {
            print_profile(self.profiles, ["box", "sphere", "capsule", "hull", "mesh"]);
        }
    }
}

fn check_density(manifolds: u64, points: u64) {
    assert!(
        manifolds >= 4500 && points >= 16000,
        "active contact density"
    );
}

#[test]
#[should_panic(expected = "active contact density")]
fn seeded_density_shortfall_is_refused() {
    check_density(4500, 15999);
}

/// A box `gap` above a floor, with or without gravity: its report after ten steps.
fn hovering(gap: f32, gravity: bool) -> (u64, u64, u64, u64) {
    let mut sim = scene();
    sim.edit(|w| {
        if !gravity {
            no_gravity(w);
        }
        floor(w);
        body(w, 0., 0.5 + gap, 2, block(0.5, 0.5));
    });
    sim.step(10);
    let r = tool_report(&mut sim).report;
    (r.manifolds, r.points, r.support_manifolds, r.support_points)
}
#[test]
fn benchmark_density_counts_only_supporting_points() {
    let (manifolds, points, support, _) = hovering(0.01, false);
    assert!(
        manifolds == 1 && points > 0,
        "the open gap keeps a speculative row"
    );
    assert_eq!(support, 0, "an open gap supports nothing");
    let (_, _, support, points) = hovering(0., true);
    assert_eq!(
        (support, points),
        (1, 4),
        "a resting box is supported at four points"
    );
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
fn benchmark_seeded_skipped_solver_group_is_refused() {
    // The solver skips one group of its first velocity pass and keeps the timer.
    let mut sim = scene();
    sim.edit(|w| {
        stack(w, 2, 2, true);
    });
    sim.step(1);
    let profile = sim.edit(|w| w.capability_mut::<Physics3D>().take_profile());
    let report = tool_report(&mut sim);
    profile.check_pile(
        report.report.manifolds,
        report.report.points,
        report.work.constraint_rows,
    );
    let profile = sim.edit(|w| {
        let tier = w.capability_mut::<Physics3D>();
        tier.seed_skip_solver_group();
        step(w).unwrap();
        w.capability_mut::<Physics3D>().take_profile()
    });
    let report = tool_report(&mut sim);
    profile.check_pile(
        report.report.manifolds,
        report.report.points,
        report.work.constraint_rows,
    );
}
