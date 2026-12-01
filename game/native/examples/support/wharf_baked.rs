use super::{bundle, keys, screen};
use exact_game_native::{Options, Start};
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
    screen::run::<WharfGame>(Options {
        title: "Wharf",
        start,
        bindings: Some(keys::bindings()),
        size: keys::SIZE,
    })
}
