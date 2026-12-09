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
pub mod metrics;
mod node;
pub mod paint_order;
mod symbols;
#[cfg(not(exact_core_no_std))]
pub mod text;

pub use control::ControlKind;
pub use enums::{DialogAction, IdHasher, OverEdge, SnapAlign, UnderEdge};
pub use symbols::{apple_symbol_name, symbol_path, symbol_path_in, Icon, SymbolPath, SymbolSet};
