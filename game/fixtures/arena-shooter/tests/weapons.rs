mod support;
use exact_game_arena_shooter::{
    place,
    weapons::{self, Rocket, Weapon},
    Combat, Fighter, Mode,
};
use exact_game_core::{
    math::{Pose, Vec3},
    *,
};
use exact_game_physics_3d as rigid;
use support::*;
fn slot(w: &World, s: u8) -> Entity {
    w.query::<&Fighter>()
        .iter()
        .find(|(_, f)| f.slot == s)
        .unwrap()
        .0
}
fn pose(at: Vec3) -> Pose {
    Pose {
        translation: at,
        ..Pose::IDENTITY
    }
}
fn relocate(w: &mut World, e: Entity, p: Vec3) {
    w.require_mut::<Transform>(e).0 = pose(p);
    w.teleport(e);
}
fn hp(s: &Sim, slot_id: u8) -> f32 {
    s.world()
        .query::<(&Fighter, &Combat)>()
        .iter()
        .find(|(_, (f, _))| f.slot == slot_id)
        .unwrap()
        .1
         .1
        .hp
}
#[test]
fn logical_look_aim_and_tap_fire_reach_the_range() {
    exact_game_arena_shooter::bindings();
    let mut s = game(Mode::Range);
    s.step(60);
    down(&mut s, "aim");
    down(&mut s, "fire");
    up(&mut s, "fire");
    s.step(1);
    assert_eq!(hp(&s, 3), 64.);
    axis(&mut s, "look", [0., -1.]);
    s.step(10);
    axis(&mut s, "look", [0., 0.]);
    s.step(36);
    down(&mut s, "fire");
    s.step(1);
    assert_eq!(hp(&s, 3), 44.);
    s.edit(|w| {
        let e = slot(w, 1);
        let c = w.require::<Combat>(e);
        assert_eq!((c.shots, c.rifle_ammo), (2, 28));
        assert!(w.require::<Fighter>(e).aiming && c.bloom > 0.);
    });
    up(&mut s, "fire");
    down(&mut s, "reload");
    s.step(192);
    assert_eq!(
        s.world()
            .query::<&Combat>()
            .iter()
            .next()
            .unwrap()
            .1
            .rifle_ammo,
        28
    );
    s.step(1);
    assert_eq!(
        s.world()
            .query::<&Combat>()
            .iter()
            .next()
            .unwrap()
            .1
            .rifle_ammo,
        30
    );
}
fn blast(omit_cover: bool) -> (f32, f32) {
    let mut s = game(Mode::Range);
    let centre = Vec3::new(7., 1., 4.);
    let (open, rim) = s.edit(|w| {
        let (open, hidden, rim) = (slot(w, 2), slot(w, 3), slot(w, 4));
        // The cover slab extends from x=8.5 to 9.5 at z=4.
        relocate(w, open, Vec3::new(6.8, 1., 5.));
        relocate(w, hidden, Vec3::new(10., 1., 4.));
        relocate(w, rim, centre + Vec3::Z * 4.7);
        (open, rim)
    });
    s.step(1);
    s.edit(|w| {
        if omit_cover {
            let cover = w
                .query::<(&Transform, &rigid::RigidBody3D)>()
                .iter()
                .find(|(_, (p, _))| p.0.translation == Vec3::new(9., 1.4, 4.))
                .unwrap()
                .0;
            rigid::remove_body(w, cover).unwrap();
        }
        let distance = (w.require::<Transform>(rim).0.translation - centre).length();
        assert!(distance > 4.5 && distance - 0.35 < 4.5);
        weapons::explode(w, 1, centre, None, &mut vec![]);
        assert!(
            (w.require::<Combat>(rim).hp - 90.).abs() < 0.001,
            "splash rim"
        );
        assert!(w.require::<Fighter>(open).knock.length() > 0.);
    });
    (hp(&s, 2), hp(&s, 3))
}
fn splash_check(result: (f32, f32)) {
    assert!(result.0 < 100.);
    assert_eq!(result.1, 100., "covered health");
}
#[test]
fn splash_reaches_exposed_capsules_including_the_rim() {
    splash_check(blast(false));
}
#[test]
#[should_panic(expected = "covered health")]
fn seeded_cover_missing_from_splash_sight() {
    splash_check(blast(true));
}

#[test]
fn a_jump_and_a_rocket_at_the_floor_throw_the_owner() {
    let mut s = game(Mode::Range);
    s.edit(|w| {
        let e = slot(w, 1);
        place(w, e, [-18., -18.]);
        w.require_mut::<Fighter>(e).yaw = 0.;
    });
    down(&mut s, "rocket");
    axis(&mut s, "look", [0., -1.]);
    s.step(144);
    down(&mut s, "jump");
    s.step(4);
    down(&mut s, "fire");
    up(&mut s, "fire");
    let mut top = 0f32;
    for _ in 0..80 {
        s.step(1);
        top = top.max(
            s.world()
                .query::<(&Fighter, &Transform)>()
                .iter()
                .next()
                .unwrap()
                .1
                 .1
                 .0
                .translation
                .y,
        );
    }
    assert!((3.5..6.).contains(&top), "{top}");
    assert!((50.0..100.).contains(&hp(&s, 1)));
}
fn spawn_wall(w: &mut World, z: f32, width: f32) -> Entity {
    let mut shape = rigid::BodyShape::new(rigid::Shape::Box {
        half: Vec3::new(1., 1., width / 2.),
    });
    shape.layers = exact_game_arena_shooter::arena::SOLID;
    rigid::spawn_body(
        w,
        rigid::BodyDef::new(rigid::Motion::Static, pose(Vec3::new(0., 2., z))),
        &[shape],
    )
    .unwrap()
}
fn wall_probe(short_ray: bool) {
    let mut s = game(Mode::Range);
    for i in 1..=24 {
        let width = 0.015 + (i * 13 % 29) as f32 * 0.02;
        let speed = 480. + (i * 37 % 97) as f32 * 96.;
        let fraction = (1 + i * 17 % 31) as f32 / 32.;
        let sign = if i % 2 == 0 { 1. } else { -1. };
        let z = 100. + i as f32 * 4.;
        let wall = s.edit(|w| spawn_wall(w, z, width));
        s.step(1);
        s.edit(|w| {
            let front = z - sign * width / 2.;
            let from = Vec3::new(0.13, 2.27, front - sign * speed * w.dt() * fraction);
            let velocity = Vec3::Z * (sign * speed);
            let flight = weapons::flight(
                w,
                from,
                if short_ray { velocity * 0.01 } else { velocity },
                1,
            );
            assert_eq!(flight.map(|h| h.body), Some(wall), "swept wall {i}");
            assert!((flight.unwrap().point.z - front).abs() < 0.0001);
            let rocket = weapons::spawn_rocket(w, 1, from, velocity);
            weapons::fly(w, &mut vec![]);
            assert!(!w.has::<Rocket>(rocket));
            let miss = weapons::spawn_rocket(w, 1, from + Vec3::X * 2., velocity);
            weapons::fly(w, &mut vec![]);
            assert_eq!(
                w.require::<Transform>(miss).0.translation.z,
                from.z + velocity.z * w.dt()
            );
            w.despawn(miss);
            rigid::remove_body(w, wall).unwrap();
        });
    }
}
#[test]
fn flight_start_inside_a_wall_explodes_at_the_origin() {
    let mut s = game(Mode::Range);
    let from = Vec3::new(0., 2., 100.);
    let wall = s.edit(|w| spawn_wall(w, from.z, 0.5));
    s.step(1);
    s.edit(|w| {
        let velocity = Vec3::Z * 480.;
        let hit = weapons::flight(w, from, velocity, 1).expect("flight starts in wall");
        assert_eq!((hit.body, hit.distance, hit.point), (wall, 0., from));
        let rocket = weapons::spawn_rocket(w, 1, from, velocity);
        weapons::fly(w, &mut vec![]);
        assert!(!w.has::<Rocket>(rocket));
    });
}
#[test]
fn generated_speeds_stop_at_generated_front_faces() {
    wall_probe(false);
}
#[test]
#[should_panic(expected = "swept wall")]
fn seeded_short_flight_segment_misses_the_wall() {
    wall_probe(true);
}
#[test]
fn forgiving_knife_sweep_and_dead_layer() {
    let mut s = game(Mode::Range);
    s.step(8);
    s.edit(|w| {
        let me = slot(w, 1);
        let victim = slot(w, 3);
        let p = w.require::<Transform>(me).0.translation;
        relocate(w, victim, p + Vec3::new(0.55, 0., -1.6));
        let origin = p + Vec3::Y * 0.7;
        assert!(weapons::hitscan(w, origin, -Vec3::Z, 2.4, 1).is_none());
        w.require_mut::<Fighter>(victim).yaw = 0.;
    });
    down(&mut s, "knife");
    s.step(31);
    down(&mut s, "fire");
    s.step(1);
    assert_eq!(hp(&s, 3), 0.);
    s.edit(|w| {
        let e = slot(w, 3);
        let from = w.require::<Transform>(e).0.translation + Vec3::Z;
        assert!(weapons::hitscan(w, from, -Vec3::Z, 2., 1).is_none());
        place(w, e, [0., 15.]);
        let from = w.require::<Transform>(e).0.translation + Vec3::Z;
        assert_eq!(weapons::hitscan(w, from, -Vec3::Z, 2., 1).unwrap().body, e);
        assert_eq!(w.require::<Combat>(slot(w, 1)).weapon, Weapon::Knife);
    });
}

#[test]
fn knife_sweep_reaches_a_fighter_past_low_cover() {
    let mut s = game(Mode::Range);
    down(&mut s, "knife");
    s.step(31);
    s.edit(|w| {
        let me = slot(w, 1);
        let victim = slot(w, 3);
        let from = Vec3::new(0., 0.901, -8.5);
        relocate(w, me, from);
        relocate(w, victim, Vec3::new(0.5, 0.901, -10.15));
        w.require_mut::<Fighter>(me).yaw = 0.;
        w.require_mut::<Fighter>(victim).yaw = std::f32::consts::PI;
        assert!(weapons::hitscan(w, from + Vec3::Y * 0.7, -Vec3::Z, 2.4, 1).is_none());
    });
    down(&mut s, "fire");
    s.step(1);
    assert_eq!(100. - hp(&s, 3), 45., "knife damage past cover");
}

#[test]
fn movement_and_overlap_pass_through_the_dead_until_respawn() {
    let mut s = game(Mode::Range);
    s.step(8);
    let victim = s.edit(|w| {
        let e = slot(w, 3);
        w.require_mut::<Combat>(e).hp = 20.;
        e
    });
    down(&mut s, "fire");
    up(&mut s, "fire");
    s.step(1);
    assert_eq!(hp(&s, 3), 0.);
    let centre = s.world().require::<Transform>(victim).0.translation;
    s.edit(|w| {
        let q = rigid::Query::OverlapShape {
            shape: rigid::Shape::Sphere { radius: 0.1 }.into(),
            pose: pose(centre),
        };
        assert!(rigid::query(w, q, rigid::QueryFilter::ALL, 8)
            .unwrap()
            .is_empty());
        let player = slot(w, 1);
        relocate(w, player, centre + Vec3::Z * 1.4);
    });
    axis(&mut s, "move", [0., 1.]);
    s.step(42);
    let z = s
        .world()
        .query::<(&Fighter, &Transform)>()
        .iter()
        .find(|(_, (f, _))| f.slot == 1)
        .unwrap()
        .1
         .1
         .0
        .translation
        .z;
    assert!(z < centre.z - 0.4, "crossed the vacant capsule: {z}");
}
