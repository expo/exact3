//! The fixture in a window: `cargo run -p exact-game-native --example drift`.
//! The arrow keys or A and D move the first body, Space gusts, and a click is
//! recorded where it lands.
use exact_game_native::{Options, Renderer, Start};
use exact_game_web_fixture::{Args, Drift, IDENTITY};

fn producers(renderer: &mut Renderer) {
    renderer.add(exact_game_drift::sprites());
    renderer.add(exact_game_drift::meshes());
}

fn main() -> std::process::ExitCode {
    let start = Start::new(IDENTITY, Args::default());
    let start = start.seed(exact_game_drift::SEED).producers(producers);
    let options = Options {
        title: "Drift",
        start,
        bindings: Some(exact_game_drift::bindings()),
        size: [544.0, 544.0],
    };
    #[cfg(feature = "wgpu")]
    {
        exact_game_native::run::<Drift>(options)
    }
    #[cfg(not(feature = "wgpu"))]
    {
        exact_game_native::run_native::<Drift>(options)
    }
}
