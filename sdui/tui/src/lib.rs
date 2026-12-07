//! Native Terminal UI host and renderer for Exact SDUI (`LLP 1210.000`, `LLP 1211`,
//! `LLP 1222.000`–`1222.002`).
//!
//! Pure Rust, zero FFI/JNI overhead, and strict P9 isolation: adds zero bytes to non-SDUI
//! terminal binaries (`host/terminal`) and zero bytes to Web, iOS, and Android builds.

pub mod client;
pub mod inline;
pub(crate) mod layout;
pub mod leaves;
pub(crate) mod paint;
pub mod session;
pub mod surface;
pub mod term_loop;
pub mod theme;

pub use client::{
    HttpResponse, PushEvent, PushStreamSubscription, ResumeHeaders, SduiHttpClient,
    MAX_HTTP_BODY_BYTES,
};
pub use inline::{InlineSduiTranscript, SettledTurn};
pub use leaves::{
    paint_chart_leaf, paint_diagram_leaf, paint_half_blocks, paint_math_leaf,
    rasterize_vector_record, render_math_box_2d, GraphicsMode, MathGrid2D,
};
pub use session::{
    validate_projected_scene, ArenaView, TuiProfile, TuiSduiError, TuiSduiSession,
    MAX_FIRST_PARTY_NODES, MAX_SANDBOXED_NODES,
};
pub use surface::{TerminalIsland, TerminalSduiSurface, TuiSduiAction};
#[cfg(unix)]
pub use term_loop::run_tui_app;
pub use term_loop::TuiApp;
#[cfg(feature = "vt")]
pub use term_loop::TuiSduiVt;
pub use theme::TuiSduiTheme;
