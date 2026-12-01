//! The drive `game prove` runs natively and as wasm32: `drive()` of `tests/game.rs`.
//! `write <file>` encodes it, and `run <file>` runs an encoded drive and prints its pins.
use exact_game_starter_2d::TheGame;

#[allow(dead_code, unused_imports)]
#[path = "../tests/game.rs"]
mod game;

fn main() -> std::process::ExitCode {
    exact_game_scenario::drive_program::<TheGame>(game::drive)
}
