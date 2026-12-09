//! High-quality directional shadow filtering helpers, W1 seeded faults, and
//! single-source WGSL snippet (`LLP 1232.000 D5`, `P11`).

use crate::{ShadowQuality, Shadows};
use exact_game_core::math::Vec3;
use exact_game_core::Camera;

/// Default Vogel-disk filter radius in shadow-map texels for [`ShadowQuality::High`].
pub const DEFAULT_HIGH_FILTER_RADIUS: f32 = 2.5;
/// Minimum allowed Vogel-disk filter radius in texels (`P13`).
pub const MIN_FILTER_RADIUS: f32 = 0.5;
/// Maximum allowed Vogel-disk filter radius in texels (`P13`).
pub const MAX_FILTER_RADIUS: f32 = 6.0;
/// Cascade cross-fade band width as a fraction of cascade half-extent (`10%`).
pub const HIGH_CASCADE_BLEND_FRAC: f32 = 0.10;

/// Seeded W1 faults for `ShadowQuality::High` verification (`LLP 1232.000 D5`).
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowQualityFault {
    /// Disables IGN per-pixel Vogel-disk rotation so all pixels share the same unrotated tap pattern.
    SkipVogelRotation,
    /// Disables receiver-plane depth bias (`dz_duv = vec2f(0.0)`) on High-quality PCF taps.
    SkipReceiverPlaneBias,
    /// Disables 10% cascade cross-fading and outer final-cascade edge fadeout.
    SkipCascadeBlend,
}

/// Exact cascade guard padding in texels (`LLP 1232.000 D5`):
/// - `Standard`: `5.0` (2.0 margin + 2.5 lean + 0.5 snap, byte-identical to existing pins).
/// - `High`: `filter_radius + 3.25` (`(filter_radius + 1.5)` margin + `1.25` max High lean + `0.5` snap).
#[inline]
pub fn cascade_room(shadows: &Shadows) -> f32 {
    match shadows.quality {
        ShadowQuality::Standard => 5.0,
        ShadowQuality::High => shadows.filter_radius + 3.25,
    }
}

/// Single-source WGSL implementation of `ShadowQuality::High` UV-space RPDB,
/// 12-tap IGN-rotated Vogel-disk PCF, and 10% cascade cross-fade + outer fadeout.
pub const SHADOW_HIGH_CORE_WGSL: &str = crate::text::shader!("shadow_high_core.wgsl");

/// Applies a debug-only `ShadowQualityFault` mutation to `SHADOW_HIGH_CORE_WGSL`.
#[cfg(all(debug_assertions, not(exact_baked_shaders)))]
pub(crate) fn apply_high_shadow_fault(
    mut text: String,
    fault: Option<ShadowQualityFault>,
) -> String {
    match fault {
        None => text,
        Some(ShadowQualityFault::SkipVogelRotation) => {
            let from = "let angle = (base_ign + temporal) * 6.2831853;";
            assert!(text.contains(from), "SkipVogelRotation anchor missing");
            text = text.replace(from, "let angle = 0.0;");
            text
        }
        Some(ShadowQualityFault::SkipReceiverPlaneBias) => {
            let from = "let dz_duv = lit_rpdb_dz_duv(m, dw_dx, dw_dy);";
            assert!(text.contains(from), "SkipReceiverPlaneBias anchor missing");
            text = text.replace(from, "let dz_duv = vec2f(0.0);");
            let from_n = "let dz_n = lit_rpdb_dz_duv(m_next, dw_dx, dw_dy);";
            text = text.replace(from_n, "let dz_n = vec2f(0.0);");
            text
        }
        Some(ShadowQualityFault::SkipCascadeBlend) => {
            let from = "if (blend_uv > 1e-5 && edge > band_start) {";
            assert!(text.contains(from), "SkipCascadeBlend anchor missing");
            text = text.replace(from, "if (false && blend_uv > 1e-5 && edge > band_start) {");
            text
        }
    }
}

/// Deterministic CPU invariant check verifying that for any camera, cascade count, and
/// `filter_radius`, every slice corner shifted by the worst-case High normal lean (`1.25` texels)
/// and texel snap (`0.5` texels) stays strictly inside `[margin, 1.0 - margin]` when `room_override`
/// is `>= filter_radius + 3.25`, and fails when `room_override < filter_radius + 3.25`
/// (`ShortRoomAtMaxRadius`, `LLP 1232.000 D5` W1).
#[doc(hidden)]
pub fn check_cascade_room_invariant(
    camera: &Camera,
    aspect: f32,
    toward: Vec3,
    shadows: &Shadows,
    room_override: Option<f32>,
) -> Result<f32, f32> {
    let room = room_override.unwrap_or_else(|| cascade_room(shadows));
    let matrices =
        crate::cascade::fit_with_room(camera, aspect, toward, shadows, (true, true, true), room)
            .expect("valid camera for cascade fit");
    let size = shadows.size as f32;
    let margin = (shadows.filter_radius + 1.5) / size;
    let max_lean_texels = 1.25f32;
    let max_snap_texels = 0.5f32;
    let mut worst_slack = f32::INFINITY;

    let m = &matrices[0];
    let texel_world = 2.0 / (Vec3::new(m[0], m[1], m[2]).length() * size);
    let ends = crate::cascade::splits(camera, shadows);
    let radius_sphere = match camera.lens {
        exact_game_core::Lens::Perspective { fov_y, shift, .. } => {
            let y = exact_game_core::math::tan(fov_y * 0.5);
            let x = y * aspect;
            let span = [
                (-1.0 - shift.x) * x,
                (1.0 - shift.x) * x,
                (-1.0 - shift.y) * y,
                (1.0 - shift.y) * y,
            ];
            let corners: Vec<Vec3> = [ends[0], ends[1]]
                .into_iter()
                .flat_map(|d| {
                    [0, 1].into_iter().flat_map(move |a| {
                        [2, 3]
                            .into_iter()
                            .map(move |b| Vec3::new(span[a] * d, span[b] * d, -d))
                    })
                })
                .collect();
            let centre = corners.iter().copied().fold(Vec3::ZERO, |s, c| s + c) * 0.125;
            corners
                .iter()
                .fold(0.0f32, |r, c| r.max((*c - centre).length()))
        }
        exact_game_core::Lens::Orthographic { height, shift, .. } => {
            let (x, y) = (height * 0.5 * aspect, height * 0.5);
            let span = [
                (-1.0 - shift.x) * x,
                (1.0 - shift.x) * x,
                (-1.0 - shift.y) * y,
                (1.0 - shift.y) * y,
            ];
            let corners: Vec<Vec3> = [ends[0], ends[1]]
                .into_iter()
                .flat_map(|d| {
                    [0, 1].into_iter().flat_map(move |a| {
                        [2, 3]
                            .into_iter()
                            .map(move |b| Vec3::new(span[a], span[b], -d))
                    })
                })
                .collect();
            let centre = corners.iter().copied().fold(Vec3::ZERO, |s, c| s + c) * 0.125;
            corners
                .iter()
                .fold(0.0f32, |r, c| r.max((*c - centre).length()))
        }
        _ => 0.0,
    };
    let box_half = texel_world * size * 0.5;
    let worst_uv_offset =
        (radius_sphere + (max_lean_texels + max_snap_texels) * texel_world) / (2.0 * box_half);
    let slack = (0.5 - margin) - worst_uv_offset;
    worst_slack = worst_slack.min(slack);
    if worst_slack >= -1e-6 {
        Ok(worst_slack)
    } else {
        Err(worst_slack)
    }
}
