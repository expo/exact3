//! Finishes for solids. A finish leaves the mesh's pattern direction and
//! feature size in place. The colour multiplies the vertex colours in linear RGB.
use crate::{Material, Override};

impl Override {
    /// Resolve the same surface factors the renderer writes to the GPU.
    pub fn apply(self, mut m: Material) -> Material {
        m.base = self.base.unwrap_or(m.base);
        m.metallic = self.metallic.unwrap_or(m.metallic);
        m.roughness = self.roughness.unwrap_or(m.roughness);
        m.emissive = self.emissive.unwrap_or(m.emissive);
        m.clearcoat = self.clearcoat.unwrap_or(m.clearcoat);
        m.translucency = self.translucency.unwrap_or(m.translucency);
        m.pattern_scale = self.pattern_scale.unwrap_or(m.pattern_scale);
        m.pattern_strength = self.pattern_strength.unwrap_or(m.pattern_strength);
        m
    }
}

const fn finish(tint: [f32; 3], roughness: f32, metal: f32, coat: f32, scatter: f32) -> Override {
    let [r, g, b] = tint;
    Override {
        base: Some([r, g, b, 1.]),
        metallic: Some(metal),
        roughness: Some(roughness),
        clearcoat: Some(coat),
        translucency: Some(scatter),
        emissive: None,
        pattern_scale: None,
        pattern_strength: None,
    }
}

/// Starting points for opaque, vertex-coloured solids. Assign to `Solid::over`
/// or use [`Override::apply`] on a shared material before registration.
/// Coat, pattern and translucency require the corresponding producer effects.
pub const FINISHES: &[(&str, Override)] = &[
    ("oak", finish([1., 0.94, 0.82], 0.48, 0., 0.10, 0.)),
    ("walnut", finish([0.44, 0.30, 0.27], 0.36, 0., 0.28, 0.)),
    ("teak", finish([0.82, 0.57, 0.34], 0.26, 0., 0.54, 0.)),
    ("ebony", finish([0.12, 0.14, 0.18], 0.29, 0., 0.41, 0.)),
    ("brass", finish([1., 0.89, 0.68], 0.22, 0.96, 0.14, 0.)),
    ("bronze", finish([0.64, 0.46, 0.35], 0.39, 0.88, 0.06, 0.)),
    ("verdigris", finish([0.09, 0.67, 0.88], 0.68, 0.14, 0., 0.)),
    ("enamel", finish([0.12, 0.44, 0.58], 0.24, 0.03, 0.63, 0.)),
    ("linen", finish([1., 0.96, 0.86], 0.91, 0., 0., 0.)),
    ("wool", finish([0.56, 0.65, 0.76], 0.83, 0., 0., 0.)),
    ("skin", finish([1., 0.96, 0.92], 0.58, 0., 0., 0.07)),
];

#[cfg(test)]
#[path = "finishes_tests.rs"]
mod tests;
