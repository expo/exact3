//! Easel in a window, drawn from what the bake wrote into `$EASEL_BAKED`
//! (`scene-check <description> assets --assets assets <dir>`).
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    let Some(baked) = std::env::var_os("EASEL_BAKED") else {
        eprintln!("fix: set EASEL_BAKED to the directory the bake wrote");
        return std::process::ExitCode::from(2);
    };
    exact_game_native::run_native(exact_game_easel::window(baked.into()))
}

#[cfg(target_arch = "wasm32")]
fn main() {}
