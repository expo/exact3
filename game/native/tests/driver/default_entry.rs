//! The host's default entry as a check drives it: Wharf started through
//! `exact_game_native::run`, with `wharf.shaders` beside the executable where
//! there is one. On macOS and Linux the binary holds both screens and `run` chooses
//! between them at start, which the first line it logs says. The link check
//! builds it in release and runs it held (`tests/links.rs`), and the window
//! check on macOS runs it in a window. Linux window checks request Vulkan directly.
//! It is no game's example:
//! the examples with one native screen call that screen's own entry.
use exact_game_native::{run, Options, Start};
use exact_game_wharf::{producers, Args, WharfGame, IDENTITY};

#[path = "../../examples/support/bundle.rs"]
mod bundle;
#[path = "../../examples/support/wharf_keys.rs"]
mod keys;

fn main() -> std::process::ExitCode {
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
    run::<WharfGame>(Options {
        title: "Wharf",
        start,
        bindings: Some(keys::bindings()),
        size: keys::SIZE,
    })
}
