//! Opt-in AgX filmic tone mapping with smooth highlight desaturation (LLP 1228.000 D2).
//!
//! Leaves `ToneMap` and `ToneCurve` byte-identical for games that do not opt in.
use super::*;

/// Filmic AgX tone mapping in linear Rec.709 / sRGB colour space.
///
/// Maps unbounded linear HDR radiance into display-referred linear `[0, 1]`
/// (for `Post`'s final sRGB encoding stage), smoothly desaturating intense
/// highlights toward white instead of clipping primary hues.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct AgX {
    /// Pre-transform exposure adjustment in EV stops.
    #[hint(-4.0..=4.0, step = 0.05, group = "agx")]
    pub exposure: f32,
    /// Post-sigmoid contrast power (`1.0` default, `1.15`–`1.35` punchy).
    #[hint(0.5..=2.0, step = 0.02, group = "agx")]
    pub contrast: f32,
    /// Post-sigmoid chroma saturation multiplier (`1.0` neutral, `1.1`–`1.3` punchy).
    #[hint(0.0..=2.0, step = 0.02, group = "agx")]
    pub saturation: f32,
}

impl Default for AgX {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
        }
    }
}

impl AgX {
    /// Slightly higher contrast and saturation look matching cinematic daylight grading.
    pub fn punchy() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.18,
            saturation: 1.18,
        }
    }

    /// CPU reference implementation matching the WGSL shader (linear in -> linear `[0, 1]` out).
    pub fn map_rgb(self, rgb: [f32; 3]) -> [f32; 3] {
        const INSET: [[f32; 3]; 3] = [
            [0.84247906, 0.0784336, 0.079223745],
            [0.042328242, 0.87846864, 0.07916613],
            [0.042375655, 0.0784336, 0.879143],
        ];
        const OUTSET: [[f32; 3]; 3] = [
            [1.196879, -0.09802088, -0.099029744],
            [-0.05289685, 1.1519031, -0.09896118],
            [-0.052971635, -0.09804345, 1.1510737],
        ];
        const MIN_EV: f32 = -12.47393;
        const MAX_EV: f32 = 4.026069;

        let scale = self.exposure.exp2();
        let exposed = rgb.map(|c| (c * scale).max(0.0));
        let mul3 = |m: [[f32; 3]; 3], v: [f32; 3]| -> [f32; 3] {
            [
                m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
                m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
                m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
            ]
        };
        let inset = mul3(INSET, exposed);
        let log_encoded = inset.map(|c| {
            let ev = c.max(1e-10).log2().clamp(MIN_EV, MAX_EV);
            (ev - MIN_EV) / (MAX_EV - MIN_EV)
        });
        let sigmoid = log_encoded.map(|x| {
            let x2 = x * x;
            let x4 = x2 * x2;
            15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x
                - 0.00232
        });
        let outset = mul3(OUTSET, sigmoid).map(|c| c.clamp(0.0, 1.0));
        let power = self.contrast.max(0.01);
        let contrasted = outset.map(|c| c.powf(power));
        let luma = 0.2126 * contrasted[0] + 0.7152 * contrasted[1] + 0.0722 * contrasted[2];
        let sat = self.saturation.max(0.0);
        let graded = contrasted.map(|c| (luma + (c - luma) * sat).clamp(0.0, 1.0));
        graded.map(|c| c.powf(2.2))
    }
}

components! { looks: [AgX], }
pub use self::list as agx_list;

const AGX_WGSL: &str = r#"
fn agx_contrast(x: vec3f) -> vec3f {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2
        - 40.14 * x4 * x
        + 31.96 * x4
        - 6.868 * x2 * x
        + 0.4298 * x2
        + 0.1191 * x
        - 0.00232;
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let inset = mat3x3f(
        vec3f(0.84247906, 0.042328242, 0.042375655),
        vec3f(0.0784336, 0.87846864, 0.0784336),
        vec3f(0.079223745, 0.07916613, 0.879143),
    );
    let outset = mat3x3f(
        vec3f(1.196879, -0.05289685, -0.052971635),
        vec3f(-0.09802088, 1.1519031, -0.09804345),
        vec3f(-0.099029744, -0.09896118, 1.1510737),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    let exposed = max(colour.rgb * exp2(p[0].x), vec3f(0.0));
    var v = max(inset * exposed, vec3f(1e-10));
    v = clamp((log2(v) - vec3f(min_ev)) / (max_ev - min_ev), vec3f(0.0), vec3f(1.0));
    v = agx_contrast(v);
    v = clamp(outset * v, vec3f(0.0), vec3f(1.0));
    let contrasted = pow(max(v, vec3f(0.0)), vec3f(max(p[1].x, 0.01)));
    let luma = dot(contrasted, vec3f(0.2126, 0.7152, 0.0722));
    let graded = clamp(mix(vec3f(luma), contrasted, max(p[2].x, 0.0)), vec3f(0.0), vec3f(1.0));
    return vec4f(pow(graded, vec3f(2.2)), colour.a);
}
"#;

impl Effect for AgX {
    const NAME: &'static str = "agx";
    const WGSL: &'static str = AGX_WGSL;
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "exposure",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "contrast",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "saturation",
            blend: ParameterKind::Blend,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.exposure);
        out.f32(self.contrast);
        out.f32(self.saturation);
    }
}
