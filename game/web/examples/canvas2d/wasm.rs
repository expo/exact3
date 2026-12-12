mod game;

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(game::Walk);
#[cfg(target_arch = "wasm32")]
exact_game_web::export_bridge!();
