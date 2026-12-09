//! Depth-aware half-resolution volumetric tornado vortex post effect (LLP 1228.002 D2).
//!
//! Uses `filtered: false` on both depth-reading steps for Vulkan `Depth32Float` safety,
//! computes UV from interpolated vertex UV (never `exact_globals.viewport`), uses `min`
//! of the 2x2 reversed-Z depth taps at half-res so thin poles/wires never create sky halos,
//! and masks foreground occluders cleanly at full resolution in `vortex_composite`.

use exact_game_core::components;
use exact_game_derive::Data;
use exact_game_post::{Effect, EffectStep, EffectSteps, ParameterKind, Parameters, SnippetField};
use exact_game_render_core::Blend;

/// Depth-aware half-resolution volumetric tornado funnel, parent wall-cloud collar,
/// and sunlit ground dust skirt.
///
/// Packs into 8 `vec4f` parameter slots (`SLOTS = 8`). Set `haze_colour_enable[3] = 0.0`
/// to disable.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct VolumetricVortex {
    /// `(origin.xyz, base_radius_m)` — world base center on ground and funnel base radius (metres).
    pub origin_base_r: [f32; 4],
    /// `(top_radius_m, height_m, twist_rate, sway_amp_m)` — upper flare, funnel height, helical twist, S-curve sway.
    pub funnel_shape: [f32; 4],
    /// `(sun_dir.xyz, density)` — unit direction toward the sun and optical density multiplier.
    pub sun_dir_density: [f32; 4],
    /// `(sun_colour.rgb cd/m², silver_lining)` — warm sunlit rim radiance and HG forward-scatter gain.
    pub sun_colour_silver: [f32; 4],
    /// `(core_colour.rgb cd/m², dust_radius_m)` — dark brooding tornado core radiance and ground dust skirt radius.
    pub core_colour_dust_r: [f32; 4],
    /// `(dust_colour.rgb cd/m², dust_height_m)` — warm prairie dust skirt radiance and skirt altitude.
    pub dust_colour_dust_h: [f32; 4],
    /// `(wall_cloud_height_m, wall_cloud_radius_m, haze_density, tick_hz)` — parent supercell collar & in-volume haze.
    pub wall_cloud: [f32; 4],
    /// `(haze_colour.rgb cd/m², enabled)` — atmospheric distance haze matching `AerialPerspective` and enable switch (`> 0.5`).
    pub haze_colour_enable: [f32; 4],
}

impl Default for VolumetricVortex {
    fn default() -> Self {
        Self {
            origin_base_r: [0.0, 0.0, -210.0, 18.0],
            funnel_shape: [58.0, 195.0, 4.6, 12.0],
            sun_dir_density: [-0.82, 0.24, -0.52, 0.048],
            sun_colour_silver: [22_000.0, 14_500.0, 6_500.0, 1.85],
            core_colour_dust_r: [1_450.0, 1_320.0, 1_380.0, 64.0],
            dust_colour_dust_h: [7_200.0, 5_100.0, 3_100.0, 32.0],
            wall_cloud: [155.0, 185.0, 0.0022, 60.0],
            haze_colour_enable: [8_500.0, 6_600.0, 4_800.0, 1.0],
        }
    }
}

impl VolumetricVortex {
    /// Validates parameters fail-closed when enabled (`W1`, `P13`).
    pub fn validate(&self) -> Result<(), String> {
        let all = [
            self.origin_base_r,
            self.funnel_shape,
            self.sun_dir_density,
            self.sun_colour_silver,
            self.core_colour_dust_r,
            self.dust_colour_dust_h,
            self.wall_cloud,
            self.haze_colour_enable,
        ];
        if all.iter().flatten().any(|v| !v.is_finite()) {
            return Err("VolumetricVortex contains non-finite parameters".into());
        }
        if self.haze_colour_enable[3] > 0.0 {
            if self.origin_base_r[3] <= 0.0 {
                return Err("VolumetricVortex base_radius_m must be positive".into());
            }
            if self.funnel_shape[0] <= 0.0 || self.funnel_shape[1] <= 0.0 {
                return Err("VolumetricVortex top_radius_m and height_m must be positive".into());
            }
            if self.sun_dir_density[3] <= 0.0 {
                return Err("VolumetricVortex density must be positive when enabled".into());
            }
        }
        Ok(())
    }
}

components! { looks: [VolumetricVortex], }
pub use self::list as vortex_list;

const VORTEX_STEPS: EffectSteps = EffectSteps {
    vertex: "vortex_vertex",
    single: "vortex_single",
    steps: &[
        EffectStep {
            fragment: "vortex_raymarch",
            reads: [
                &["post.scene", "post.depth"],
                &["post.a", "post.depth"],
                &["post.b", "post.depth"],
            ],
            target: Some(("vortex.half", 1)),
            level: 1,
            filtered: false,
            blend: Blend::Opaque,
        },
        EffectStep {
            fragment: "vortex_composite",
            reads: [
                &["post.scene", "post.depth", "vortex.half"],
                &["post.a", "post.depth", "vortex.half"],
                &["post.b", "post.depth", "vortex.half"],
            ],
            target: None,
            level: 1,
            filtered: false,
            blend: Blend::Opaque,
        },
    ],
};

impl Effect for VolumetricVortex {
    const NAME: &'static str = "volumetric-vortex";
    const DEPTH: bool = true;
    const GLOBALS: bool = true;
    const TIME: bool = true;
    const STEPS: Option<&'static EffectSteps> = Some(&VORTEX_STEPS);
    const WGSL: &'static str = include_str!("vortex.wgsl");
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "origin_base_r",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "funnel_shape",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "sun_dir_density",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "sun_colour_silver",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "core_colour_dust_r",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "dust_colour_dust_h",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "wall_cloud",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "haze_colour_enable",
            blend: ParameterKind::Blend,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        self.validate()
            .expect("invalid VolumetricVortex parameters");
        out.vec4(self.origin_base_r);
        out.vec4(self.funnel_shape);
        out.vec4(self.sun_dir_density);
        out.vec4(self.sun_colour_silver);
        out.vec4(self.core_colour_dust_r);
        out.vec4(self.dust_colour_dust_h);
        out.vec4(self.wall_cloud);
        out.vec4(self.haze_colour_enable);
    }
}
