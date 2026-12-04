//! Unified inline formatting (LLP 1186).
#![forbid(unsafe_code)]
#[macro_use]
mod work;
pub mod bidi;
pub mod collapse;
pub mod edit;
pub mod grapheme;
pub mod itemize;
pub mod items;
pub mod linebreak;
pub mod lines;
pub mod shaping;
pub mod whitespace;

pub use collapse::{collapse, Collapsed, Edit};
pub use exact_layout::WhiteSpace;
