//! The game in a window: `cargo run`. `cargo run -- --held --ticks 60 --hash` runs
//! it with no window and prints the hash it ran to.
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use exact_game_native::{run_native, Options, Start};
    use exact_game_starter_2d::{bindings, Args, TheGame, IDENTITY, SEED};
    use exact_game_web::WebGame;

    let start = Start::new(IDENTITY, Args::default())
        .seed(SEED)
        .producers(<TheGame as WebGame>::producers);
    run_native::<TheGame>(Options {
        title: "Starter 2D",
        start,
        bindings: Some(bindings()),
        size: [640.0, 360.0],
    })
}

#[cfg(target_arch = "wasm32")]
fn main() {}
