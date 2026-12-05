#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    exact_game_native::run_native(exact_game_belfry::window())
}

#[cfg(target_arch = "wasm32")]
fn main() {}
