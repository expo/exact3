//! Shared CSS and HTML projection for the JavaScript target (LLP 1177 §2, LLP 1210.004 D4).
//!
//! - [`css`] projects style rows into CSS declarations once.
//! - [`motion`] lowers springs, which CSS cannot play directly, to frames
//!   using the shared motion engine once per release.
//! - [`document`] writes the same DOM as HTML before browser layout, so the
//!   page exists before its runtime starts.
//! - [`link`] selects capabilities for the generated entry and refuses a
//!   plan that uses more than the artifact registered.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod browser;
pub mod colors;
pub mod css;
#[path = "projection.rs"]
pub mod host;
mod json;
pub mod link;
pub mod motion;
mod projection_layers;
mod text_box_css;

pub use host::document;
pub use link::{link, AnimationsLink, HostError, Linked};
