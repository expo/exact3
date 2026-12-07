//! Opt-in temporal upscaling contract, motion vectors, multi-backend conventions,
//! and portable WGSL TAAU compute pass (LLP 1183.028).
//!
//! Games that do not opt into temporal upscaling do not depend on this crate and
//! link zero bytes of upscaling code (LLP 1183 D0, D10).

#![forbid(unsafe_code)]

mod config;
mod fsr3;
mod jitter;
mod motion;
mod pipeline;
mod taau;

pub use config::{
    HistoryDecision, HistoryTracker, QualityPreset, RenderGraphStage, ResolvedScale, UpscaleConfig,
    UpscaleError, MAX_DIMENSION, RENDER_GRAPH_ORDER,
};
pub use fsr3::{
    Fsr3FrameBindings, Fsr3Params, Fsr3Pass, Fsr3PipelineHandles, FSR3_ACCUMULATE_ENTRY,
    FSR3_ACCUMULATE_SHADER, FSR3_PREPARE_ENTRY, FSR3_PREPARE_SHADER, FSR3_RCAS_ENTRY,
    FSR3_RCAS_SHADER, FSR3_WORKGROUP_SIZE,
};
pub use jitter::{apply_jitter, halton, halton_jitter_px, jitter_ndc, phase_count, JitterFrame};
pub use motion::{
    compute_motion_vector_for_backend, compute_motion_vector_uv, compute_sky_motion_vector_uv,
    invert_mat4, ndc_to_uv, project_clip, same_tick_frame_poses, uv_to_ndc, BackendConventions,
    MotionBackend, MotionInput, UpscaleDispatch, UpscalerBackend, BEHIND_CAMERA_MV_SENTINEL,
};
pub use pipeline::{
    BilinearPass, CameraMotionPass, ComputePassHandles, EdrToneMapPass, FilmicToneMapPass,
    ToneMapGrading, BILINEAR_ENTRY, BILINEAR_SHADER, CAMERA_MOTION_ENTRY, CAMERA_MOTION_SHADER,
    EDR_TONEMAP_ENTRY, EDR_TONEMAP_SHADER, SUPPORT_WORKGROUP_SIZE, TONEMAP_ENTRY, TONEMAP_SHADER,
};
pub use taau::{
    TaauFrameBindings, TaauParams, TaauPass, TaauPipelineHandles, TAAU_ENTRY, TAAU_SHADER,
    TAAU_WORKGROUP_SIZE,
};
