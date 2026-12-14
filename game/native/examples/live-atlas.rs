//! A live Metal sprite editor. Space or a click replaces the sheet.
#[cfg(target_os = "macos")]
#[path = "support/bundle.rs"]
mod bundle;
#[cfg(target_os = "macos")]
#[path = "atlas/preview.rs"]
mod preview;
#[cfg(target_os = "macos")]
#[path = "atlas/scene.rs"]
mod scene;
#[cfg(target_os = "macos")]
#[path = "atlas/window.rs"]
mod window;

#[cfg(target_os = "macos")]
fn main() -> Result<(), String> {
    let shaders = bundle::beside("live-atlas.shaders")?
        .ok_or("missing live-atlas.shaders; run the bake_live_atlas test with --ignored first")?;
    window::run(shaders, std::env::args().any(|a| a == "--check-window"))
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("The live Metal sprite editor runs on macOS.");
    std::process::ExitCode::FAILURE
}
