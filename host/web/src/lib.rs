//! Shared CSS and HTML projection for the JavaScript target (LLP 1177 §2).
//!
//! The DOM mirrors the kernel tree. Rust projects the kernel's style rows
//! into CSS; the browser performs layout and plays transitions, so those
//! transitions need no per-frame Rust work. CSS Exclusions is the exception:
//! optional glue measures segments and places the separate textflow wasm's
//! fragments, feeding browser frames and CSS back into Rust geometry.
//!
//! The default build exposes the projection helpers without a runner or wasm
//! entry. Tests and `reference-host` also expose the native reference host:
//! after a commit it reads the kernel receipt and emits create, props, style,
//! children and destroy operations that make the DOM equal to that tree.
//! The host glue applies the batch, forwards events and ticks the clock;
//! application logic stays in the plan.
//!
//! - [`css`] projects style rows into CSS declarations once.
//! - `batch` serializes the operations the reference glue applies.
//! - [`motion`] lowers springs, which CSS cannot play directly, to frames
//!   using the shared motion engine once per release.
//! - `host` adapts receipts, events and timers to the DOM.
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
pub use link::{link, AnimationsLink, Linked};
