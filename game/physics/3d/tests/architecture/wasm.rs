mod free;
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
pub extern "C" fn physics_prism_digest() -> u64 {
    scene::added_shapes::prism()
}

#[no_mangle]
pub extern "C" fn physics_point_hull_digest() -> u64 {
    scene::added_shapes::point_hull()
}

#[no_mangle]
pub extern "C" fn physics_free_digest() -> u64 {
    free::read_family(1000, |_| {}).unwrap()
}

#[no_mangle]
pub extern "C" fn physics_heightfield_digest() -> u64 {
    scene::earlier_save()
}

#[no_mangle]
pub extern "C" fn physics_obstacle_digest() -> u64 {
    scene::obstacles::digest::<true>()
}

#[no_mangle]
pub extern "C" fn physics_packs_digest() -> u64 {
    scene::packs::digest()
}
