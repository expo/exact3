//! Wharf on the Vulkan screen with its baked bundle beside the executable.
//! Build with `--no-default-features` for the Vulkan executor alone.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    baked::main()
}

/// On other systems, name the example that runs there.
#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("the Vulkan screen runs on Linux; fix: run --example wharf");
    std::process::ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
#[path = "support/bundle.rs"]
mod bundle;
#[cfg(target_os = "linux")]
#[path = "support/wharf_keys.rs"]
mod keys;

#[cfg(target_os = "linux")]
#[path = "support/wharf_baked.rs"]
mod baked;
#[cfg(target_os = "linux")]
use exact_game_native::vulkan as screen;
