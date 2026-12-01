//! The fixture in a window on the Metal executor:
//! `cargo run -p exact-game-native --example drift-metal`. The game's shader
//! bundle is `drift.shaders` beside the executable (gpu/census README, "A game's
//! shader bundle"); nothing is compiled from source.
//!
//! It calls the Metal screen's entry in every build, and so draws on the Metal
//! executor or refuses: with no bundle beside it, a run that draws refuses the
//! missing bundle. Built without the host's wgpu screen
//! (`--no-default-features`) it links no wgpu.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    baked::main()
}

/// The Metal screen is Apple's: elsewhere this refuses, naming the one to run.
#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("the Metal screen runs on macOS; fix: run --example drift");
    std::process::ExitCode::FAILURE
}

#[cfg(target_os = "macos")]
#[path = "support/bundle.rs"]
mod bundle;

#[cfg(target_os = "macos")]
#[path = "support/drift_baked.rs"]
mod baked;
#[cfg(target_os = "macos")]
use exact_game_native::metal as screen;
