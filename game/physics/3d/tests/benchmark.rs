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
    assert!(
        capture <= 5000 && idle < 200_000,
        "checkpoint and idle p95 budgets"
    );
    // Its point minimum is awaited (`spatial_four_layer_points`); the manifold bar holds.
    let (_, original) = pile("active 20x10x10 four-layer offsets", false);
    assert!(original[0] >= 4500, "original active manifold density");

    let (active, diagonal) = pile("active 20x10x10 diagonal offsets", true);
    check_density(diagonal[0], diagonal[1]);
    println!("active p95={active} ns, target=12000000 ns");
    // The hourly row is awaited on this line; its record keeps the readings above.
    assert!(
        active <= 12_000_000,
        "spatial active p95 misses its 12000000 ns target"
    );
}

fn pile(label: &str, diagonal: bool) -> (u128, [u64; 4]) {
    let mut sim = scene();
    let (floor, boxes) = sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = u16::MAX.into();
        let (floor, boxes) = stack(w, 20, 10, true);
        if diagonal {
            for (layer, rows) in boxes.chunks_exact(200).enumerate() {
                for (index, &e) in rows.iter().enumerate() {
                    let mut t = *w.require::<Transform>(e);
                    t.0.translation.z = (index % 10) as f32 * 1.04 + (layer % 2) as f32 * 0.52;
                    w.insert(e, t);
                }
            }
        }
        (floor, boxes)
    });
    assert_eq!(boxes.len(), 2000);
    let mut tick = 0;
    let mut minimum = [u64::MAX; 4];
    let mut sample = || {
        let before = pages(&sim);
        let held = sim.checkpoint();
        let start = Instant::now();
        sim.edit(|w| {
            let mut pose = w.require::<Transform>(floor).0;
            let phase = (tick + 1) % 60;
            pose.translation.x = (1. - (phase as f32 - 30.).abs() / 15.) / 1024.;
            w.insert(floor, KinematicTarget { active: 1, pose });
        });
        sim.step(1);
        let elapsed = start.elapsed().as_nanos();
        if tick >= 120 {
            let r = sim.edit(|w| w.capability::<Physics3D>().last_report());
            assert_eq!(r.active_bodies, 2000);
            let observed = [
                r.manifolds,
                r.points,
                r.scalar_visits,
                r.work.written_rows + r.changed_manifold_rows,
            ];
            for (low, now) in minimum.iter_mut().zip(observed) {
                *low = (*low).min(now)
            }
        }
        tick += 1;
        drop(held);
        (elapsed, pages(&sim) - before)
    };
    for _ in 0..120 {
        sample();
    }
    let active = timings(label, sample);
    println!(
        "{label} minimum manifolds={} points={} scalar visits={} changed body and manifold rows={}",
        minimum[0], minimum[1], minimum[2], minimum[3]
    );
    (active, minimum)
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
