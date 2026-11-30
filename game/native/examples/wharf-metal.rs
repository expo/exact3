//! Wharf in a window on the Metal executor:
//! `cargo run -p exact-game-native --example wharf-metal`. The game's shader
//! bundle is `wharf.shaders` beside the executable (gpu/census README, "A game's
//! shader bundle"); nothing is compiled from source. The arrow keys or A and D
//! move the crane, and Space, S or the down arrow drops a crate.
//!
//! It calls the Metal screen's entry in every build, and so draws on the Metal
//! executor or refuses: with no bundle beside it, a run that draws refuses the
//! missing bundle. Built without the host's wgpu screen
//! (`--no-default-features`), as a Mac's product is, it links no wgpu.

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    on_metal::main()
}

/// The Metal screen is Apple's: elsewhere this refuses, naming the one to run.
#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("the Metal screen runs on macOS; fix: run --example wharf");
    std::process::ExitCode::FAILURE
}

#[cfg(target_os = "macos")]
#[path = "support/bundle.rs"]
mod bundle;
#[cfg(target_os = "macos")]
#[path = "support/wharf_keys.rs"]
mod keys;

#[cfg(target_os = "macos")]
mod on_metal {
    use super::{bundle, keys};
    use exact_game_native::{metal, Options, Start};
    use exact_game_wharf::{producers, Args, WharfGame, IDENTITY};

    pub fn main() -> std::process::ExitCode {
        // The seed its page and its pinned runs start from.
        let start = Start::new(IDENTITY, Args::default())
            .seed(1)
            .producers(producers);
        let start = match bundle::beside("wharf.shaders") {
            Ok(Some(bundle)) => start.shaders(bundle),
            Ok(None) => start,
            Err(unread) => {
                eprintln!("{unread}");
                return std::process::ExitCode::FAILURE;
            }
        };
        metal::run::<WharfGame>(Options {
            title: "Wharf",
            start,
            bindings: Some(keys::bindings()),
            size: keys::SIZE,
        })
    }
}
