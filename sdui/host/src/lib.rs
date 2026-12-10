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
pub mod leaf_scene;
pub mod remote_runtime;
pub mod runtime;
pub mod scene_project;

pub use chart::{
    encode_base64, encode_hit_targets_wire, lower_chart, scrub_nearest, ChartHitTarget, ChartMark,
    ChartVectorLowering, FLAG_LINEAR_GRADIENT, FLAG_NON_SCALING_STROKE, FLAG_SCRUBBABLE,
};
pub use leaf_scene::{
    decode_sdv1, encode_sdv1, lower_diagram_leaf, lower_math_leaf, lower_node_leaf_scene,
    LeafTextRun, LeafVectorScene, MAX_SDV1_BYTES, MAX_SDV1_RUNS, SDV1_FLAG_BOLD,
    SDV1_FLAG_CENTERED, SDV1_MAGIC,
};
pub use remote_runtime::{
    ClientIslandInstance, DispatchedServerAction, KeepSnapshot, RemoteRegion,
};
pub use runtime::{
    FilePoisonLedger, WidgetHost, WidgetRegion, WidgetRenderState, WidgetStepOutcome,
};
pub use scene_project::{
    role_for_kind, semantic_tag, ProjectedAction, ProjectedChartSpec, ProjectedNode,
    ProjectedScene, ROLE_BUTTON, ROLE_COMBOBOX, ROLE_IMG, ROLE_REGION, ROLE_SLIDER, ROLE_SWITCH,
    ROLE_TABLE, ROLE_TABLIST, ROLE_TEXT, ROLE_TEXTBOX,
};
