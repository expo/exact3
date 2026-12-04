//! The walk: the ground, the lane through the wood, the sun, and where the eye is
//! and what it looks at at each moment. The view and the generator read the same
//! functions, so the eye stands on the ground the trees grow from.

use exact_game_core::math::{sin_cos, sqrt};

/// Ticks a second.
pub const HZ: u32 = 60;

/// How long the walk lasts, in seconds.
pub const SHOT_SECONDS: f32 = 15.0;

/// The walk starts over after the shot and a second's rest in the crowns.
pub const LOOP_TICKS: u64 = (SHOT_SECONDS as u64 + 1) * HZ as u64;

/// A unit vector toward the sun: thirteen degrees up, ahead and to the right.
/// The shaders hold the same value (`common.wgsl`).
pub const SUN: [f32; 3] = [0.279_7, 0.225_0, -0.933_4];

/// Vertical field of view, radians.
pub const FOV_Y: f32 = 0.78;

/// The nearest distance drawn.
pub const NEAR: f32 = 0.06;

fn sin(x: f32) -> f32 {
    sin_cos(x).0
}

fn cos(x: f32) -> f32 {
    sin_cos(x).1
}

/// The lane's centre line across the wood, at depth `z`.
pub fn lane_x(z: f32) -> f32 {
    1.4 * sin(0.05 * z) + 0.6 * sin(0.13 * z + 1.3)
}

/// How much a point is on the lane: one on its centre line, nothing two metres off.
pub fn lane(x: f32, z: f32) -> f32 {
    let d = (x - lane_x(z)) / 1.35;
    let k = 1.0 - d * d;
    if k <= 0.0 {
        0.0
    } else {
        k * k
    }
}

/// The ground's height: long swells, a shallow dip where feet have worn the lane,
/// and the land rising gently away from it.
pub fn ground(x: f32, z: f32) -> f32 {
    let swell = 0.55 * sin(0.061 * x + 0.3) * cos(0.047 * z - 0.4)
        + 0.32 * sin(0.13 * z + 0.11 * x + 1.7)
        + 0.14 * sin(0.29 * x - 0.23 * z + 0.6)
        + 0.06 * sin(0.71 * x + 0.53 * z);
    let off = x - lane_x(z);
    let banks = 0.012 * off * off / (1.0 + 0.004 * off * off);
    swell + banks - 0.09 * lane(x, z)
}

/// Seconds into the walk at a tick.
pub fn seconds(tick: u64) -> f32 {
    tick as f32 / HZ as f32
}

/// Eased progress: starts already walking and settles at the end.
fn progress(t: f32) -> f32 {
    let u = (t / SHOT_SECONDS).max(0.0).min(1.0);
    0.82 * u + 0.18 * (u * u * (3.0 - 2.0 * u))
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let u = ((x - a) / (b - a)).max(0.0).min(1.0);
    u * u * (3.0 - 2.0 * u)
}

/// Where the eye is at `t` seconds: low among the saplings at first, standing as
/// it walks the lane, a little bob in its step.
pub fn eye(t: f32) -> [f32; 3] {
    let u = (t / SHOT_SECONDS).max(0.0).min(1.0);
    let z = 8.5 - 15.5 * progress(t);
    let x = lane_x(z) - 0.25 + 0.06 * sin(t * 0.7);
    let stand = smooth(0.05, 0.6, u);
    let step = sin(t * 2.0 * core::f32::consts::PI * 0.92);
    let y = ground(x, z) + 0.78 + 0.92 * stand + 0.02 * step * step * stand;
    [x + 0.012 * step * stand, y, z]
}

/// What the eye looks at at `t` seconds: through the saplings toward the sun,
/// then down the lane, and at the end up into the lit crowns.
pub fn target(t: f32) -> [f32; 3] {
    let e = eye(t);
    let u = (t / SHOT_SECONDS).max(0.0).min(1.0);
    let ahead = 30.0;
    let z = e[2] - ahead;
    let x = lane_x(z) * 0.5 + e[0] * 0.5 + 3.4 + 1.8 * u + 0.4 * sin(t * 0.37);
    let lift = 3.6 + 1.2 * smooth(0.0, 0.5, u) + 6.5 * smooth(0.55, 1.0, u) + 0.15 * sin(t * 0.53);
    [x, e[1] + lift, z]
}

/// The unit vector from the eye toward what it looks at.
pub fn forward(t: f32) -> [f32; 3] {
    let (e, g) = (eye(t), target(t));
    let d = [g[0] - e[0], g[1] - e[1], g[2] - e[2]];
    let l = sqrt(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).max(1e-6);
    [d[0] / l, d[1] / l, d[2] / l]
}
