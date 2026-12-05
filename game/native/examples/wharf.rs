//! Wharf in a window: `cargo run -p exact-game-native --example wharf`. The arrow
//! keys or A and D move the crane, and Space, S or the down arrow drops a crate.
use exact_game_native::{Options, Start};
use exact_game_wharf::{producers, Args, WharfGame, IDENTITY};

#[path = "support/wharf_keys.rs"]
mod keys;

fn main() -> std::process::ExitCode {
    // The seed its page and its pinned runs start from.
    let start = Start::new(IDENTITY, Args::default())
        .seed(1)
        .producers(producers);
    let options = Options {
        title: "Wharf",
        start,
        bindings: Some(keys::bindings()),
        size: keys::SIZE,
    };
    #[cfg(feature = "wgpu")]
    {
        exact_game_native::run::<WharfGame>(options)
    }
    #[cfg(not(feature = "wgpu"))]
    {
        exact_game_native::run_native::<WharfGame>(options)
    }
}
