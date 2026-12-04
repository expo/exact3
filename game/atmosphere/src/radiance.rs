use exact_game_core::components;
use exact_game_derive::Data;
use exact_game_post::{Effect, EffectStep, EffectSteps, ParameterKind, Parameters, SnippetField};
use exact_game_render_core::Blend;

/// Real-time, compute-free screen-space Radiance Cascades global illumination
/// over a 4-level `Rgba16Float` `EffectSteps` hierarchy.
///
/// Transfers colored bounce light from bright emissive emitters and sunlit
/// surfaces onto adjacent geometry while respecting 3D depth occlusion and
/// preserving emissive highlights via soft compression and self-attenuation.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct RadianceCascades {
    /// Indirect bounce multiplier (`0.0` disables GI, `1.0` = default).
    #[hint(0.0..=3.0, step = 0.05, group = "radiance")]
    pub intensity: f32,
    /// Maximum screen-space gather radius in pixels.
    #[hint(16.0..=512.0, step = 8.0, group = "radiance")]
    pub radius_px: f32,
    /// Multiplier applied to bright HDR/emissive surfaces above unit radiance.
    #[hint(0.1..=4.0, step = 0.05, group = "radiance")]
    pub emissive_boost: f32,
    /// Ambient sky bounce contribution along open rays.
    #[hint(0.0..=2.0, step = 0.05, group = "radiance")]
    pub sky_bounce: f32,
    /// Distance falloff exponent (`1.0` = smooth inverse-distance).
    #[hint(0.2..=4.0, step = 0.1, group = "radiance")]
    pub falloff: f32,
}

impl Default for RadianceCascades {
    fn default() -> Self {
        Self {
            intensity: 1.0,
            radius_px: 220.0,
            emissive_boost: 1.4,
            sky_bounce: 0.35,
            falloff: 1.15,
        }
    }
}

impl RadianceCascades {
    /// Gentle, natural fill bounce for bright outdoor scenes.
    pub fn subtle() -> Self {
        Self {
            intensity: 0.65,
            radius_px: 180.0,
            emissive_boost: 1.1,
            sky_bounce: 0.4,
            falloff: 1.25,
        }
    }

    /// Rich lantern-lit bounce preset for dusk and night scenes.
    pub fn vivid() -> Self {
        Self {
            intensity: 1.35,
            radius_px: 260.0,
            emissive_boost: 1.65,
            sky_bounce: 0.25,
            falloff: 1.0,
        }
    }
}

mod radiance_component {
    use super::*;
    components! { looks: [RadianceCascades], }
}
pub use radiance_component::list as radiance_cascades_list;

const CASCADE_STEPS: [EffectStep; 4] = [
    EffectStep {
        fragment: "rc_cascade_2",
        reads: [
            &["post.scene", "post.depth"],
            &["post.a", "post.depth"],
            &["post.b", "post.depth"],
        ],
        target: Some(("rc.a", 1)),
        level: 4,
        filtered: false,
        blend: Blend::Opaque,
    },
    EffectStep {
        fragment: "rc_cascade_1",
        reads: [
            &["post.scene", "post.depth", "rc.a"],
            &["post.a", "post.depth", "rc.a"],
            &["post.b", "post.depth", "rc.a"],
        ],
        target: Some(("rc.b", 1)),
        level: 4,
        filtered: false,
        blend: Blend::Opaque,
    },
    EffectStep {
        fragment: "rc_cascade_0",
        reads: [
            &["post.scene", "post.depth", "rc.b"],
            &["post.a", "post.depth", "rc.b"],
            &["post.b", "post.depth", "rc.b"],
        ],
        target: Some(("rc.a", 1)),
        level: 4,
        filtered: false,
        blend: Blend::Opaque,
    },
    EffectStep {
        fragment: "rc_compose",
        reads: [
            &["post.scene", "post.depth", "rc.a"],
            &["post.a", "post.depth", "rc.a"],
            &["post.b", "post.depth", "rc.a"],
        ],
        target: None,
        level: 4,
        filtered: false,
        blend: Blend::Opaque,
    },
];

impl Effect for RadianceCascades {
    const NAME: &'static str = "radiance-cascades";
    const DEPTH: bool = true;
    const GLOBALS: bool = true;
    const STEPS: Option<&'static EffectSteps> = Some(&EffectSteps {
        vertex: "rc_vertex",
        single: "rc_single",
        steps: &CASCADE_STEPS,
    });
    const WGSL: &'static str = include_str!("radiance.wgsl");
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "intensity",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "radius_px",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "emissive_boost",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "sky_bounce",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "falloff",
            blend: ParameterKind::Blend,
        },
    ];

    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.intensity);
        out.f32(self.radius_px);
        out.f32(self.emissive_boost);
        out.f32(self.sky_bounce);
        out.f32(self.falloff);
    }
}
