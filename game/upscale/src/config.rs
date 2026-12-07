//! Render/display scale resolution, mip LOD bias, history reset tracking, and
//! render-graph ordering (LLP 1183.028).

use core::fmt;
use exact_game_core::math::{ceil, log2, powf, round};
use exact_gpu_device::SampleCount;

/// Maximum supported render or display dimension along either axis.
pub const MAX_DIMENSION: u32 = 8192;

/// Errors returned when validating an upscaling configuration or dispatch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UpscaleError {
    ZeroDimension([u32; 2]),
    DimensionExceedsMax { size: [u32; 2], max: u32 },
    RenderExceedsDisplay { render: [u32; 2], display: [u32; 2] },
    MsaaUnsupported(SampleCount),
    InvalidPreExposure(f32),
    InvalidHistoryAlpha { min: f32, max: f32 },
    InvalidGamma(f32),
    InvalidGrading,
    NonFiniteInput,
}

impl fmt::Display for UpscaleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroDimension(s) => write!(f, "upscale dimension cannot be zero: {s:?}"),
            Self::DimensionExceedsMax { size, max } => {
                write!(f, "upscale dimension {size:?} exceeds maximum {max}")
            }
            Self::RenderExceedsDisplay { render, display } => {
                write!(f, "render size {render:?} exceeds display size {display:?}")
            }
            Self::MsaaUnsupported(s) => write!(
                f,
                "temporal upscaling requires SampleCount::One (got {s:?})"
            ),
            Self::InvalidPreExposure(e) => {
                write!(f, "pre_exposure must be positive and finite (got {e})")
            }
            Self::InvalidHistoryAlpha { min, max } => {
                write!(
                    f,
                    "history alpha bounds must satisfy 0 < min <= max <= 1 (got {min}..={max})"
                )
            }
            Self::InvalidGamma(g) => {
                write!(f, "variance gamma must be positive and finite (got {g})")
            }
            Self::InvalidGrading => {
                write!(
                    f,
                    "tone-map grading requires vibrance/tints in 0..=16 and 0 <= split_low, split_high <= 60000 with split_high - split_low >= 1e-5"
                )
            }
            Self::NonFiniteInput => {
                write!(f, "non-finite floating-point value in upscale dispatch")
            }
        }
    }
}

impl std::error::Error for UpscaleError {}

/// Standard temporal upscaling quality presets matching FSR 2/3, DLSS, and MetalFX ratios.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityPreset {
    /// 1.0x native resolution (TAA anti-aliasing only, zero mip bias).
    Native,
    /// 1.5x per-axis upscale (~67% render resolution).
    Quality,
    /// 1.7x per-axis upscale (~59% render resolution).
    Balanced,
    /// 2.0x per-axis upscale (50% render resolution).
    Performance,
    /// 3.0x per-axis upscale (~33% render resolution).
    UltraPerformance,
    /// Explicit render resolution clamped against `display_size`.
    Custom { render_size: [u32; 2] },
}

impl QualityPreset {
    /// Nominal per-axis scale divisor (`display / render`), or `None` for `Custom`.
    pub const fn ratio_hint(self) -> Option<f32> {
        match self {
            Self::Native => Some(1.0),
            Self::Quality => Some(1.5),
            Self::Balanced => Some(1.7),
            Self::Performance => Some(2.0),
            Self::UltraPerformance => Some(3.0),
            Self::Custom { .. } => None,
        }
    }
}

/// Author-supplied temporal upscaling configuration for one view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UpscaleConfig {
    pub display_size: [u32; 2],
    pub preset: QualityPreset,
    pub samples: SampleCount,
    /// Exposure multiplier applied before Karis luma tone-compression.
    pub pre_exposure: f32,
}

impl UpscaleConfig {
    pub const fn new(display_size: [u32; 2], preset: QualityPreset) -> Self {
        Self {
            display_size,
            preset,
            samples: SampleCount::One,
            pre_exposure: 1.0,
        }
    }

    /// Validates dimensions, sample count, and exposure, returning resolved metrics.
    pub fn resolve(self) -> Result<ResolvedScale, UpscaleError> {
        if self.samples != SampleCount::One {
            return Err(UpscaleError::MsaaUnsupported(self.samples));
        }
        if !self.pre_exposure.is_finite() || self.pre_exposure <= 0.0 {
            return Err(UpscaleError::InvalidPreExposure(self.pre_exposure));
        }
        let [dw, dh] = self.display_size;
        if dw == 0 || dh == 0 {
            return Err(UpscaleError::ZeroDimension(self.display_size));
        }
        if dw > MAX_DIMENSION || dh > MAX_DIMENSION {
            return Err(UpscaleError::DimensionExceedsMax {
                size: self.display_size,
                max: MAX_DIMENSION,
            });
        }
        let render_size = match self.preset {
            QualityPreset::Custom { render_size } => render_size,
            preset => {
                let div = preset.ratio_hint().unwrap_or(1.0);
                let rw = (round(dw as f32 / div) as u32).clamp(1, dw);
                let rh = (round(dh as f32 / div) as u32).clamp(1, dh);
                [rw, rh]
            }
        };
        let [rw, rh] = render_size;
        if rw == 0 || rh == 0 {
            return Err(UpscaleError::ZeroDimension(render_size));
        }
        if rw > MAX_DIMENSION || rh > MAX_DIMENSION {
            return Err(UpscaleError::DimensionExceedsMax {
                size: render_size,
                max: MAX_DIMENSION,
            });
        }
        if rw > dw || rh > dh {
            return Err(UpscaleError::RenderExceedsDisplay {
                render: render_size,
                display: self.display_size,
            });
        }
        let ratio_x = dw as f32 / rw as f32;
        let ratio_y = dh as f32 / rh as f32;
        let ratio = if ratio_x >= ratio_y { ratio_x } else { ratio_y };
        let mip_lod_bias = if render_size == self.display_size {
            0.0
        } else {
            (-log2(ratio) - 1.0).clamp(-4.0, 0.0)
        };
        let grad_scale = powf(2.0, mip_lod_bias);
        let phase_count = (ceil(8.0 * ratio * ratio) as u32).clamp(8, 64);
        Ok(ResolvedScale {
            render_size,
            display_size: self.display_size,
            ratio,
            mip_lod_bias,
            grad_scale,
            phase_count,
            pre_exposure: self.pre_exposure,
        })
    }
}

/// Validated render/display scale metrics for one temporal upscaling frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedScale {
    pub render_size: [u32; 2],
    pub display_size: [u32; 2],
    pub ratio: f32,
    pub mip_lod_bias: f32,
    /// `2^mip_lod_bias`, for shaders using `textureSampleGrad`.
    pub grad_scale: f32,
    pub phase_count: u32,
    pub pre_exposure: f32,
}

/// Reason why temporal history was reset on a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryDecision {
    Accumulate,
    ResetFirstFrame,
    ResetResize,
    ResetCameraCut,
    ResetExplicit,
}

impl HistoryDecision {
    pub const fn should_reset(self) -> bool {
        !matches!(self, Self::Accumulate)
    }
}

/// Tracks temporal history validity across frames without inferring camera cuts
/// from optional previous-camera absence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryTracker {
    last_render_size: Option<[u32; 2]>,
    last_display_size: Option<[u32; 2]>,
    frame_index: u32,
}

impl HistoryTracker {
    pub const fn new() -> Self {
        Self {
            last_render_size: None,
            last_display_size: None,
            frame_index: 0,
        }
    }

    pub const fn frame_index(&self) -> u32 {
        self.frame_index
    }

    /// Evaluates whether the current frame must reset history and advances the
    /// monotonic jitter frame counter.
    pub fn next_frame(
        &mut self,
        render_size: [u32; 2],
        display_size: [u32; 2],
        camera_cut: bool,
        explicit_reset: bool,
    ) -> (u32, HistoryDecision) {
        let decision = match (self.last_render_size, self.last_display_size) {
            (None, _) | (_, None) => HistoryDecision::ResetFirstFrame,
            (Some(prev_r), Some(prev_d)) if prev_r != render_size || prev_d != display_size => {
                HistoryDecision::ResetResize
            }
            _ if camera_cut => HistoryDecision::ResetCameraCut,
            _ if explicit_reset => HistoryDecision::ResetExplicit,
            _ => HistoryDecision::Accumulate,
        };
        self.last_render_size = Some(render_size);
        self.last_display_size = Some(display_size);
        let index = self.frame_index;
        self.frame_index = self.frame_index.wrapping_add(1);
        (index, decision)
    }
}

/// Canonical pass ordering for a temporally upscaled 3D frame (LLP 1183.028).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderGraphStage {
    /// Shadow cascades rendered with the unjittered camera.
    ShadowCascadesUnjittered,
    /// Opaque 3D geometry, reverse-Z depth, motion vectors, and reactive mask at `render_size` (jittered).
    OpaqueGeometryAndMotionAtRenderSize,
    /// Depth-reading post passes (`AO`, `Outline`) at `render_size`.
    DepthPostAtRenderSize,
    /// Temporal upscaler (`Rgba16Float` -> `Rgba16Float`) from `render_size` to `display_size`.
    TemporalUpscaleToDisplaySize,
    /// Linear HDR post passes (`Bloom`, `Grade`, `ToneMap`, `Vignette`) at `display_size`.
    HdrPostAndToneMapAtDisplaySize,
    /// Single linear-to-sRGB conversion (`post_linear_to_srgb`) at `display_size`.
    LinearToSrgbAtDisplaySize,
    /// Native platform or Contract HUD composited at native `display_size`.
    HudAtDisplaySize,
}

/// Fixed render-graph stage order enforced by LLP 1183.028.
pub const RENDER_GRAPH_ORDER: [RenderGraphStage; 7] = [
    RenderGraphStage::ShadowCascadesUnjittered,
    RenderGraphStage::OpaqueGeometryAndMotionAtRenderSize,
    RenderGraphStage::DepthPostAtRenderSize,
    RenderGraphStage::TemporalUpscaleToDisplaySize,
    RenderGraphStage::HdrPostAndToneMapAtDisplaySize,
    RenderGraphStage::LinearToSrgbAtDisplaySize,
    RenderGraphStage::HudAtDisplaySize,
];
