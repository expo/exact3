//! The slice law's fixtures: at each inner boundary of three views, a light whose depth
//! range ends on the boundary, and a wall `2ε` inside that end.
#![allow(dead_code)]
use exact_game_core::math::{powf, Vec3};
/// Perspective with a tiny and a large near plane, and orthographic.
pub const VIEWS: [(bool, f32); 3] = [(false, 0.00001), (false, 10.0), (true, 0.1)];
/// Which of a light's depth ends the wall stands inside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// The light is behind the wall; its range begins at the boundary.
    Near,
    /// The light is in front of the wall; its range ends just before the boundary.
    Far,
}
/// The depth of inner boundary `k` as the processor computes it.
pub fn boundary(ortho: bool, near: f32, k: usize) -> f32 {
    if ortho {
        -1000.0 + 2000.0 * k as f32 / 24.0
    } else {
        near * powf(1000.0f32.max(near * 2.0) / near, k as f32 / 24.0)
    }
}
/// The sum of a vector's components' magnitudes, at least its length.
pub fn size(v: Vec3) -> f32 {
    v.x.abs() + v.y.abs() + v.z.abs()
}
/// The slice law's tolerance, `2^-16 · (|eye|₁ + |light|₁ + R)`.
pub fn tolerance(eye: Vec3, light: Vec3, range: f32) -> f32 {
    (size(eye) + size(light) + range) / 65536.0
}
/// A light on the axis of an eye at the origin: its depth, its range, and the wall's
/// depth `2ε` inside the chosen end.
pub fn light(ortho: bool, near: f32, k: usize, end: End) -> (f32, f32, f32) {
    let b = boundary(ortho, near, k);
    let r = if ortho { 1.0 } else { b * 0.5 };
    // The light's depth, moved by units in the last place until the processor's own
    // `depth ± range` keeps the slice across the boundary out of its list.
    let mut c = match end {
        End::Near => b + r,
        End::Far => b - r,
    };
    match end {
        End::Near => {
            while c - r < b {
                c = c.next_up();
            }
        }
        End::Far => {
            while c + r >= b {
                c = c.next_down();
            }
        }
    }
    let e = tolerance(Vec3::ZERO, Vec3::new(0.0, 0.0, -c), r);
    let wall = match end {
        End::Near => c - r + 2.0 * e,
        End::Far => c + r - 2.0 * e,
    };
    (c, r, wall)
}
