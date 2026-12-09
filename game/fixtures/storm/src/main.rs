//! Approaching Storm native / headless snapshot runner.
//!
//! Example:
//! `cargo run --manifest-path game/Cargo.toml -p exact-game-storm -- --held --ticks 60 --screenshot storm.png --report storm.json --size 1280x720`
#![forbid(unsafe_code)]

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn main() -> std::process::ExitCode {
    exact_game_native::run(exact_game_storm::window())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn main() {}
