#[path = "../src/minify.rs"]
mod minify;
#[cfg(debug_assertions)]
use exact_game_fx::definition;
use exact_game_fx::LOCAL_WGSL;

fn check(text: &str) {
    assert!(text.len() <= 6_826, "local shader bytes: {}", text.len());
    assert!(!text.contains("dimensions"), "long local name");
    assert!(!text.contains("//"), "comment survived generation");
    for name in ["fx_slot", "fx_initial", "fx_frame", "exact_track_started"] {
        assert!(text.contains(&format!("fn {name}(")), "function anchor");
    }
    exact_game_render_core::validate_shader("minified particle definition", text);
}
#[test]
fn compile_time_minification_keeps_valid_anchors_under_its_bar() {
    eprintln!("minified local shader bytes={}", LOCAL_WGSL.len());
    check(LOCAL_WGSL);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_unminified_definition_is_refused() {
    assert!(std::panic::catch_unwind(|| check(definition::TEXT)).is_err());
}
#[test]
fn compaction_preserves_separate_operator_and_word_tokens() {
    const SOURCE: &str = "fn fx_test(dimensions: f32) -> f32 { return dimensions - -1.0f; }";
    let (bytes, len) = minify::compact::<{ SOURCE.len() }>(SOURCE, true);
    let text = std::str::from_utf8(&bytes[..len]).unwrap();
    assert!(text.contains("- -"));
    assert!(text.contains("return _a"));
    exact_game_render_core::validate_shader("operator boundaries", text);
}
