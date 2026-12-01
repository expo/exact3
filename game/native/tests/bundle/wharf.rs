/// Wharf's registered shaders from the same start as the example.
#[cfg(target_os = "linux")]
pub fn bake(scratch: &std::path::Path) -> Vec<u8> {
    use exact_game_native::{Options, Start};
    use exact_game_wharf::{producers, WharfGame, IDENTITY};
    let options = Options::<WharfGame> {
        title: "Wharf",
        start: Start::new(IDENTITY, Default::default())
            .seed(1)
            .producers(producers),
        bindings: None,
        size: [
            exact_game_wharf::PICTURE.width,
            exact_game_wharf::PICTURE.height,
        ],
    };
    crate::bundle::bundle_in(scratch, &options, producers, 60, "wharf")
}
