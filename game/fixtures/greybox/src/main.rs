//! Grey box in a window: `cargo run -p exact-game-greybox`.
#![forbid(unsafe_code)]

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn main() -> std::process::ExitCode {
    exact_game_native::run(exact_game_greybox::window())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn main() {}
