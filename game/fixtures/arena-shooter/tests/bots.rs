mod support;
use exact_game_arena_shooter::{
    bots::{Brain, Plan},
    round::Score,
    Combat, Fighter, Mode, Weapon,
};
use exact_game_core::{math::Vec3, Entity, Sim, Transform};
use support::*;
fn pair(s: &Sim) -> (Entity, Entity) {
    let v: Vec<_> = s
        .world()
        .query::<&Fighter>()
        .iter()
        .map(|(e, _)| e)
        .collect();
    (v[0], v[1])
}
fn open_lane(distance: f32) -> (Sim, Entity, Entity) {
    let mut s = game(Mode::Duel);
    let (player, bot) = pair(&s);
    s.edit(|w| {
        for (e, z) in [(player, 18. - distance), (bot, 18.)] {
            w.require_mut::<Transform>(e).0.translation = Vec3::new(-19., 0.92, z);
            w.require_mut::<Fighter>(e).yaw = 0.;
            w.teleport(e);
        }
    });
    (s, player, bot)
}
#[test]
fn sight_waits_for_its_slot_and_reaction_precedes_fire() {
    let (mut s, _, b) = open_lane(11.);
    s.step(4);
    assert!(!s.world().require::<Brain>(b).visible);
    s.step(1);
    let brain = *s.world().require::<Brain>(b);
    assert_eq!((brain.target, brain.visible), (Some(1), true));
    assert!(brain.react_at >= 28);
    s.step(9);
    let tracked = *s.world().require::<Brain>(b);
    assert!(tracked.error.length() < brain.error.length());
    assert!(tracked.strafe.abs() == 1. && (8.0..15.).contains(&tracked.range));
    assert_eq!(s.world().require::<Combat>(b).shots, 0);
    s.step(110);
    assert!(s.world().require::<Combat>(b).shots > 0);
}
#[test]
fn on_target_bot_with_an_empty_rifle_holds_fire() {
    for ammo in [1, 0] {
        let (mut s, _, bot) = open_lane(24.);
        s.edit(|w| {
            let mut brain = w.require_mut::<Brain>(bot);
            brain.target = Some(1);
            brain.visible = true;
            brain.plan = Plan::Fight;
            w.require_mut::<Combat>(bot).rifle_ammo = ammo;
        });
        s.step(1);
        let c = s.world().require::<Combat>(bot);
        assert_eq!(c.shots, u32::from(ammo));
        assert_eq!(c.reload_until, 0, "empty rifle in the open");
    }
}
#[test]
fn close_target_prompts_a_knife_and_low_health_prompts_hidden_cover() {
    let (mut s, _, b) = open_lane(2.2);
    s.step(5);
    assert_eq!(s.world().require::<Combat>(b).weapon, Weapon::Knife);
    let (mut s, p, b) = open_lane(10.);
    s.edit(|w| {
        w.require_mut::<Transform>(b).0.translation = Vec3::new(7., 0.92, 8.);
        w.require_mut::<Transform>(p).0.translation = Vec3::new(7., 0.92, -2.);
        w.require_mut::<Combat>(b).hp = 35.;
    });
    s.step(5);
    let brain = *s.world().require::<Brain>(b);
    assert_eq!(brain.plan, Plan::Cover);
    s.edit(|w| {
        let eye = w.require::<Transform>(p).0.translation + Vec3::Y * 0.7;
        let d = brain.goal + Vec3::Y * 0.7 - eye;
        let wall = exact_game_physics_3d::ray_first(
            w,
            eye,
            d,
            d.length(),
            exact_game_physics_3d::QueryFilter {
                layers: 1,
                ..exact_game_physics_3d::QueryFilter::ALL
            },
        )
        .unwrap();
        assert!(wall.is_some_and(|h| h.distance < d.length() - 0.2));
    });
}
#[test]
fn dummy_never_tracks_and_a_duel_opponent_kills_a_passive_player() {
    let mut r = game(Mode::Range);
    r.step(240);
    assert!(r.world().query::<&Brain>().iter().all(|(_, b)| !b.visible));
    let mut s = game(Mode::Duel);
    let (p, _) = pair(&s);
    s.step(2400);
    assert!(s.world().require::<Score>(p).deaths > 0);
}
#[test]
fn a_stalled_hunter_jumps_the_crate() {
    let mut s = game(Mode::Duel);
    let (p, b) = pair(&s);
    s.edit(|w| {
        let t = Vec3::new(-14., 0.901, 4.151);
        w.require_mut::<Transform>(b).0.translation = t;
        w.require_mut::<Fighter>(b).yaw = 0.;
        w.require_mut::<Fighter>(b).grounded = true;
        w.require_mut::<Combat>(p).hp = 0.;
        w.require_mut::<Score>(p).respawn_at = 10000;
        let mut brain = w.require_mut::<Brain>(b);
        brain.goal = Vec3::new(-14., 0.9, 0.);
        brain.wander_at = 10000;
    });
    s.step(31);
    let f = *s.world().require::<Fighter>(b);
    assert!(f.vertical > 6., "stalled hop {f:?}");
}

#[test]
fn a_slab_hides_the_target_on_the_next_sight_tick() {
    let (mut s, p, b) = open_lane(5.);
    s.edit(|w| {
        w.require_mut::<Transform>(b).0.translation = Vec3::new(7., 0.92, 4.);
        w.require_mut::<Transform>(p).0.translation = Vec3::new(7., 0.92, 0.);
    });
    s.step(5);
    assert!(s.world().require::<Brain>(b).visible);
    s.edit(|w| w.require_mut::<Transform>(p).0.translation = Vec3::new(11., 0.92, 4.));
    s.step(5);
    assert!(s.world().require::<Brain>(b).visible);
    s.step(1);
    assert!(!s.world().require::<Brain>(b).visible);
}

#[test]
fn a_passive_duel_reaches_a_win_and_restarts() {
    use exact_game_arena_shooter::{hud, ArenaShooter, Args, IDENTITY};
    let mut s = Sim::new::<ArenaShooter>(
        Args {
            skill: 1.,
            ..Mode::Duel.into()
        },
        7,
        IDENTITY,
    )
    .unwrap();
    for _ in 0..240 {
        s.step(120);
        if hud(&s.world()).winner.is_some() {
            break;
        }
    }
    let h = hud(&s.world());
    assert_eq!((h.winner, h.leader_score.kills), (Some(2), 5));
    s.step(540);
    let h = hud(&s.world());
    assert_eq!(
        (h.round, h.leader_score.rounds, h.leader_score.kills),
        (2, 1, 0)
    );
}
