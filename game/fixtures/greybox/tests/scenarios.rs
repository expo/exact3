//! The walk to the beacon as the engine's scenario runs it, by the actions and the
//! axis the game's bindings make: the press lights the beacon and the count is
//! one, with a save and a load in the middle of the walk, a rollback of the
//! press, and the run recorded and replayed to the same hash.

use exact_game_core::{Player, Read};
use exact_game_greybox::*;
use exact_game_scenario::{
    Condition, ConditionValue, Expect, JournalRange, PlayerStart, Scenario, Start, Step, ViewStart,
};

fn one_lit(read: &Read<'_>) -> ConditionValue {
    let beacons = read.resource::<Lit>().beacons;
    ConditionValue::new(beacons == 1, beacons.to_string())
}

fn lit_at_the_press(read: &Read<'_>) -> ConditionValue {
    let mut lit = None;
    read.query::<&Beacon>().for_each(|b| lit = b.lit);
    let seen = format!("{lit:?}");
    ConditionValue::new(lit.map(|t| t.0) == Some(91), seen)
}

/// The walk under `args`: W for 90 ticks with a save and a load after 45, the
/// stick let go, E pressed, and a rollback of the last ten ticks.
pub fn walk(args: Args) -> Scenario {
    let start = Start::new(&args, SEED, IDENTITY)
        .player(PlayerStart::new(Player(0), &["act", "jump", "move"]))
        .view(ViewStart::new(0, 800.0, 600.0, 1.0));
    let scenario = Scenario::new("the walk to the beacon", start)
        .step(Step::axis(Player(0), "move", [0.0, 1.0]))
        .step(Step::advance(44))
        .step(Step::save_load())
        .step(Step::advance(45))
        .step(Step::axis(Player(0), "move", [0.0, 0.0]))
        .step(Step::press(Player(0), "act"))
        .expect(Expect::message(LIT, 1, JournalRange::SinceLastStep))
        .step(Step::release(Player(0), "act"))
        .step(Step::rollback(10))
        .step(Step::advance(30))
        .step(Step::record_replay())
        .expect(Expect::world(Condition::new("one beacon is lit", one_lit)))
        .expect(Expect::world(Condition::new(
            "the beacon is lit at the press",
            lit_at_the_press,
        )));
    #[cfg(debug_assertions)]
    let scenario = scenario.prove_scratch();
    scenario
}

#[test]
fn the_walk_lights_the_beacon_through_a_save_a_rollback_and_a_replay() {
    let report = walk(Args::default()).run::<Greybox>();
    println!("{report}");
    report.assert();
}

/// A press where the player begins, six and a half metres from the beacon.
fn press_at_the_start(seeded: Seeded) -> exact_game_scenario::Report {
    let args = Args {
        seeded,
        ..Args::default()
    };
    let start = Start::new(&args, SEED, IDENTITY)
        .player(PlayerStart::new(Player(0), &["act", "jump", "move"]));
    Scenario::new("a press at the start lights nothing", start)
        .step(Step::press(Player(0), "act"))
        .expect(Expect::message(LIT, 0, JournalRange::SinceLastStep))
        .run::<Greybox>()
}

#[test]
fn a_press_at_the_start_lights_nothing() {
    press_at_the_start(Seeded::None).assert();
}

#[test]
fn seeded_a_beacon_lit_from_anywhere_is_refused_by_the_scenario() {
    let report = press_at_the_start(Seeded::LightsFromAnywhere);
    assert!(!report.passed(), "{report}");
}

#[test]
fn the_drive_ends_at_its_pin() {
    let hashes = exact_game_greybox::drive::architecture_hashes();
    let last = hashes.last().expect("a pin");
    println!("GREYBOX drive {:#018x}", last.world);
    assert_eq!(last.world, exact_game_greybox::drive::PINNED);
    exact_game_greybox::drive::walk(Args::default())
        .run::<Greybox>()
        .assert();
}
