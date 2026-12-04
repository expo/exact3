use exact_game_core::components;
use exact_game_derive::Data;
use exact_game_post::{Effect, ParameterKind, Parameters, SnippetField};

/// Modern AgX filmic tone mapping for linear HDR views.
///
/// Compresses bright primaries toward white via an inset matrix and 6th-order
/// sigmoid before transforming back and converting display output into linear
/// RGB so the post chain's automatic exit sRGB encode produces accurate display
/// values without double-gamma washout.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct AgxToneMap {
    /// Exposure bias in EV stops (`0.0` = neutral).
    #[hint(-4.0..=4.0, step = 0.05, group = "agx")]
    pub exposure: f32,
    /// Filmic midtone contrast multiplier (`1.0` = base AgX curve).
    #[hint(0.5..=2.0, step = 0.05, group = "agx")]
    pub contrast: f32,
    /// Post-tonemap saturation multiplier (`1.0` = neutral).
    #[hint(0.0..=2.0, step = 0.05, group = "agx")]
    pub saturation: f32,
    /// Filmic punch power look (`0.0` = base AgX, `0.35` = punchy look).
    #[hint(0.0..=1.0, step = 0.05, group = "agx")]
    pub punch: f32,
}

impl Default for AgxToneMap {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            punch: 0.0,
        }
    }
}

impl AgxToneMap {
    /// Crisp, high-contrast filmic look preset.
    pub fn punchy() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.12,
            saturation: 1.18,
            punch: 0.35,
        }
    }

    /// Warm, slightly bright magic-hour look preset.
    pub fn golden_hour() -> Self {
        Self {
            exposure: 0.1,
            contrast: 1.08,
            saturation: 1.14,
            punch: 0.22,
        }
    }
}

mod agx_component {
    use super::*;
    components! { looks: [AgxToneMap], }
}
pub use agx_component::list as agx_list;

impl Effect for AgxToneMap {
    const NAME: &'static str = "agx-tone-map";
    const WGSL: &'static str = include_str!("agx.wgsl");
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
        SnippetField {
            name: "punch",
            blend: ParameterKind::Blend,
        },
    ];

    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.exposure);
        out.f32(self.contrast);
        out.f32(self.saturation);
        out.f32(self.punch);
    }
}

/// CPU reference implementation matching `agx.wgsl` (linear HDR -> linear display RGB).
/// Also returns display-encoded sRGB (`agx_eval_display`) for checking tone-mapped bytes.
#[cfg(test)]
pub(crate) fn agx_eval(rgb: [f32; 3], params: AgxToneMap) -> [f32; 3] {
    let srgb = agx_eval_display(rgb, params);
    srgb.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            exact_game_math::powf((c + 0.055) / 1.055, 2.4)
        }
    })
}

#[cfg(test)]
#[allow(clippy::manual_clamp)]
pub(crate) fn agx_eval_display(rgb: [f32; 3], params: AgxToneMap) -> [f32; 3] {
    const MIN_EV: f32 = -12.47393;
    const MAX_EV: f32 = 4.026069;
    // Column-major matrices stored as columns (f32 precision) to match WGSL `mat3x3f * vec3f`.
    const INSET_COLS: [[f32; 3]; 3] = [
        [0.84247905, 0.042328242, 0.042375654],
        [0.0784336, 0.87846863, 0.0784336],
        [0.079223745, 0.07916613, 0.879143],
    ];
    const OUTSET_COLS: [[f32; 3]; 3] = [
        [1.196879, -0.052896854, -0.052971635],
        [-0.09802088, 1.1519032, -0.09804345],
        [-0.09902974, -0.098961174, 1.1510737],
    ];

    fn mul_mat3(cols: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
        [
            cols[0][0] * v[0] + cols[1][0] * v[1] + cols[2][0] * v[2],
            cols[0][1] * v[0] + cols[1][1] * v[1] + cols[2][1] * v[2],
            cols[0][2] * v[0] + cols[1][2] * v[1] + cols[2][2] * v[2],
        ]
    }

    let clamp01 = |x: f32| x.max(0.0).min(1.0);
    let exp_scale = exact_game_math::powf(2.0, params.exposure.max(-12.0).min(12.0));
    let exposed = rgb.map(|c| {
        let clamped = if c >= 0.0 { c.min(60000.0) } else { 0.0 };
        clamped * exp_scale
    });
    let inset = mul_mat3(INSET_COLS, exposed).map(|v| v.max(1e-10));
    let norm = inset.map(|v| {
        let ev = exact_game_math::log2(v).max(MIN_EV).min(MAX_EV);
        (ev - MIN_EV) / (MAX_EV - MIN_EV)
    });
    let curved = norm.map(|t| {
        let t2 = t * t;
        let t4 = t2 * t2;
        15.5 * t4 * t2 - 40.14 * t4 * t + 31.96 * t4 - 6.868 * t2 * t + 0.4298 * t2 + 0.1191 * t
            - 0.00232
    });
    let outset = mul_mat3(OUTSET_COLS, curved).map(clamp01);

    let k = params.contrast.max(0.01);
    let contrasted = outset.map(|u| {
        if u <= 0.0 {
            0.0
        } else if u >= 1.0 {
            1.0
        } else if u < 0.5 {
            0.5 * exact_game_math::powf((2.0 * u).max(1e-6), k)
        } else {
            1.0 - 0.5 * exact_game_math::powf((2.0 * (1.0 - u)).max(1e-6), k)
        }
    });

    let power = 1.0 + params.punch.max(0.0) * 0.35;
    let punched = contrasted.map(|u| {
        if u <= 0.0 {
            0.0
        } else {
            exact_game_math::powf(u.max(1e-6), power)
        }
    });

    let luma = punched[0] * 0.2126 + punched[1] * 0.7152 + punched[2] * 0.0722;
    let sat = params.saturation.max(0.0);
    punched.map(|c| clamp01(luma + (c - luma) * sat))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agx_is_bounded_monotone_and_nan_free() {
        for preset in [
            AgxToneMap::default(),
            AgxToneMap::punchy(),
            AgxToneMap::golden_hour(),
        ] {
            for bad in [
                [0.0, 0.0, 0.0],
                [-1.0, -50.0, 0.0],
                [60000.0, 60000.0, 60000.0],
                [1e9, 0.0, 1e9],
                [f32::NAN, f32::INFINITY, f32::NEG_INFINITY],
            ] {
                let out = agx_eval(bad, preset);
                assert!(
                    out.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)),
                    "out of bounds for {bad:?}: {out:?}"
                );
            }

            let mut prev = [-1.0; 3];
            for step in 0..=200 {
                let g = if step == 0 {
                    0.0
                } else {
                    exact_game_math::powf(1.09, step as f32 - 80.0)
                };
                let out = agx_eval([g, g, g], preset);
                for ch in 0..3 {
                    assert!(
                        out[ch].is_finite() && (0.0..=1.0).contains(&out[ch]),
                        "grey step {step} g={g}: {out:?}"
                    );
                    assert!(
                        out[ch] >= prev[ch],
                        "grey non-monotone at step {step} g={g}: prev={prev:?}, out={out:?}"
                    );
                }
                prev = out;
            }
        }
    }

    #[test]
    fn agx_desaturates_high_intensity_primaries_toward_white() {
        for primary in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            let low = agx_eval_display(primary, AgxToneMap::default());
            let high = agx_eval_display(primary.map(|c| c * 500.0), AgxToneMap::default());
            let low_min = low.iter().copied().fold(f32::INFINITY, f32::min);
            let high_min = high.iter().copied().fold(f32::INFINITY, f32::min);
            let high_max = high.iter().copied().fold(0.0, f32::max);
            assert!(
                high_min > low_min + 0.4 && high_min > high_max * 0.85,
                "bright primary failed to desaturate toward white: low={low:?} high={high:?}"
            );
        }
    }

    #[test]
    fn seeded_double_gamma_and_unclamped_failures_are_refused() {
        let mid_grey = [0.18, 0.18, 0.18];
        let linear_out = agx_eval(mid_grey, AgxToneMap::default());
        let encoded_exit = |lin: f32| {
            if lin <= 0.0031308 {
                12.92 * lin
            } else {
                1.055 * exact_game_math::powf(lin, 1.0 / 2.4) - 0.055
            }
        };
        let display = agx_eval_display(mid_grey, AgxToneMap::default());
        let roundtrip = linear_out.map(encoded_exit);
        for ch in 0..3 {
            assert!(
                (roundtrip[ch] - display[ch]).abs() < 1e-5,
                "sRGB roundtrip mismatch: {roundtrip:?} vs {display:?}"
            );
        }
        // Seeded double-gamma: skipping agx_srgb_to_linear pushes display directly into exit encode.
        let double_gamma = display.map(encoded_exit);
        assert!(
            double_gamma[0] > display[0] + 0.18,
            "double-gamma seed did not wash out midgrey: clean={display:?} seeded={double_gamma:?}"
        );

        // Seeded un-clamped negative input produces NaN on log2 without clamping.
        let unclamped = exact_game_math::log2(-1.0);
        assert!(unclamped.is_nan());
        let clamped = agx_eval([-1.0, -5.0, 0.0], AgxToneMap::default());
        assert_eq!(clamped, [0.0, 0.0, 0.0]);
    }
}
