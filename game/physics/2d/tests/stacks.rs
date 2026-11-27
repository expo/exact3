mod common;
use common::*;
fn mass_ratio(ratio: f32, g: f32, depth: f32, inverted: bool) {
    let cap = if ratio == 100. && !inverted { 6. } else { 3. };
    let outcome = settle(ratio, g, inverted, cap);
    assert!(
        outcome.deepest <= depth && outcome.lifted < 0.001,
        "mass {ratio} inverted {inverted} {outcome:?}"
    );
    assert!(outcome.asleep, "mass {ratio} inverted {inverted}");
    assert!(outcome.held, "mass {ratio} inverted {inverted}");
}
#[derive(Debug)]
struct Outcome {
    deepest: f32,
    lifted: f32,
    asleep: bool,
    held: bool,
}
fn settle(ratio: f32, g: f32, inverted: bool, cap: f32) -> Outcome {
    let mut sim = scene();
    let bodies = sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().max_push_out_speed = cap;
        w.insert_resource(Gravity2D {
            acceleration: [0., -g],
        });
        let (_, b) = stack(w, 1, 10, false);
        set(
            w,
            b[if inverted { 0 } else { 9 }],
            MassProps2D {
                inv_mass: 1. / ratio,
                inv_inertia: 6. / ratio,
                ..Default::default()
            },
        );
        b
    });
    sim.step(1200);
    let mut surface = 0.;
    let (mut deepest, mut lifted, mut asleep) = (0f32, 0f32, true);
    let settled: Vec<_> = bodies
        .iter()
        .map(|&e| sim.world().get::<Transform>(e).unwrap().0)
        .collect();
    for &e in &bodies {
        let pose = sim.world().get::<Transform>(e).unwrap().0;
        let lo = pose.translation.y
            - 0.5 * (pose.rotation.rotate(Vec3::X).y.abs() + pose.rotation.rotate(Vec3::Y).y.abs());
        deepest = deepest.max(surface - lo);
        lifted = lifted.max(lo - surface);
        surface = 2. * pose.translation.y - lo;
        asleep &= sim.world().get::<Velocity2D>(e).unwrap().flags == FLAG_ASLEEP;
    }
    sim.step(600);
    let held = bodies
        .iter()
        .zip(settled)
        .all(|(&e, pose)| sim.world().get::<Transform>(e).unwrap().0 == pose);
    Outcome {
        deepest,
        lifted,
        asleep,
        held,
    }
}
#[test]
fn ordinary_mass_ratios_keep_support() {
    for inverted in [false, true] {
        mass_ratio(1., 3.5, 0.01, inverted);
        mass_ratio(10., 3.5, 0.01, inverted);
    }
}
#[test]
fn heavy_mass_ratio_keeps_support() {
    mass_ratio(100., 9., 0.08, false);
}
/// Awaited (`game/physics/awaited.toml`, `planar_heavy_top_default_cap`): this
/// test asserts the recorded miss and fails once the default cap meets the bar.
#[test]
fn heavy_top_at_the_default_cap_misses_as_recorded() {
    let outcome = settle(100., 9., false, PhysicsConfig::default().max_push_out_speed);
    println!("planar 100:1 top-heavy at the default cap: {outcome:?}");
    let met = outcome.deepest <= 0.08 && outcome.lifted < 0.001 && outcome.asleep && outcome.held;
    assert!(
        !met,
        "the default cap now meets the 100:1 bar; close its awaited entry"
    );
}
#[test]
fn heavy_base_keeps_support() {
    mass_ratio(100., 9., 0.08, true);
}
#[test]
fn x9_settles_and_holds_exact_poses_for_600_shared_ticks() {
    for h in [10, 20] {
        let mut sim = scene();
        let (_, b) = sim.edit(|w| stack(w, 500 / h, h, false));
        sim.step(1200);
        let before: Vec<_> = b
            .iter()
            .map(|&e| sim.world().get::<Transform>(e).unwrap().0)
            .collect();
        for &e in &b {
            assert_eq!(sim.world().get::<Velocity2D>(e).unwrap().flags, FLAG_ASLEEP);
        }
        sim.reset_counters();
        let hold = sim.checkpoint();
        sim.step(600);
        assert_eq!(sim.counters().pages_copied(), 0);
        assert!(b
            .iter()
            .zip(before)
            .all(|(&e, p)| sim.world().get::<Transform>(e).unwrap().0 == p));
        drop(hold);
    }
}
