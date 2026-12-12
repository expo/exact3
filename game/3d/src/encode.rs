//! Material and lighting payload encoding and validation for [`crate::Solids`].

use crate::{AlphaMode, Environment, Fill, Material, Sun};
use exact_game_core::math::Vec3;

pub(crate) const PAYLOAD: usize = 128;

pub(crate) fn check_sun(sun: &Sun) {
    refuse_light(sun.direction, sun.colour, sun.illuminance, "Sun");
}

pub(crate) fn check_fill(fill: &Fill) {
    refuse_light(fill.direction, fill.colour, fill.illuminance, "Fill");
}

pub(crate) fn check_environment(env: &Environment) {
    let fog = env.fog;
    let values = [env.zenith, env.horizon, env.ground].concat();
    let values = values.into_iter().chain([env.sun_disc, env.ambient]);
    let values = values.chain([fog.density, fog.falloff]);
    assert!(
        values.into_iter().all(|v| v.is_finite() && v >= 0.0) && fog.base.is_finite(),
        "an `Environment` has a negative or unbounded colour, disc, ambient or fog: give \
         finite, non-negative ones"
    );
}

/// Refuses a parameter out of its range.
pub(crate) fn check(m: &Material, cutoff: f32) {
    let unit = |v: f32| (0.0..=1.0).contains(&v);
    assert!(
        m.base.into_iter().all(unit)
            && unit(m.metallic)
            && unit(m.roughness)
            && unit(m.clearcoat)
            && unit(cutoff)
            && unit(m.pattern_strength)
            && unit(m.translucency)
            && m.pattern_scale.is_finite()
            && m.pattern_scale > 0.0
            && m.emissive.iter().all(|e| e.is_finite() && *e >= 0.0),
        "a material's base, metallic, roughness, clearcoat, cut-out, pattern_strength or translucency is \
         outside 0..=1, pattern_scale is not positive, or its emission is negative or not \
         finite: give each in its range"
    );
}

/// Packs surface FX (3b), procedural pattern (4b), quantized scale (7b, 1/8 m),
/// strength (5b), and translucency (5b) into an exact 24-bit integer stored in `f32`.
/// When pattern and translucency are unused this equals `m.surface_fx as u32 as f32`.
pub(crate) fn pack_fx_and_pattern(m: &Material) -> f32 {
    let fx = (m.surface_fx as u32) & 7;
    let pat = (m.pattern as u32) & 15;
    let scale_q = if pat != 0 {
        (m.pattern_scale * 8.0 + 0.5).clamp(1.0, 127.0) as u32
    } else {
        0
    };
    let strength_q = if pat != 0 {
        (m.pattern_strength * 31.0 + 0.5).clamp(0.0, 31.0) as u32
    } else {
        0
    };
    let trans_q = (m.translucency * 31.0 + 0.5).clamp(0.0, 31.0) as u32;
    let bits = fx | (pat << 3) | (scale_q << 7) | (strength_q << 14) | (trans_q << 19);
    bits as f32
}

pub(crate) fn encode(m: &Material) -> [u8; PAYLOAD] {
    let cutoff = match m.alpha {
        AlphaMode::CutOut(cutoff) => cutoff,
        _ => 0.0,
    };
    let [r, g, b] = m.emissive;
    let mut slots = [0.0f32; PAYLOAD / 4];
    slots[..12].copy_from_slice(&[
        m.base[0],
        m.base[1],
        m.base[2],
        m.base[3],
        r,
        g,
        b,
        m.metallic,
        m.roughness,
        cutoff,
        !m.receives as u32 as f32,
        0.0,
    ]);
    slots[24..32].copy_from_slice(&[
        m.grid[0],
        m.grid[1],
        m.grid[2],
        m.clearcoat,
        m.sway,
        pack_fx_and_pattern(m),
        m.opacity - 1.0,
        m.rim,
    ]);
    bytes(&slots)
}

pub(crate) fn bytes(slots: &[f32; PAYLOAD / 4]) -> [u8; PAYLOAD] {
    let mut out = [0; PAYLOAD];
    for (at, float) in slots.iter().enumerate() {
        out[at * 4..at * 4 + 4].copy_from_slice(&float.to_le_bytes());
    }
    out
}

fn refuse_light(direction: Vec3, colour: [f32; 3], illuminance: f32, name: &str) {
    let finite = [direction.x, direction.y, direction.z, illuminance];
    assert!(
        finite.iter().chain(&colour).all(|v| v.is_finite())
            && direction.length_squared() > 0.0
            && illuminance >= 0.0
            && colour.iter().all(|c| *c >= 0.0),
        "a `{name}` has no direction, a negative or unbounded illuminance or colour: give a \
         direction and finite, non-negative light"
    );
}
