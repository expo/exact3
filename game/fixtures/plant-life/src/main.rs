//! Plant Life in a window: `cargo run -p exact-game-plant-life`.
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    match exact_game_plant_life::window::window() {
        Ok(options) => exact_game_native::run(options),
        Err(refused) => {
            eprintln!("{refused}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
