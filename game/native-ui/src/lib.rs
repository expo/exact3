//! Reusable native Exact Contract UI host for exact3 games.
//!
//! Mounts any `.contract` UI over a native game window (`exactSurface(<name>)`
//! and `postMessage(cmd, <name>)`) on Exact 3's `exact-layout` solvers
//! (zero `exact-kernel`, zero `exact-runner`, zero `vendor/taffy`).
//!
//! Compiler hot-reload (`contract/cli`, `exact-js-ibex-compile`) is gated behind
//! the optional `dev-hot-reload` feature; local macOS AppKit preview (`macos.rs`)
//! is gated behind the optional `dev-preview` feature (`rules/DEFERRED.md`).

pub mod anchors;
pub mod audit;
pub mod durable_bridge;
mod eval;
mod layout_tree;
pub mod session;

#[cfg(all(target_os = "macos", feature = "dev-preview"))]
pub mod macos;

pub use anchors::{project_world_anchor, AnchorTable, ProjectedAnchor};
pub use audit::{
    audit_contract_matrix, check_surface_keys, monospace_width, pseudo_localize_json, HudIssue,
    HudMatrixReport, SurfaceKeyReport, ViewportProfile, STANDARD_VIEWPORTS,
};
pub use durable_bridge::{slot_record_edit, ByteStoreAdapter, SlotRecord, SlotSummary};
pub use session::{
    apple_symbol_name, AxisOffer, ContractSession, MonospaceMeasurer, PaintKind, PaintNode,
    TextMeasureRequest, TextMeasurer, TextMetrics, TextRun, TextStyle, ViewId,
};

#[cfg(all(target_os = "macos", feature = "dev-preview"))]
pub use macos::{AppKitContractOverlay, AppKitTextMeasurer, AuditReport};
