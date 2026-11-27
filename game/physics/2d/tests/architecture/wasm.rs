mod scene;

#[no_mangle]
pub extern "C" fn physics_digest() -> u64 {
    scene::digest()
}
