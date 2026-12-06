//! Native terminal host over `CoreEngine`, `exact-scene`, and `TerminalCompanion`
//! (LLP 1211).
//!
//! Linked only by terminal binaries and verification tests; adds zero bytes to
//! non-terminal web, iOS, and Android builds (P9).

/// Width of one terminal character cell in CSS pixels (`1ch`).
pub const COLUMN: f32 = 8.0;
/// Height of one terminal character cell in CSS pixels (`1lh`).
pub const ROW: f32 = 16.0;

pub mod color;
pub mod grid;
pub mod host;
#[cfg(feature = "ibex")]
pub mod ibex;
pub mod image;
pub mod inline;
pub mod keys;
pub mod measure;
pub mod paint;
pub mod pointer;
pub mod term;
#[cfg(feature = "vt")]
pub mod vt;

/// Re-exports referenced by build-time generated product terminal links (`exact_core_link::emit_terminal`).
#[doc(hidden)]
pub mod __links {
    pub use exact_core;
    pub use exact_core_engine;
    pub use exact_core_eval;
    pub use exact_core_fetch;
    pub use exact_core_layout;
    pub use exact_core_plan;
    pub use exact_plan;
}

pub use color::ColorDepth;
pub use grid::{CellRect, Grid, Rgb, Style};
pub use host::{After, CallHandler, FixtureHttp, Host, HttpHandler, Mode};
#[cfg(feature = "ibex")]
pub use ibex::IbexModule;
pub use keys::{Decoder, Key, MouseEvent, MouseKind, TermInput};
pub use measure::{columns, wrap_text, CellPlatform};
pub use paint::{paint, PaintContext, Painted};
#[cfg(feature = "vt")]
pub use vt::Vt;
