//! Screen-space expanding radial shockwave refraction `Effect` (LLP 1208.007 §3).

use crate::blast::{clamp_f32, DestructionState};
use exact_game_core::Data;
use exact_game_math::exp;
use exact_game_post::{Effect, ParameterKind, Parameters, SnippetField};

/// Duration in seconds over which a shockwave ring expands and fades to exact identity.
pub const SHOCKWAVE_DURATION_SECS: f32 = 0.45;

/// Single-pass `exact_game_post::Effect` packing up to 2 simultaneous active shockwaves
/// into the post effect `vec4f` parameter slots:
/// - `wave{0,1}_geom = [center_world.x, center_world.y, center_world.z, radius_m]`
/// - `wave{0,1}_params = [strength, ring_width, chromatic, age_fade]`
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
#[data(name = "exact.destruction.shockwave_distort")]
pub struct ShockwaveDistort {
    pub wave0_geom: [f32; 4],
    pub wave0_params: [f32; 4],
    pub wave1_geom: [f32; 4],
    pub wave1_params: [f32; 4],
}

impl ShockwaveDistort {
    /// Packs up to 2 most recent live shockwaves from saved [`DestructionState`] assuming 60 Hz ticks.
    pub fn from_blasts(state: &DestructionState, tick: u64, phase: f32) -> Self {
        Self::from_blasts_hz(state, tick, phase, 60.0)
    }

    /// Packs up to 2 most recent live shockwaves from saved [`DestructionState`] at `tick_hz`.
    pub fn from_blasts_hz(state: &DestructionState, tick: u64, phase: f32, tick_hz: f32) -> Self {
        let hz = tick_hz.max(1.0);
        let p = clamp_f32(phase, 0.0, 1.0);
        let mut out = Self::default();
        let mut slot = 0usize;

        for blast in state.active_blasts.iter().rev() {
            if slot >= 2 {
                break;
            }
            let elapsed_ticks = (tick as i64 - blast.start_tick as i64) as f32 + p;
            if elapsed_ticks < 0.0 {
                continue;
            }
            let age_s = elapsed_ticks / hz;
            if age_s >= SHOCKWAVE_DURATION_SECS {
                continue;
            }
            let u = clamp_f32(age_s / SHOCKWAVE_DURATION_SECS, 0.0, 1.0);
            let age_fade = (1.0 - u) * (1.0 - u);
            let expand = 1.0 - exp(-age_s * 7.0);
            let radius_m = blast.radius.max(0.25) * (0.18 + 1.45 * expand);
            // A refraction ring of about a hundredth of the screen reads as a pressure
            // front; more reads as a lens fault. A split that small keeps the HDR
            // fireball behind it from breaking into rainbow bands.
            let strength = clamp_f32(0.008 + blast.power * 0.00008, 0.006, 0.02);
            let ring_width = 0.06;
            let chromatic = 0.06;

            let geom = [blast.origin.x, blast.origin.y, blast.origin.z, radius_m];
            let params = [strength, ring_width, chromatic, age_fade];
            if slot == 0 {
                out.wave0_geom = geom;
                out.wave0_params = params;
            } else {
                out.wave1_geom = geom;
                out.wave1_params = params;
            }
            slot += 1;
        }
        out
    }

    /// True if at least one packed shockwave has nonzero distortion amplitude.
    #[inline]
    pub fn is_active(&self) -> bool {
        (self.wave0_params[0] * self.wave0_params[3] > 1e-4 && self.wave0_geom[3] > 1e-4)
            || (self.wave1_params[0] * self.wave1_params[3] > 1e-4 && self.wave1_geom[3] > 1e-4)
    }
}

impl Effect for ShockwaveDistort {
    const NAME: &'static str = "shockwave-distort";
    const DEPTH: bool = false;
    const GLOBALS: bool = true;
    const WGSL: &'static str = include_str!("shockwave.wgsl");
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "wave0_geom",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "wave0_params",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "wave1_geom",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "wave1_params",
            blend: ParameterKind::Blend,
        },
    ];

    fn parameters(&self, out: &mut Parameters) {
        out.vec4(self.wave0_geom);
        out.vec4(self.wave0_params);
        out.vec4(self.wave1_geom);
        out.vec4(self.wave1_params);
    }
}
