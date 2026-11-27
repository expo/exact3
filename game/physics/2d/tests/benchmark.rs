mod common;
use common::*;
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
fn timings(name: &str, mut run: impl FnMut() -> (u128, u64)) -> u128 {
    let mut samples = Vec::new();
    let mut copies = Vec::new();
    for _ in 0..600 {
        let (t, p) = run();
        samples.push(t);
        copies.push(p);
    }
    samples.sort_unstable();
    copies.sort_unstable();
    println!(
        "{name} p50={} ns p95={} ns, page copies p50/p95={}",
        samples[299],
        samples[569],
        if cfg!(debug_assertions) {
            format!("{}/{}", copies[299], copies[569])
        } else {
            "unavailable".into()
        }
    );
    samples[569]
}
#[test]
#[ignore = "native timing fixture"]
fn benchmark() {
    let mut sim = scene();
    sim.edit(|w| {
        resting(w, 8000);
    });
    sim.step(2);
    let capture = timings("checkpoint 8000", || {
        let before = pages(&sim);
        let now = Instant::now();
        let cp = sim.checkpoint();
        let elapsed = now.elapsed().as_nanos();
        std::hint::black_box(cp);
        (elapsed, pages(&sim) - before)
    });
    let cp = sim.checkpoint();
    let idle = timings("idle 8000", || {
        let before = pages(&sim);
        let now = Instant::now();
        sim.step(1);
        (now.elapsed().as_nanos(), pages(&sim) - before)
    });
    drop(cp);
    let mut active = 0;
    for (width, height, pile) in [(25, 20, false), (50, 10, false), (100, 20, true)] {
        let mut sim = scene();
        let (floor, boxes) = sim.edit(|w| {
            w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
            stack(w, width, height, pile)
        });
        let mut tick = 0;
        let mut min = (u64::MAX, u64::MAX);
        let mut sample = || {
            let before = pages(&sim);
            let held = sim.checkpoint();
            let now = Instant::now();
            if pile {
                sim.edit(|w| {
                    let mut pose = w.require::<Transform>(floor).0;
                    let phase = (tick + 1) % 60;
                    pose.translation.x = (1. - (phase as f32 - 30.).abs() / 15.) / 1024.;
                    w.insert(floor, KinematicTarget { active: 1, pose });
                });
            }
            sim.step(1);
            let elapsed = now.elapsed().as_nanos();
            if tick >= 120 || !pile {
                let report = sim.edit(|w| w.capability::<Physics2D>().last_report());
                assert_eq!(report.active_bodies, boxes.len() as u64);
                min.0 = min.0.min(report.manifolds);
                min.1 = min.1.min(report.points);
            }
            tick += 1;
            drop(held);
            (elapsed, pages(&sim) - before)
        };
        if pile {
            for _ in 0..120 {
                sample();
            }
        }
        let p95 = timings(&format!("active {width}x{height}"), sample);
        println!("minimum manifolds={} points={}", min.0, min.1);
        if pile {
            assert!(meets_density(min.0, min.1), "active contact density");
            active = p95;
        }
    }
    assert!(
        capture <= 5000 && idle < 200_000,
        "checkpoint and idle p95 budgets"
    );
    println!(
        "active p95={active} ns, target=4000000 ns, met={}",
        active <= 4_000_000
    );
    check_active_p95(active);
}

fn check_active_p95(p95: u128) {
    assert!(p95 <= 4_000_000, "active p95 exceeds 4000000 ns: {p95}");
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
    let report = sim.edit(|w| w.capability::<Physics2D>().last_report());
    let world = sim.world();
    let metas = world.resource::<ManifoldMetas2D>();
    assert!(meets_density(
        metas.0.len() as u64,
        metas.0.iter().map(|(_, m)| u64::from(m.count)).sum()
    ));
    assert_eq!(report.active_bodies, 0);
    assert!(!meets_density(report.manifolds, report.points));
}

#[test]
#[should_panic(expected = "active p95 exceeds 4000000 ns")]
fn seeded_over_budget_active_samples_are_refused() {
    check_active_p95(timings("seeded active pile", || (13_529_371, 0)));
}
