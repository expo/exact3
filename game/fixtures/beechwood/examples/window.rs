//! Beechwood in a window, live: `cargo run --release -p exact-game-beechwood
//! --example window`. The walk loops; the native host's flags (`--size WxH`,
//! `--scale S`, `--seconds T`) apply.
use exact_game_beechwood::{producers, Beechwood, IDENTITY, SEED};
use exact_game_native::{run, Options, Start};

fn main() -> std::process::ExitCode {
    let start = Start::new(IDENTITY, ()).seed(SEED).producers(producers);
    run::<Beechwood>(Options {
        title: "Beechwood",
        start,
        bindings: None,
        size: [1280.0, 720.0],
    })
}
