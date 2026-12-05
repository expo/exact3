//! Style boundary: pure CSS style enums, colors, lengths, `StyleId`/`StyleMask`
//! (LLP 1210.000 D1) and development style trace records (LLP 1172.020 E10).
#![cfg_attr(not(feature = "std"), no_std)]
extern crate alloc;

use alloc::{boxed::Box, string::String, vec::Vec};
use serde::{Deserialize, Serialize};

pub mod color;
pub mod confirmation;
#[cfg(feature = "css")]
pub mod css;
pub mod length;
pub mod metrics;
pub mod paint_order;
pub mod schema;
pub mod snap;
pub mod symbol;

pub use color::{inset_color, top_level_comma, AuthoredColor, Color};
pub use length::{
    Edge, Extent, GradientDirection, GradientGeometry, GradientLength, LineHeight, RadialSize,
    Region, StopUnit, Vec2, MAX_LAYERS, MAX_SHADOWS, MAX_STOPS,
};
pub use schema::*;
pub use snap::SnapAlign;
pub use symbol::{
    apple_symbol_name, symbol, symbol_glyph, symbol_path, symbol_path_in, symbol_role, Icon,
    SymbolPath, SymbolSet, SYMBOL_ROLES, WHITE_SPACE_PRE_WRAP,
};

/// A public source identity and its half-open byte range, with one-based positions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleRange {
    pub file: String,
    pub start: u32,
    pub end: u32,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

/// One origin per resolved row. Inheritance references the ancestor's own record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StyleOrigin {
    Authored {
        range: StyleRange,
    },
    Shared {
        declaration: StyleRange,
        applying: StyleRange,
    },
    Token {
        name: String,
        binding: Box<StyleOrigin>,
        links: Vec<StyleRange>,
    },
    /// Omitted intent and the origin of the value presented in its place.
    Omitted {
        record: OmittedReader,
        default: Box<StyleOrigin>,
    },
    ComponentDefault {
        range: StyleRange,
    },
    Inherited {
        node: u32,
        property: String,
    },
    Default {
        owner: DefaultOwner,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultOwner {
    Platform,
    Css,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleValue {
    pub node: u32,
    pub property: String,
    pub value: String,
    pub origin: StyleOrigin,
    /// The live declaration decision for a conditional class, state part or token mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<SelectedDeclaration>,
}
/// A decision is separate from its origin: two declarations may resolve to one value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedDeclaration {
    pub candidates: Vec<StyleRange>,
    /// None when no authored candidate applies; the value's origin names the fallback.
    pub winner: Option<usize>,
    pub inputs: Vec<SelectionInput>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SelectionInput {
    Condition {
        value: bool,
        reads: Vec<String>,
    },
    State {
        name: String,
        value: bool,
        reads: Vec<String>,
    },
    Mode {
        axis: String,
        value: String,
    },
}
/// The subject first, followed by referenced ancestors, each stored once.
pub type StyleTrace = Vec<StyleValue>;

/// One unconditional alias to an inherited dial, with no observed value or owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OmittedReader {
    pub token: String,
    pub applying: StyleRange,
    pub alias: StyleRange,
    pub dial: String,
    pub declaration: StyleRange,
    pub kind: String,
    pub value: String,
}
