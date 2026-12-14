//! Exact's pure `#![no_std]` schema vocabulary, symbol paths, and metric tables
//! generated from `kernel/tables/schema.json` (single table authority, P15).
//!
//! Zero layout, CSS parser, or kernel runtime dependencies: every crate that
//! only needs `NodeType`, `PropId`, `StyleId`, enum vocabularies, `Icon` /
//! `symbol_path_in`, or metric/type-ramp tables depends on `exact-schema`
//! without linking `exact-kernel` or `taffy`.

#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;

#[allow(missing_docs, clippy::all)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/schema.rs"));
}

pub use generated::*;

pub mod bars;
pub mod confirmation;
pub mod control;
mod enums;
pub mod font_features;
pub mod font_variations;
pub mod gradient;
pub mod metrics;
mod node;
pub mod paint_order;
pub mod rotation;
pub mod safe_area;
mod scroll_edge;
mod symbols;
pub mod text;

pub use control::ControlKind;
pub use enums::{DialogAction, IdHasher, OverEdge, SnapAlign, UnderEdge};
pub use font_features::FontFeatures;
pub use font_variations::FontVariations;
pub use symbols::{apple_symbol_name, symbol_path, symbol_path_in, Icon, SymbolPath, SymbolSet};
pub use text::{
    AxisOffer, ButtonFonts, ControlFont, ControlTextStyles, FontEdges, InlineBox, InlineEdges,
    Markup, MarkupAtoms, Offer, Paragraph, SymbolRequest, TextEdges, TextMeasureRequest,
    TextMetrics, TextRun, TextStyle, INLINE_BOX_TEXT,
};
