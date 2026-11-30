#[path = "support/pins.rs"]
mod pins;
use exact_game_core::{data::Hasher, Sim, Tick};
use exact_game_lantern_isle::{Args, LanternIsle, Level, Piece, IDENTITY};
use exact_game_scenario::{Expect, Pin, Scenario, Start, Status, Step};

fn pin(world: u64) -> Expect {
    Expect::pin(Pin {
        world: Some(world),
        ..Default::default()
    })
}

fn scenario(endpoint: u64) -> Scenario {
    Scenario::new(
        "survey the island for sixty ticks",
        Start::new(&Args::default(), 7, IDENTITY),
    )
    .expect(pin(pins::WORLD[0]))
    .step(Step::advance(30))
    .expect(pin(pins::WORLD[1]))
    .step(Step::save_load())
    .expect(pin(pins::WORLD[1]))
    .step(Step::advance(30))
    .expect(pin(endpoint))
}

#[test]
fn the_sixty_tick_survey_resumes_at_its_midpoint_pin() {
    scenario(pins::WORLD[2]).run::<LanternIsle>().assert();
}

#[test]
fn seeded_wrong_endpoint_fails_the_final_scenario_line() {
    let report = scenario(pins::WORLD[2] ^ 1).run::<LanternIsle>();
    let (last, earlier) = report.lines().split_last().unwrap();
    assert!(earlier.iter().all(|line| line.status == Status::Passed));
    assert_eq!(last.status, Status::Failed);
}

fn start() -> Sim {
    Sim::new::<LanternIsle>(Args::default(), 7, IDENTITY).unwrap()
}

fn save_hash(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

fn compare_histories(on_resume: impl FnOnce(&mut Sim)) {
    let mut straight = start();
    straight.step(60);
    let mut split = start();
    split.step(30);
    let midway = split.save();
    drop(split);
    let mut loaded = Sim::load::<LanternIsle>(&midway).unwrap();
    assert_eq!(loaded.hash(), pins::WORLD[1]);
    assert_eq!(loaded.save(), midway);
    on_resume(&mut loaded);
    loaded.step(30);
    let mut fresh = start();
    for _ in 0..60 {
        fresh.step(1);
    }
    let expected = straight.save();
    for (name, run) in [
        ("continuous", straight),
        ("restored", loaded),
        ("fresh", fresh),
    ] {
        assert_eq!(run.tick(), Tick(60));
        assert_eq!(run.hash(), pins::WORLD[2], "{name} tick 60 world");
        assert_eq!(run.save(), expected);
    }
    assert_eq!(save_hash(&expected), pins::SAVE);

    let mut changed = Sim::load::<LanternIsle>(&midway).unwrap();
    changed.edit(|w| w.resource_mut::<Level>().seed += 1);
    changed.step(30);
    assert_ne!(changed.hash(), pins::WORLD[2]);
    assert_ne!(save_hash(&changed.save()), pins::SAVE);
}

#[test]
fn continuous_reloaded_and_fresh_games_pin_the_same_world_and_save() {
    compare_histories(|_| {});
}

#[test]
#[should_panic(expected = "restored tick 60 world")]
fn seeded_reload_losing_the_lantern_velocity_fails_the_three_histories() {
    use exact_game_physics_3d::{set, Velocity3D};
    compare_histories(|loaded| {
        loaded.edit(|w| {
            let lantern = w
                .query::<&Piece>()
                .iter()
                .find(|(_, piece)| **piece == Piece::Lantern(3))
                .unwrap()
                .0;
            let mut velocity = *w.require::<Velocity3D>(lantern);
            assert!(velocity.linear[1] < 0.);
            velocity.linear = [0.; 3];
            set(w, lantern, velocity);
        })
    });
}
