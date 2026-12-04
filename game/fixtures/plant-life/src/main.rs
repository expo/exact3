//! Plant Life in a window: `bun game/fixtures/plant-life/build.mjs --window`.
#![forbid(unsafe_code)]

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn main() -> std::process::ExitCode {
    match exact_game_plant_life::window::window() {
        Ok(options) => exact_game_native::run(options),
        Err(refused) => {
            eprintln!("{refused}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn main() {}
