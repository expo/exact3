//! Unified inline formatting (LLP 1186).
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;
#[macro_use]
mod work;
pub mod bidi;
pub mod edit;
pub mod grapheme;
pub mod itemize;
pub mod items;
pub mod linebreak;
pub mod lines;
pub mod shaping;
pub mod whitespace;
