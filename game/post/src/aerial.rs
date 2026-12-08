//! Opt-in depth-aware aerial perspective, Mie haze, and guarded sun shafts (LLP 1228.000 D3).
use super::*;

/// Depth-aware exponential height fog, azimuthally matched horizon haze,
/// Henyey-Greenstein directional Mie sun scattering, and guarded crepuscular sun shafts.
///
/// Works in linear HDR radiance (cd/m²). Set `density = 0.0` and `shaft_strength = 0.0`
/// for a bit-preserving pass-through.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct AerialPerspective {
    /// `(sun_dir.xyz, mie_g)` — unit direction toward the sun and Henyey-Greenstein asymmetry `(-0.95..0.95)`.
    pub sun_dir_mie_g: [f32; 4],
    /// `(sun_colour.rgb cd/m², mie_strength)` — directional solar in-scattering radiance and gain.
    pub sun_colour_strength: [f32; 4],
    /// `(sunward_haze.rgb cd/m², density)` — sunlit-hemisphere ambient haze and optical density `(1/m)`.
    pub haze_colour_density: [f32; 4],
    /// `(anti_sun_haze.rgb cd/m², height_falloff)` — storm-side haze and vertical density decay `(1/m)`.
    pub shadow_haze_falloff: [f32; 4],
    /// `(base_height, start_distance, max_opacity, horizon_blend)` — fog floor, near offset, opacity cap, and azimuthal blend `[0, 1]`.
    pub height_range: [f32; 4],
    /// `(shaft_strength, shaft_density, shaft_decay, shaft_max_radius)` — crepuscular god-ray parameters.
    pub shafts: [f32; 4],
    /// Depth-gated shaft march taps (`0..=24`; `0` disables the shaft loop).
    pub shaft_samples: u32,
}

impl Default for AerialPerspective {
    fn default() -> Self {
        Self {
            sun_dir_mie_g: [-0.8, 0.25, -0.55, 0.72],
            sun_colour_strength: [0.0, 0.0, 0.0, 0.0],
            haze_colour_density: [0.0, 0.0, 0.0, 0.0],
            shadow_haze_falloff: [0.0, 0.0, 0.0, 0.05],
            height_range: [0.0, 12.0, 0.92, 1.0],
            shafts: [0.0, 0.85, 0.92, 0.45],
            shaft_samples: 0,
        }
    }
}

components! { looks: [AerialPerspective], }
pub use self::list as aerial_list;

impl Effect for AerialPerspective {
    const NAME: &'static str = "aerial-perspective";
    const DEPTH: bool = true;
    const GLOBALS: bool = true;
    const WGSL: &'static str = include_str!("aerial.wgsl");
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "sun_dir_mie_g",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "sun_colour_strength",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "haze_colour_density",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "shadow_haze_falloff",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "height_range",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "shafts",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "shaft_samples",
            blend: ParameterKind::Step,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        out.vec4(self.sun_dir_mie_g);
        out.vec4(self.sun_colour_strength);
        out.vec4(self.haze_colour_density);
        out.vec4(self.shadow_haze_falloff);
        out.vec4(self.height_range);
        out.vec4(self.shafts);
        out.step(self.shaft_samples);
    }
}
