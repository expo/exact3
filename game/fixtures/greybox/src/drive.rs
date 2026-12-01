//! The walk to the beacon as a portable drive: a new field, the axis and the press
//! by tick, and a pin at the end, which every architecture runs to one hash
//! (`game/scripts/architectures exact-game-greybox architecture_hash`).

use crate::{Args, Greybox, IDENTITY, SEED};
use exact_game_core::Player;
use exact_game_scenario::{Expect, Pin, PlayerStart, Scenario, Start, Step};

/// The world hash the walk ends at, on every architecture.
pub const PINNED: u64 = 0xe4cd_aa90_13b4_a3c4;

/// The walk: W for 90 ticks, the stick let go, E pressed and released, and the
/// glow's half second and more after it, with the end pinned.
pub fn walk(args: Args) -> Scenario {
    let start = Start::new(&args, SEED, IDENTITY)
        .player(PlayerStart::new(Player(0), &["act", "jump", "move"]));
    Scenario::new("the walk to the beacon, driven", start)
        .step(Step::axis(Player(0), "move", [0.0, 1.0]))
        .step(Step::advance(89))
        .step(Step::axis(Player(0), "move", [0.0, 0.0]))
        .step(Step::press(Player(0), "act"))
        .step(Step::release(Player(0), "act"))
        .step(Step::advance(40))
        .expect(Expect::pin(Pin {
            world: (PINNED != 0).then_some(PINNED),
            emitted: None,
            state: None,
        }))
}

/// The walk's encoded start, input script and pins.
pub fn architecture_drive() -> Vec<u8> {
    walk(Args::default())
        .drive()
        .expect("the walk is a portable drive")
        .encode()
}

/// Every hash the walk's drive gives here.
pub fn architecture_hashes() -> Vec<exact_game_scenario::DriveHash> {
    exact_game_scenario::drive::<Greybox>(&architecture_drive()).expect("the walk's drive runs")
}
