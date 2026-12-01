mod support;
use exact_game_arena_shooter::{place, Fighter, Mode};
use exact_game_core::{math::Vec3, Entity, Sim, Transform};
use support::*;
fn actor(sim: &Sim, slot: u8) -> Entity {
    sim.world()
        .query::<&Fighter>()
        .iter()
        .find(|(_, f)| f.slot == slot)
        .unwrap()
        .0
}
fn stand(x: f32, z: f32, yaw: f32) -> (Sim, Entity) {
    let mut s = game(Mode::Range);
    let e = actor(&s, 1);
    s.edit(|w| {
        place(w, e, [x, z]);
        w.require_mut::<Fighter>(e).yaw = yaw;
    });
    s.step(36);
    (s, e)
}
fn at(s: &Sim, e: Entity) -> Vec3 {
    s.world().require::<Transform>(e).0.translation
}
fn run(s: &mut Sim) {
    axis(s, "move", [0., 1.]);
}
#[test]
fn ramp_reaches_deck() {
    let (mut s, e) = stand(0., 8.5, 0.);
    run(&mut s);
    s.step(192);
    let p = at(&s, e);
    assert!(p.z < 2.4 && (p.y - 3.5).abs() < 0.1, "deck {p:?}");
}
fn approach_crate() -> (Sim, Entity) {
    let (mut s, e) = stand(-14., 7., 0.);
    run(&mut s);
    s.step(30);
    (s, e)
}
#[test]
fn only_a_jump_reaches_the_crate_top() {
    let (mut s, e) = approach_crate();
    s.step(90);
    let p = at(&s, e);
    assert!(p.y < 1. && (p.z - 4.15).abs() < 0.05, "face {p:?}");
    crate_landing(down);
}
fn crate_landing(edge: fn(&mut Sim, &str)) {
    let (mut s, e) = approach_crate();
    edge(&mut s, "jump");
    s.step(26);
    axis(&mut s, "move", [0., 0.]);
    s.step(90);
    let p = at(&s, e);
    assert!(
        (p.y - 1.92).abs() < 0.05 && (p.z - 3.).abs() < 0.8,
        "crate top {p:?}"
    );
}
#[test]
#[should_panic(expected = "crate top")]
fn seeded_missing_jump_fails_the_landing() {
    crate_landing(up);
}
#[test]
fn diagonal_motion_preserves_the_wall_tangent() {
    let (mut s, e) = stand(-20., 6., std::f32::consts::FRAC_PI_4);
    run(&mut s);
    s.step(72);
    let a = at(&s, e);
    s.step(60);
    let b = at(&s, e);
    assert!(
        (b.x + 21.65).abs() < 0.05 && (b.z - a.z).abs() * 2. > 4.5,
        "{a:?} {b:?}"
    );
}
#[test]
fn slide_boost_lowers_the_eye_and_recovers_to_sprint() {
    let (mut s, e) = stand(-18., 18., -std::f32::consts::FRAC_PI_2);
    run(&mut s);
    down(&mut s, "sprint");
    s.step(60);
    let speed = |s: &Sim| s.world().require::<Fighter>(e).planar.length();
    assert!((speed(&s) - 10.).abs() < 0.01);
    down(&mut s, "slide");
    s.step(12);
    assert!(speed(&s) > 12. && s.world().require::<Fighter>(e).eye < 0.5);
    s.step(144);
    assert!((speed(&s) - 10.).abs() < 0.2);
}
#[test]
fn a_living_capsule_blocks_another() {
    let (mut s, e) = stand(0., 17., 0.);
    run(&mut s);
    s.step(165);
    let target = actor(&s, 3);
    let gap = at(&s, e).z - at(&s, target).z;
    assert!((0.69..0.72).contains(&gap), "gap {gap}");
}
