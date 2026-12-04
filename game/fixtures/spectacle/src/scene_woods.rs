//! Showstopper VI — Beechwood (LLP 1208.010): a walk down a lane through an old
//! beech wood in autumn at sunrise, the low sun breaking through the crowns in
//! shafts that the morning mist makes visible. The wood is the Beechwood
//! fixture's, grown in code when the renderer starts and drawn by its producer
//! under the sun's own cascades. The eye walks the lane until it is stopped; a
//! drag looks about from where it stands, and a tap or "Gust" sends a gust
//! through the crowns that tears a flurry of leaves loose.

use crate::camera::look_pose;
use exact_game_beechwood::grove::Woods;
use exact_game_beechwood::path;
use exact_game_core::math::{atan2, sin_cos, sqrt, Pose, Vec3};
use exact_game_core::*;

/// How far a drag turns the look and tilts it, radians a point, and how far
/// the tilt may go either way.
const TURN: f32 = 0.0045;
const TILT: f32 = 0.004;
const MAX_TILT: f32 = 1.1;

/// Seconds into the walk after `ticks` of walking: it lasts the shot, rests a
/// second in the crowns, and starts over.
pub fn walk_seconds(ticks: u32) -> f32 {
    path::seconds(u64::from(ticks) % path::LOOP_TICKS)
}

/// Where the eye stands after `ticks` of walking, and where it looks: the
/// walk's own heading turned by `look` (a yaw to the left and a tilt up).
pub fn eye_and_target(ticks: u32, look: [f32; 2]) -> (Vec3, Vec3) {
    let t = walk_seconds(ticks);
    let [ex, ey, ez] = path::eye(t);
    let [fx, fy, fz] = path::forward(t);
    let (sy, cy) = sin_cos(look[0]);
    let (x, z) = (fx * cy + fz * sy, fz * cy - fx * sy);
    let flat = sqrt(x * x + z * z).max(1e-6);
    let pitch = (atan2(fy, flat) + look[1]).max(-1.45).min(1.45);
    let (sp, cp) = sin_cos(pitch);
    let eye = Vec3::new(ex, ey, ez);
    let ahead = Vec3::new(x / flat * cp, sp, z / flat * cp);
    (eye, eye + ahead * 10.0)
}

/// The eye's pose after `ticks` of walking, turned by `look`.
pub fn pose(ticks: u32, look: [f32; 2]) -> Pose {
    let (eye, target) = eye_and_target(ticks, look);
    look_pose(eye, target)
}

/// The wood's lens: the walk was framed for it.
pub fn lens() -> Lens {
    Lens::perspective(path::FOV_Y, path::NEAR)
}

/// Turns the look by a drag of `(dx, dy)` points: the wood moves with the
/// finger, as if held.
pub fn drag(look: &mut [f32; 2], dx: f32, dy: f32) {
    look[0] += dx * TURN;
    look[1] = (look[1] + dy * TILT).max(-MAX_TILT).min(MAX_TILT);
}

/// The wood, with the last gust: the tick it began (zero for none) and how far
/// along the lane the eye stood.
pub fn present_global(out: &mut GlobalOut<'_>, gust: u32, gust_at: f32) {
    out.instance("woods").look(Woods {
        version: 1,
        gust,
        gust_at,
    });
}

/// The wood's own finish: bloom, its lens, AgX and a moving grain.
pub fn post(view: &mut ViewTick, ticks: u64) {
    exact_game_beechwood::post(view, ticks);
}
