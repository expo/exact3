//! The host's millisecond duration enters as saved, replayable tick input.
use exact_game_core::{data, Player, Sim};
use exact_game_plant_life::{Args, Command, PlantLife, AWAY, COMMAND, IDENTITY};
use exact_game_scenario::{Scenario, Start, Step};

#[test]
fn milliseconds_wait_for_a_tick_survive_a_save_and_match_the_command() {
    let mut received = Sim::new::<PlantLife>(Args::default(), 7, IDENTITY).unwrap();
    let mut expected = Sim::new::<PlantLife>(Args::default(), 7, IDENTITY).unwrap();
    received.send(AWAY, 3_600_000u64);
    let mut loaded = Sim::load::<PlantLife>(&received.save()).unwrap();
    assert_eq!(loaded.tick(), received.tick());
    expected.send(COMMAND, Command::Away(108_000));
    received.step(1);
    loaded.step(1);
    expected.step(1);
    assert_eq!(received.hash(), expected.hash());
    assert_eq!(loaded.hash(), expected.hash());
}

#[test]
fn a_recorded_duration_replays() {
    let scenario = Scenario::new(
        "a recorded absence",
        Start::new(&Args::default(), 7, IDENTITY),
    )
    .step(Step::message(Player(0), AWAY, data::encode(&3_600_000u64)))
    .step(Step::advance(1))
    .step(Step::record_replay());
    scenario.run::<PlantLife>().assert();
}
