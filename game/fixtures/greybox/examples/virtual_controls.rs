//! Grey Box's page with author-mapped fingers alongside the original stick.
#![forbid(unsafe_code)]
pub use exact_game_greybox::*;
#[cfg(target_arch = "wasm32")]
exact_game_web::export_virtual_controls!();
