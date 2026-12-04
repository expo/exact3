//! View size, density, and safe-area geometry (LLP 1183.014 N7).
//!
//! The surface holder's pixel extent is the authority. `points` is chosen so that
//! `(points[i] * scale).round() as u32 == pixels[i]` holds across every surface
//! dimension up to 8,192 at Android phone densities, preventing extent mismatches
//! that would cause the Vulkan executor to skip presents.

/// Safe-area insets in physical pixels `[left, top, right, bottom]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewInsets {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl ViewInsets {
    /// Component-wise union of system bar insets and display cutout insets (N7).
    pub const fn union(a: Self, b: Self) -> Self {
        Self {
            left: if a.left > b.left { a.left } else { b.left },
            top: if a.top > b.top { a.top } else { b.top },
            right: if a.right > b.right { a.right } else { b.right },
            bottom: if a.bottom > b.bottom {
                a.bottom
            } else {
                b.bottom
            },
        }
    }

    pub const fn from_array(px: [u32; 4]) -> Self {
        Self {
            left: px[0],
            top: px[1],
            right: px[2],
            bottom: px[3],
        }
    }

    pub const fn to_array(self) -> [u32; 4] {
        [self.left, self.top, self.right, self.bottom]
    }
}

/// Raw platform facts forwarded unchanged from `GameActivity`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawViewFacts {
    pub width_px: u32,
    pub height_px: u32,
    pub density: f32,
    pub safe_insets_px: ViewInsets,
}

/// Exact host-neutral view geometry derived in Rust from [`RawViewFacts`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputedViewFacts {
    pub pixels: [u32; 2],
    pub points: [f32; 2],
    pub scale: f32,
    /// Safe-area insets in points `[top, right, bottom, left]` (matching `ViewFacts::safe`).
    pub safe_points_trbl: [f32; 4],
}

/// Choose `points` so that `(points * scale).round() as u32 == px` exactly.
pub fn exact_points_for_pixels(px: u32, scale: f32) -> f32 {
    let px_f = px as f32;
    let base = px_f / scale;
    let rounds_to = |pt: f32| -> u32 { (pt * scale).round().max(0.0) as u32 };
    if rounds_to(base) == px {
        return base;
    }
    let up = base.next_up();
    if rounds_to(up) == px {
        return up;
    }
    let down = base.next_down();
    if down >= 0.0 && rounds_to(down) == px {
        return down;
    }
    base
}

/// Compute exact [`ComputedViewFacts`] from platform pixel dimensions, density, and insets.
///
/// Non-positive or non-finite densities fall back to `1.0`.
pub fn compute_view_facts(raw: RawViewFacts) -> ComputedViewFacts {
    let scale = if raw.density.is_finite() && raw.density > 0.0 {
        raw.density
    } else {
        1.0
    };
    let points = [
        exact_points_for_pixels(raw.width_px, scale),
        exact_points_for_pixels(raw.height_px, scale),
    ];
    let safe_points_trbl = [
        raw.safe_insets_px.top as f32 / scale,
        raw.safe_insets_px.right as f32 / scale,
        raw.safe_insets_px.bottom as f32 / scale,
        raw.safe_insets_px.left as f32 / scale,
    ];
    ComputedViewFacts {
        pixels: [raw.width_px, raw.height_px],
        points,
        scale,
        safe_points_trbl,
    }
}
