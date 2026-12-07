//! Lean client-only Exact SDUI host runtime (`LLP 1210.000` D1–D7, `P9`, `P12`).
//!
//! Mobile, desktop, and Wasm hosts link ONLY `exact-sdui-wire` + `exact-sdui-host`
//! (never server-side JSONL compilers, infix parsers, TeX/diagram parsers, or TS SDK codegen).
#![deny(unsafe_op_in_unsafe_fn)]

pub mod chart;
pub mod ffi;
#[cfg(any(target_os = "android", test))]
#[doc(hidden)]
pub mod jni;
pub mod remote_runtime;
pub mod runtime;
pub mod scene_project;

pub use chart::{
    encode_base64, encode_hit_targets_wire, lower_chart, scrub_nearest, ChartHitTarget, ChartMark,
    ChartVectorLowering, FLAG_LINEAR_GRADIENT, FLAG_NON_SCALING_STROKE, FLAG_SCRUBBABLE,
};
pub use remote_runtime::{
    ClientIslandInstance, DispatchedServerAction, KeepSnapshot, RemoteRegion,
};
pub use runtime::{WidgetHost, WidgetRegion, WidgetRenderState, WidgetStepOutcome};
pub use scene_project::{
    role_for_kind, semantic_tag, ProjectedAction, ProjectedChartSpec, ProjectedNode,
    ProjectedScene, ROLE_BUTTON, ROLE_COMBOBOX, ROLE_IMG, ROLE_REGION, ROLE_SLIDER, ROLE_SWITCH,
    ROLE_TABLE, ROLE_TABLIST, ROLE_TEXT, ROLE_TEXTBOX,
};
