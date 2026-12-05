//! Opt-in pure CSS style authoring, parsing, theme, scale, role, and shadow modules
//! extracted from `kernel/src/style/` (LLP 1210.000 D1).
//!
//! Gated behind the `css` Cargo feature so `--no-default-features` and release `hello`
//! stay strictly `#![no_std]` and link zero extra bytes (P9).

pub mod backdrop;
pub mod color_parse;
pub mod color_value;
pub mod corner;
pub mod features;
pub mod metrics;
pub mod profiled;
pub mod relative;
pub mod roles;
pub mod scale;
pub mod shadow;
pub mod sides;
pub mod stroke;
pub mod style_value;
pub mod theme;
pub mod time;
pub mod variations;
pub mod viewport;
pub mod wide;

pub use backdrop::{link as link_backdrop_filter, BackdropFilter, BackdropOp};
pub use color_parse::{parse_css_number, parse_pixel_length};
pub use color_value::{color_css, color_text, ColorText, ColorValue};
pub use corner::{link as link_corners, Corner, CornerShape, APPLE_EXTENT, APPLE_ON_THE_WEB};
pub use features::FontFeatures;
pub use shadow::{link as link_shadows, BoxShadow, BoxShadows, GlyphShadow, TextShadow};
pub use stroke::link as link_text_stroke;
pub use style_value::StyleValue;
pub use variations::FontVariations;
pub use viewport::{ViewportDimensions, ViewportUnit};

/// CSS custom-property prefix for local safe-area insets (LLP 1123 D9).
pub const LOCAL_PREFIX: &str = "--exact-safe-area-inset-";

pub(crate) fn diagnostic(args: core::fmt::Arguments<'_>) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{args}");
}
