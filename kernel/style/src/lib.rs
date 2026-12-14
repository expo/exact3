//! Taffy-free CSS style storage, value grammars, color roles/themes, and wire
//! codecs generated from `kernel/tables/schema.json` (P11, P15).
//!
//! Consumers that parse CSS declarations, inspect `StyleProps`, evaluate
//! `calc()`/`env()`/`theme`/`roles`/`metrics`/`scale`, or encode/decode style
//! patches depend on `exact-kernel-style` without linking `exact-kernel` or
//! `taffy`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;

pub use exact_schema::{
    apple_symbol_name, bars, confirmation, safe_area, symbol_path, symbol_path_in, ControlKind,
    Icon, SymbolPath, SymbolSet,
};

/// Grouped-list row box predicates re-exported from `exact-schema`.
pub mod grouped {
    pub use exact_schema::bars::{authored_row_box, authored_subtitle_box};
}

/// Live-time format vocabulary re-exported from `exact-schema`.
pub mod time {
    pub use exact_schema::bars::TIME_FORMATS as FORMATS;
}

pub mod clip;
pub mod control;
pub mod corner;
pub mod decorations;
pub mod error;
pub mod generated;
pub mod gradient;
pub mod mono_text;
pub mod position_try;
pub mod props;
pub mod ratio;
pub mod row_json;
pub mod shape;
pub mod style;
pub mod style_tree;
pub mod svg;
pub mod timeline;
pub mod wire;

pub use control::{Choice, Progress, Range};
pub use error::{DecodeError, StyleDomainError, StyleValueError};
pub use generated::*;
pub use props::{PropList, PropValue};
pub use shape::ShapeOutside;
pub use style::{
    link_segments, uses_env, BoxShadow, Color, ColorValue, Dimension, Edge, Env, EnvRefusal,
    GridFitContent, GridLine, GridPlacement, GridRepeat, GridRepeatCount, GridTrack,
    GridTrackComponent, GridTrackMax, GridTrackMin, GridTracks, LineHeight, Rect, Region, RowValue,
    SegmentVar, StyleValue, TitleBarVar, Transitions, Vec2, ViewportUnit,
};

// A terminal host's stderr can share stdout's nonblocking open file description.
// Drop diagnostics on write failure so stopped output cannot panic the host.
#[doc(hidden)]
pub fn diagnostic(args: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{args}");
}
