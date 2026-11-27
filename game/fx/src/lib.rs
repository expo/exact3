//! Hostless particle content, declarations and histories (LLP 1183.010).
#![forbid(unsafe_code)]
pub mod definition;
mod effect;
mod history;
mod look;
mod particle;
pub use effect::*;
pub use exact_game_core::{Curve, Tick};
pub use history::*;
pub use look::*;
pub use particle::*;
pub const WGSL: &str = exact_game_math::shader_text!(exact_game_core::TRACK_WGSL, definition::TEXT);

/// The particle evaluator's track dependencies, selected from the generated definition.
pub const LOCAL_WGSL: &str = exact_game_math::shader_text!(
    exact_game_math::mix::TEXT,
    shader_part("fn exact_track_started", "fn exact_track_past"),
    shader_part("fn exact_track_ease", "fn exact_track_units"),
    shader_part("fn exact_track_f32", ""),
    definition::TEXT
);
const fn shader_part(from: &str, to: &str) -> &'static str {
    const fn find(text: &[u8], name: &[u8]) -> usize {
        let mut i = 0;
        while i + name.len() <= text.len() {
            let mut n = 0;
            while n < name.len() && text[i + n] == name[n] {
                n += 1;
            }
            if n == name.len() {
                return i;
            }
            i += 1;
        }
        panic!("generated shader function missing");
    }
    let text = exact_game_core::sampling::TEXT.as_bytes();
    let start = find(text, from.as_bytes());
    let end = if to.is_empty() {
        text.len()
    } else {
        find(text, to.as_bytes())
    };
    match std::str::from_utf8(text.split_at(end).0.split_at(start).1) {
        Ok(text) => text,
        Err(_) => panic!("generated shader is UTF-8"),
    }
}
