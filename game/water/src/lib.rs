//! Stylized physical ocean water (`exact-game-water`): deterministic 4-wave Gerstner
//! surface math (Tier A + B) and HDR post-opaque [`WaterRenderer`] producer (Tier B).
//!
//! Zero dependency on `exact-game-physics-3d` (P9); physics buoyancy coupling lives in
//! `exact-game-water-physics`.

#![forbid(unsafe_code)]

mod renderer;
mod text;
pub mod wave;

pub use renderer::{map_radial_point, WaterRenderer};
pub use wave::{
    forward_sample, forward_with_steepnesses, normalized_steepnesses, sample,
    sample_with_steepnesses, ForwardSample, GerstnerWave, WaterSurface, WaveSample,
    MAX_STEEPNESS_SUM,
};

exact_game_core::components! {
    looks: [WaterSurface],
}
