mod support;
use exact_game_arena_shooter::{
    hud,
    round::{HitLog, Round, Score},
    weapons::{self, Rocket},
    Combat, Fighter, Mode, Weapon,
};
use exact_game_core::{math::Vec3, *};
use support::*;
fn target(sim: &Sim) -> Entity {
    sim.world()
        .query::<&Fighter>()
        .iter()
        .find(|(_, f)| f.slot == 3)
        .unwrap()
        .0
}
fn kill_dummy(s: &mut Sim) {
    let e = target(s);
    s.edit(|w| w.require_mut::<Combat>(e).hp = 20.);
    down(s, "fire");
    up(s, "fire");
    s.step(1);
}
#[test]
fn feed_and_farthest_spawn_use_the_living_fighters() {
    let mut s = game(Mode::Range);
    s.step(20);
    kill_dummy(&mut s);
    let h = hud(&s.world());
    assert_eq!(h.player.kills, 1);
    assert_eq!((h.feed.len(), h.marks.len()), (1, 1));
    assert_eq!(h.feed[0].damage.victim, 3);
    assert!(h.feed[0].damage.head && h.feed[0].damage.killed);
    let e = target(&s);
    s.step(239);
    assert_eq!(s.world().require::<Combat>(e).hp, 0.);
    let before: Vec<_> = s
        .world()
        .query::<(&Combat, &Transform)>()
        .iter()
        .filter(|(_, (c, _))| c.hp > 0.)
        .map(|(_, (_, t))| t.0.translation)
        .collect();
    s.step(1);
    assert_eq!(s.world().require::<Combat>(e).hp, 100.);
    let p = s.world().require::<Transform>(e).0.translation;
    let distance = |x: f32, z: f32| {
        before
            .iter()
            .map(|t| (t.x - x).powi(2) + (t.z - z).powi(2))
            .fold(f32::INFINITY, f32::min)
    };
    let best = exact_game_arena_shooter::arena::SPAWNS
        .iter()
        .map(|&[x, z]| distance(x, z))
        .reduce(f32::max)
        .unwrap();
    assert_eq!(distance(p.x, p.z), best);
    s.edit(|w| {
        assert_eq!(
            weapons::hitscan(w, p + Vec3::Z, -Vec3::Z, 1., 1)
                .unwrap()
                .body,
            e
        )
    });
    assert!(hud(&s.world()).marks.is_empty());
    s.step(480);
    assert!(hud(&s.world()).feed.is_empty());
}
#[test]
fn simultaneous_respawns_take_distinct_spawns() {
    let mut s = game(Mode::Range);
    s.step(1);
    let due = s.edit(|w| {
        let due = [2, 4].map(|slot| {
            let e = w
                .query::<&Fighter>()
                .iter()
                .find(|(_, f)| f.slot == slot)
                .unwrap()
                .0;
            w.require_mut::<Combat>(e).hp = 1.;
            e
        });
        weapons::spawn_rocket(w, 1, Vec3::new(0., 3., 12.), -Vec3::Y * 480.);
        due
    });
    s.step(1);
    for e in due {
        assert_eq!(s.world().require::<Combat>(e).hp, 0.);
    }
    s.step(240);
    let [first, second] = due.map(|e| {
        assert_eq!(s.world().require::<Combat>(e).hp, 100.);
        let p = s.world().require::<Transform>(e).0.translation;
        [p.x, p.z]
    });
    assert_ne!(first, second, "farthest spawn after the first respawn");
}
fn winning_shot(score: u32) -> Sim {
    let mut s = game(Mode::Range);
    let player = s.world().query::<&Fighter>().iter().next().unwrap().0;
    s.edit(|w| w.require_mut::<Score>(player).kills = score);
    kill_dummy(&mut s);
    s
}
#[test]
fn five_kills_freeze_play_then_restart_the_round() {
    let mut s = winning_shot(4);
    let h = hud(&s.world());
    assert_eq!(h.winner, Some(1));
    assert_eq!((h.player.kills, h.player.rounds), (5, 1));
    s.edit(|w| {
        weapons::spawn_rocket(w, 1, Vec3::Y * 15., Vec3::Z);
    });
    let p = s.world().query::<&Fighter>().iter().next().unwrap().0;
    let before = *s.world().require::<Transform>(p);
    axis(&mut s, "move", [1., 0.]);
    s.step(479);
    assert_eq!(*s.world().require::<Transform>(p), before);
    assert_eq!(s.world().query::<&Rocket>().iter().count(), 1);
    s.step(1);
    let h = hud(&s.world());
    assert_eq!((h.round, h.player.kills, h.player.rounds), (2, 0, 1));
    assert_eq!(h.winner, None);
    assert!(h.feed.is_empty() && h.marks.is_empty());
    assert_eq!(s.world().resource::<HitLog>().0.len(), 0);
    assert_eq!(s.world().query::<&Rocket>().iter().count(), 0);
    assert_eq!((h.hp, h.weapon, h.ammo), (100, Weapon::Rifle, 30));
}
#[test]
fn seeded_four_kills_are_short_of_the_round_win() {
    assert_eq!(winning_shot(3).world().resource::<Round>().winner, None);
}
