mod support;
use exact_game_arena_shooter::{
    bots::Brain,
    hud,
    round::{HitLog, Round, Score},
    weapons::Rocket,
    ArenaShooter, Args, Combat, Fighter, Mode, Weapon, IDENTITY,
};
use exact_game_core::*;
use exact_game_replay::{Capsule, Recorder, Replay};
use exact_game_scenario::{Condition, ConditionValue, Expect, Pin, Scenario, Start, Status, Step};
use support::{
    histories::{self, four, script, FOUR_WAY_SEED, FOUR_WAY_TICKS},
    pins,
};

fn pin(value: u64) -> Expect {
    Expect::pin(Pin {
        world: Some(value),
        ..Default::default()
    })
}
fn scenario(mode: Mode) -> Scenario {
    Scenario::new(
        &format!("{mode:?}"),
        Start::new(&Args::from(mode), 7, IDENTITY).player(
            exact_game_scenario::PlayerStart::from_bindings(
                Player(0),
                &exact_game_arena_shooter::bindings(),
            ),
        ),
    )
}
fn duel(end: u64) -> Scenario {
    scenario(Mode::Duel)
        .expect(pin(pins::DUEL_START))
        .step(Step::hold(Player(0), "fire", histories::MID))
        .expect(pin(pins::MID))
        .step(Step::save_load())
        .expect(pin(pins::MID))
        .step(Step::hold(Player(0), "fire", histories::MID))
        .expect(pin(end))
}
#[test]
fn duel_driven_through_its_midpoint_save() {
    duel(pins::END).run::<ArenaShooter>().assert();
}
#[test]
fn seeded_wrong_endpoint_fails_the_last_line() {
    let report = duel(pins::END ^ 1).run::<ArenaShooter>();
    let (last, rest) = report.lines().split_last().unwrap();
    assert!(rest.iter().all(|l| l.status == Status::Passed));
    assert_eq!(last.status, Status::Failed);
}
#[test]
fn range_and_free_for_all_have_distinct_opponents() {
    scenario(Mode::Range)
        .expect(pin(pins::RANGE_START))
        .step(Step::advance(60))
        .step(Step::press(Player(0), "fire"))
        .expect(Expect::world(Condition::new(
            "a dummy takes a headshot",
            |r| {
                let h = hud(r);
                ConditionValue::new(
                    r.query::<&Brain>().iter().filter(|(_, b)| b.dummy).count() == 3
                        && h.marker
                            .is_some_and(|d| d.victim == 3 && d.head && d.amount == 36.),
                    format!("{:?}", h.marker),
                )
            },
        )))
        .run::<ArenaShooter>()
        .assert();
    scenario(Mode::FreeForAll)
        .step(Step::axis(Player(0), "move", [0.5, 0.75]))
        .step(Step::press(Player(0), "fire"))
        .step(Step::advance(800))
        .expect(Expect::world(Condition::new(
            "seven opponents fight",
            |r| {
                let shots: u32 = r
                    .query::<(&Brain, &Combat)>()
                    .iter()
                    .map(|(_, (_, c))| c.shots)
                    .sum();
                ConditionValue::new(
                    r.query::<&Brain>().iter().count() == 7
                        && shots > 20
                        && r.resource::<HitLog>().0.iter().any(|l| l.damage.killed),
                    format!("{shots} opponent shots"),
                )
            },
        )))
        .run::<ArenaShooter>()
        .assert();
}
#[test]
fn three_histories_agree_on_world_and_save() {
    assert_eq!(histories::histories(|_| {}), pins::TABLE);
}
#[test]
#[should_panic(expected = "continuation world")]
fn seeded_restore_forgets_shots() {
    histories::histories(|s| {
        s.edit(|w| {
            let e = w
                .query::<&Fighter>()
                .iter()
                .find(|(_, f)| f.slot == 1)
                .unwrap()
                .0;
            assert!(w.require::<Combat>(e).shots > 0);
            w.require_mut::<Combat>(e).shots = 0;
        })
    });
}
fn kills(s: &Sim, seen: &mut u64, events: &mut Vec<(u64, u8, u8, Weapon)>) {
    let r = s.world();
    let log = r.resource::<HitLog>();
    let start = events.len();
    for i in (0..log.0.len()).rev() {
        let hit = *log.0.get(i).unwrap();
        if hit.id <= *seen {
            break;
        }
        if hit.damage.killed {
            events.push((
                hit.tick,
                hit.damage.attacker,
                hit.damage.victim,
                hit.damage.weapon,
            ));
        }
    }
    events[start..].reverse();
    if let Some(hit) = log.0.len().checked_sub(1).and_then(|i| log.0.get(i)) {
        *seen = hit.id;
    }
}
fn totals(s: &Sim) -> Vec<(u8, u32, u32, Score, f32)> {
    s.world()
        .query::<(&Fighter, &Combat, &Score)>()
        .iter()
        .map(|(_, (f, c, s))| (f.slot, c.shots, c.hits, *s, c.hp))
        .collect()
}
#[test]
fn recording_replays_every_kill_across_rounds() {
    let mut s = four(FOUR_WAY_SEED);
    let mut rec = Recorder::start(&s, 64).unwrap();
    let mut log = Vec::new();
    let mut seen = 0;
    for i in 0..FOUR_WAY_TICKS {
        script(&mut s, i);
        s.step(1);
        rec.observe(&s).unwrap();
        kills(&s, &mut seen, &mut log);
    }
    let capsule = Capsule::decode(&rec.finish().unwrap().encode()).unwrap();
    let mut replay = Replay::open::<ArenaShooter>(&capsule, IDENTITY).unwrap();
    let mut observed = Vec::new();
    let mut seen = 0;
    for t in 1..=FOUR_WAY_TICKS {
        replay.step_to(Tick(t)).unwrap();
        kills(replay.sim(), &mut seen, &mut observed);
    }
    let shots = totals(&s).iter().map(|v| v.1).sum::<u32>();
    println!("30 seconds: {shots} shots, {} kills replayed", log.len());
    assert!(log.len() >= 2 && shots > 100);
    assert_eq!(observed, log);
    assert_eq!(totals(replay.sim()), totals(&s));
    let end = s.hash();
    assert_eq!(replay.sim().hash(), end);
    assert_eq!(end, pins::FOUR_WAY_END, "four-way endpoint {end:016x}");
}
#[test]
fn a_rocket_and_tracking_brain_survive_the_same_midfight_save() {
    let mut straight = four(7);
    let mut load = None;
    for i in 0..2400 {
        script(&mut straight, i);
        straight.step(1);
        if let Some(restored) = load.as_mut() {
            script(restored, i);
            restored.step(1);
        } else if i >= 720
            && straight.world().query::<&Rocket>().iter().next().is_some()
            && straight
                .world()
                .query::<&Brain>()
                .iter()
                .any(|(_, b)| b.visible)
            && straight.world().resource::<Round>().winner.is_none()
        {
            println!(
                "midfight rocket and tracking brain at tick {}",
                straight.tick().0
            );
            let bytes = straight.save();
            let restored = Sim::load::<ArenaShooter>(&bytes).unwrap();
            assert_eq!(restored.hash(), straight.hash());
            assert!(restored.save() == bytes);
            load = Some(restored);
        }
    }
    let restored = load.expect("a midfight save with a rocket and a tracking brain");
    assert_eq!(restored.hash(), straight.hash());
    assert!(restored.save() == straight.save());
}
