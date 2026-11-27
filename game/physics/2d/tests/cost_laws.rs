mod common;
use common::*;
use std::time::Instant;

fn settled(count: usize) -> (Sim, Entity) {
    let mut sim = scene();
    let first = sim.edit(|w| resting(w, count)[0]);
    sim.step(1);
    (sim, first)
}

#[cfg(debug_assertions)]
fn copied_pages(sim: &Sim) -> u64 {
    let w = sim.world();
    let hot = &w.resource::<ManifoldImpulses2D>().0;
    let cold = &w.resource::<ManifoldMetas2D>().0;
    let touching = &w.resource::<TouchingSet>().0;
    let baseline = &w.resource::<BaselineTouchingSet>().0;
    sim.counters().pages_copied()
        + [
            hot.work(),
            hot.directory_work(),
            cold.work(),
            cold.directory_work(),
            touching.work(),
            touching.directory_work(),
            baseline.work(),
            baseline.directory_work(),
        ]
        .iter()
        .map(|work| work.counters().pages_copied())
        .sum::<u64>()
}

#[test]
fn idle_steps_preserve_the_saved_boundary() {
    for retained in [500, 4000] {
        let (mut sim, _) = settled(retained);
        let before = sim.save();
        let _held = sim.checkpoint();
        #[cfg(debug_assertions)]
        let pages = copied_pages(&sim);
        let start = Instant::now();
        for _ in 0..600 {
            assert_eq!(sim.edit(step).unwrap().active_bodies, 0);
        }
        println!("idle {retained}: 600 steps in {:?}", start.elapsed());
        #[cfg(debug_assertions)]
        {
            let copies = copied_pages(&sim) - pages;
            println!("idle {retained}: {copies} copied pages");
            assert_eq!(copies, 0);
        }
        assert_eq!(sim.save(), before);
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_redundant_idle_write_exceeds_zero_copy_bound() {
    let (mut sim, first) = settled(500);
    let saved = sim.save();
    let _held = sim.checkpoint();
    let before = copied_pages(&sim);
    let report = sim.edit(|w| {
        let report = step(w).unwrap();
        let velocity = *w.require::<Velocity2D>(first);
        let mut changed = velocity;
        changed.linear[0] = 1.;
        set(w, first, changed);
        set(w, first, velocity);
        report
    });
    assert_eq!(report.active_bodies, 0);
    assert_eq!(sim.save(), saved);
    let copies = copied_pages(&sim) - before;
    println!("seeded redundant idle write: {copies} copied pages");
    assert_ne!(
        copies, 0,
        "redundant writes must exceed the zero-copy bound"
    );
}

#[test]
fn active_gathers_and_first_write_pages_follow_eightfold_change() {
    for stride in [1, 61] {
        #[cfg(debug_assertions)]
        let mut copies = Vec::with_capacity(3);
        for (retained, active) in [(500, 8), (4000, 8), (4000, 64)] {
            let mut sim = scene();
            let sleepers = sim.edit(|w| resting(w, retained));
            let movers = &sleepers[..active * stride];
            sim.step(1);
            let _held = sim.checkpoint();
            sim.reset_counters();
            let start = Instant::now();
            let report = sim.edit(|w| {
                for &body in movers.iter().step_by(stride) {
                    velocity(w, body, 1., 0.);
                }
                step(w).unwrap()
            });
            assert_eq!(report.active_bodies, active as u64);
            for (index, &body) in movers.iter().enumerate().step_by(stride) {
                let x = sim.world().get::<Transform>(body).unwrap().0.translation.x;
                assert!(x > (index % 100) as f32 * 2.);
            }
            println!(
                "retained {retained}, active {active}, stride {stride} in {:?}",
                start.elapsed()
            );
            #[cfg(debug_assertions)]
            {
                assert_eq!(
                    report.work.active_gathers, active as u64,
                    "one gather per required body"
                );
                let pages = sim.counters().pages_copied();
                println!(
                    "{} gathers, {pages} component pages",
                    report.work.active_gathers
                );
                copies.push(pages);
            }
        }
        #[cfg(debug_assertions)]
        {
            assert_eq!(copies[0], copies[1]);
            assert!(copies[2] <= 8 * copies[1]);
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn packed_pile_rollback_window_stays_within_copy_budget() {
    use exact_game_replay::Rollback;
    let mut sim = scene();
    sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        stack(w, 100, 20, true);
    });
    sim.step(1);
    let mut replay = Rollback::with_window(sim, 32);
    let work = {
        let w = replay.sim().world();
        let hot = w.resource::<ManifoldImpulses2D>();
        let cold = w.resource::<ManifoldMetas2D>();
        [
            hot.0.work(),
            hot.0.directory_work(),
            cold.0.work(),
            cold.0.directory_work(),
            w.resource::<TouchingSet>().0.work(),
        ]
    };
    let mut peak = 0;
    let start = Instant::now();
    for _ in 0..32 {
        let before = work.clone().map(|w| w.counters().bytes_copied());
        let report = replay.advance([]).unwrap();
        let map_bytes: u64 = work
            .iter()
            .zip(before)
            .map(|(w, n)| w.counters().bytes_copied() - n)
            .sum();
        peak = peak.max(report.bytes_copied + map_bytes);
        assert!(
            report.bytes_copied + map_bytes <= 1 << 20,
            "component {} map {map_bytes}",
            report.bytes_copied
        );
    }
    println!(
        "packed rollback peak {peak} copied bytes in {:?}",
        start.elapsed()
    );
}

#[test]
fn published_gathers_include_the_required_static_endpoint() {
    let mut sim = scene();
    sim.edit(|w| {
        no_gravity(w);
        body(w, 0., 0., MotionKind::STATIC, circle(0.5));
        body(w, 0.95, 0., MotionKind::DYNAMIC, circle(0.5));
        let report = step(w).unwrap();
        assert_eq!(report.active_bodies, 1);
        assert_eq!(report.manifolds, 1);
        assert_eq!(
            report.work.active_gathers,
            if cfg!(debug_assertions) { 2 } else { 0 }
        );
    });
}
