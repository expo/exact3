#![cfg(debug_assertions)]
mod common;
use exact_game_fx::{definition, WGSL};

fn exported_definition(text: &str) {
    common::validate_shader("exported particle definition", text);
    let expected = exact_game_math::shader_text!(exact_game_core::TRACK_WGSL, definition::TEXT);
    assert!(
        text == expected,
        "export must contain the whole generated definition"
    );
}

#[test]
fn exported_shader_matches_every_function_of_the_definition() {
    exported_definition(WGSL);
}

#[test]
fn seeded_stale_exports_are_refused_through_the_export_check() {
    for (from, to) in [
        ("2146121005u", "2146121007u"),
        ("return age;", "return age + 1u;"),
        ("return origin +", "return 1.0f + origin +"),
    ] {
        let stale = WGSL.replace(from, to);
        assert_ne!(stale, WGSL, "seed must change the exported text");
        common::validate_shader("stale but valid export", stale.clone());
        assert!(std::panic::catch_unwind(|| exported_definition(&stale)).is_err());
    }
}
