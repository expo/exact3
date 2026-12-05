//! Opt-in pure CSS style authoring, parsing, theme, scale, role, shadow, grid,
//! gradient, clip, timeline, and `StyleProps` modules extracted from `kernel/src/style/`
//! (LLP 1210.000 D1).
//!
//! Gated behind the `css` Cargo feature so `--no-default-features` and release `hello`
//! stay strictly `#![no_std]` and link zero extra bytes (P9).

pub mod backdrop;
pub mod bars;
pub mod border;
pub mod calc;
pub mod cells;
pub mod clip;
pub mod color_parse;
pub mod color_value;
pub mod control_fonts;
pub mod corner;
pub mod decoration;
pub mod dimension;
pub mod effects;
pub mod env;
pub mod error;
pub mod features;
pub mod finite;
pub mod gradient;
pub mod grid;
pub mod intern;
pub mod metrics;
pub mod node_facts;
pub mod paint_order;
pub mod position_try;
pub mod profiled;
pub mod ratio;
pub mod relative;
pub mod roles;
pub mod scale;
pub mod shadow;
pub mod shape_outside;
pub mod sides;
pub mod snap;
pub mod space;
pub mod stroke;
pub mod style_props;
pub mod style_value;
pub mod svg;
pub mod symbols;
pub mod text_decorations;
pub mod text_style;
pub mod text_transform;
pub mod theme;
pub mod time;
pub mod timeline;
pub mod touch_action;
pub mod variations;
pub mod viewport;
pub mod wide;
mod wire_animation;
pub mod wire_codec;

pub use backdrop::{link as link_backdrop_filter, BackdropFilter, BackdropOp};
pub use border::inset_color;
pub use calc::Comparison;
pub use color_parse::{parse_css_number, parse_pixel_length};
pub use color_value::{color_css, color_text, ColorText, ColorValue};
pub use control_fonts::{ButtonFonts, ControlFont, ControlTextStyles};
pub use corner::{link as link_corners, Corner, CornerShape, APPLE_EXTENT, APPLE_ON_THE_WEB};
pub use dimension::{takes_text, Dimension, RowValue, StyleValueExt, MAX_GRID_TRACKS};
pub use effects::link as link_effects;
pub use env::{
    link as link_segments, uses_env, Edge, Env, EnvRefusal, Rect, Region, SegmentVar, TitleBarVar,
};
pub use error::{DecodeError, StyleDomainError, StyleValueError};
pub use exact_motion::color::css::link_wide as link_wide_colors;
pub use exact_motion::{link_animations, Animations, Transitions};
pub use features::FontFeatures;
pub use gradient::link as link_gradients;
pub use grid::{
    decode as decode_grid_rows, encode as encode_grid_rows, link as link_grid,
    set_dynamic as set_grid_dynamic, GridFitContent, GridLine, GridPlacement, GridRepeat,
    GridRepeatCount, GridTrack, GridTrackComponent, GridTrackMax, GridTrackMin, GridTracks,
};
pub use node_facts::{top_layer_position, top_layer_position_popover, NodeFacts};
pub use shadow::{link as link_shadows, BoxShadow, BoxShadows, GlyphShadow, TextShadow};
pub use shape_outside::{FlowShape, ShapeOutside};
pub use space::link as link_rotate;
pub use stroke::link as link_text_stroke;
pub use style_props::{InheritedStyle, StyleProps};
pub use style_value::StyleValue;
pub use symbols::link as link_symbol_palette;
pub use text_style::TextStyle;
pub use text_transform::link as link_text_transform;
pub use variations::FontVariations;
pub use viewport::{ViewportDimensions, ViewportUnit};

/// CSS custom-property prefix for local safe-area insets (LLP 1123 D9).
pub const LOCAL_PREFIX: &str = "--exact-safe-area-inset-";

pub fn diagnostic(args: core::fmt::Arguments<'_>) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{args}");
}

pub use crate::schema::*;
pub use crate::{Color, LineHeight, Vec2};
