//! Unified inline formatting (LLP 1186).
#![forbid(unsafe_code)]
#![cfg_attr(not(feature = "std"), no_std)]
extern crate alloc;
#[allow(unused_imports)]
mod prelude {
    pub(crate) use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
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
