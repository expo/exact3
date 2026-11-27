use exact_game_core::math::Pose;
#[cfg(debug_assertions)]
use exact_game_fx::WGSL;
use exact_game_fx::{Ring, Tick, LOCAL_WGSL};

fn shader(text: &str) {
    assert!(
        !text.contains("fn exact_track_fraction"),
        "unused track clock"
    );
    exact_game_render_core::validate_shader("local particle definition", text);
}
#[test]
fn local_shader_is_valid_without_the_unused_track_clock() {
    shader(LOCAL_WGSL);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_whole_track_text_is_refused() {
    assert!(std::panic::catch_unwind(|| shader(WGSL)).is_err());
}
fn density(seed: bool) {
    let (mut local, mut reference) = (Ring::new(12), Ring::new(12));
    for tick in 0..80 {
        let amount = if tick < 6 { 65536 } else { (tick % 4) * 16384 };
        if seed && tick == 6 {
            local.restore(None);
        }
        local.sample_density(Tick(tick), amount as u32);
        reference.sample(Tick(tick), Tick(tick), Pose::IDENTITY, amount as u32, false);
        assert_eq!(local.payload(), reference.payload());
        if tick % 13 == 0 {
            assert_eq!(
                local.restore(Some(Tick(tick.saturating_sub(3)))),
                reference.restore(Some(Tick(tick.saturating_sub(3))))
            );
            assert_eq!(local.payload(), reference.payload());
        }
    }
}
#[test]
fn local_density_uses_the_same_ring_through_wraps_and_restores() {
    density(false);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_cleared_first_density_history_is_refused() {
    assert!(std::panic::catch_unwind(|| density(true)).is_err());
}
