#[path = "../play.rs"]
mod game_play;
mod scene;

#[no_mangle]
pub extern "C" fn physics_digest() -> u64 {
    scene::digest()
}

#[no_mangle]
pub extern "C" fn physics_swept_digest() -> u64 {
    scene::swept::digest()
}

#[no_mangle]
pub extern "C" fn physics_query_digest() -> u64 {
    scene::query_digest()
}

#[no_mangle]
pub extern "C" fn physics_game_digest() -> u64 {
    game_play::digest()
}

#[no_mangle]
pub extern "C" fn physics_obstacle_digest() -> u64 {
    scene::obstacles::digest::<false>()
}

#[no_mangle]
pub extern "C" fn physics_packs_digest() -> u64 {
    scene::packs::digest()
}
