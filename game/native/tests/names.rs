//! What a caller can name. The host's default entry, `run`, is behind the host's
//! wgpu screen and nowhere else: a build without that screen exports no `run`
//! at the crate's root, so a caller's own `run` beside a glob import of the host
//! is the one it names. Compiled only without the wgpu screen:
//! `cargo test -p exact-game-native --no-default-features --test names`.
#![cfg(all(target_os = "macos", not(feature = "wgpu")))]

mod own {
    pub fn run() -> u8 {
        7
    }
}

use exact_game_native::*;
use own::*;

#[test]
fn without_the_wgpu_screen_the_host_exports_no_run_and_the_metal_entry_is_named() {
    assert_eq!(run(), 7);
    // The Metal screen's entry is what such a binary calls.
    let _entry: fn(Options<exact_game_web_fixture::Drift>) -> std::process::ExitCode = metal::run;
}
