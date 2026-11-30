//! [`Follow`]: tracks an entity's world pose at an offset with a dead zone,
//! smoothed look-ahead from the last two steps, and optional orthographic bounds.

use crate::math::{
    basis, check_finite, check_ge0, check_lens, check_quat, clamp_f32, hold_if_empty,
    look_rotation, middle, ndc_box, pose, project_ndc, safe_lens, smooth_vec3,
};
use crate::{is_fault, rig_impl, seeded_fn, Hook, RigTick, Shot};
use exact_game_core::{Camera, Entity, Lens, Read, Size, WorldPose};
use exact_game_math::{Quat, Vec2, Vec3};

/// World rectangle in XY that an orthographic [`Follow`] view never shows outside of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Vec2,
    pub max: Vec2,
}

impl Bounds {
    /// Creates orthographic world bounds; refuses non-finite or inverted extents.
    pub fn new(min: Vec2, max: Vec2) -> Self {
        check_finite(&[min.x, min.y, max.x, max.y], "bounds");
        if !(min.x <= max.x && min.y <= max.y) {
            crate::refusal::bounds_invalid();
        }
        Self { min, max }
    }

    fn clamp_pos(self, mut p: Vec3, rot: Quat, h: f32, s: Size, fl: (bool, bool)) -> Vec3 {
        let hh = if fl.0 { 0.0 } else { h * 0.5 };
        let hw = hh * (s.width / s.height);
        let (r, u, _) = basis(rot);
        let ex = if fl.1 {
            hw
        } else {
            r.x.abs() * hw + u.x.abs() * hh
        };
        let ey = if fl.1 {
            hh
        } else {
            r.y.abs() * hw + u.y.abs() * hh
        };
        let ax = |v: f32, lo: f32, hi: f32, e: f32| match hi - lo <= 2.0 * e {
            true => middle(lo, hi),
            false => clamp_f32(v, lo + e, hi - e),
        };
        p.x = ax(p.x, self.min.x, self.max.x, ex);
        p.y = ax(p.y, self.min.y, self.max.y, ey);
        p
    }
}

fn check_bounds_rot(rot: Quat) {
    let (r, u, _) = basis(rot);
    if !(r.z.abs() <= 1e-4 && u.z.abs() <= 1e-4) {
        crate::refusal::bounds_rot();
    }
}

#[derive(Clone, Copy, Default)]
struct Motion {
    focus: Option<Vec3>,
    prev: Option<Vec3>,
    vel: Vec3,
    tracking: bool,
    last: Option<Camera>,
    pending_cut: bool,
    was_empty: bool,
}

/// Follows an entity's [`WorldPose`] at a fixed offset and orientation.
///
/// # Rest
/// With `look_ahead == 0` and a stationary target at initial focus distance `D` from its
/// clamped goal under half-life `H`, `Shot::moving` turns `false` and the camera stops
/// changing bit for bit at tick:
/// - `0` if `D == 0`,
/// - `1` if `H == 0` or `D <= eps`,
/// - `ceil(H * log2(D / eps))` otherwise, where `eps = max(1e-4, |goal| * 1e-4)`.
///
/// With `look_ahead > 0`, velocity first decays to zero in
/// `ceil(look_ahead_hl * log2(|v0| / 1e-5))` ticks before `focus` finishes settling.
///
/// Where a tick's step is below a float's resolution at the camera's coordinates
/// (a long half-life far from the origin), the camera moves at that resolution, one
/// representable step a tick toward its goal, and so settles later than this; it never
/// jumps to its goal from outside `eps`.
pub struct Follow {
    target: Entity,
    lens: Lens,
    rotation: Quat,
    offset: Vec3,
    dead_zone: Vec2,
    half_life: f32,
    look_ahead: (f32, f32),
    bounds: Option<Bounds>,
    m: Motion,
    h: Hook<Motion>,
}

impl Clone for Follow {
    #[inline(never)]
    fn clone(&self) -> Self {
        Self {
            target: self.target,
            lens: self.lens,
            rotation: self.rotation,
            offset: self.offset,
            dead_zone: self.dead_zone,
            half_life: self.half_life,
            look_ahead: self.look_ahead,
            bounds: self.bounds,
            m: self.m,
            h: self.h.clone(),
        }
    }
}

impl Follow {
    /// Creates a follow rig for `target` through `lens`. Refuses invalid lens values.
    pub fn new(target: Entity, lens: Lens) -> Self {
        check_lens(lens);
        Self {
            target,
            lens,
            rotation: Quat::IDENTITY,
            offset: Vec3::ZERO,
            dead_zone: Vec2::ZERO,
            half_life: 0.0,
            look_ahead: (0.0, 0.0),
            bounds: None,
            m: Motion::default(),
            h: Hook::default(),
        }
    }

    /// Sets the world-space offset from the target. Refuses non-finite values.
    pub fn offset(mut self, offset: Vec3) -> Self {
        check_finite(&[offset.x, offset.y, offset.z], "follow offset");
        self.offset = offset;
        self
    }

    /// Sets the fixed camera rotation. Refuses zero or non-finite quaternions, and
    /// refuses rotations tilted out of the XY plane when orthographic bounds are set.
    pub fn rotation(mut self, rotation: Quat) -> Self {
        self.rotation = check_quat(rotation, "follow rotation");
        if self.bounds.is_some() {
            check_bounds_rot(self.rotation);
        }
        self
    }

    /// Sets `offset` and aims the camera from `offset` toward the target with world `up`.
    pub fn look_from(self, offset: Vec3, up: Vec3) -> Self {
        self.offset(offset).rotation(look_rotation(-offset, up))
    }

    /// Sets the dead zone as fractions of the safe rectangle (`0.0..=1.0`).
    pub fn dead_zone(mut self, f: Vec2) -> Self {
        if !((0.0..=1.0).contains(&f.x) && (0.0..=1.0).contains(&f.y)) {
            crate::refusal::dead_zone();
        }
        self.dead_zone = f;
        self
    }

    /// Sets the smoothing half-life in ticks (`>= 0`).
    pub fn half_life(mut self, ticks: f32) -> Self {
        check_ge0(&[ticks], "follow half_life");
        self.half_life = ticks;
        self
    }

    /// Sets look-ahead lead in ticks of target velocity and its velocity smoothing half-life.
    pub fn look_ahead(mut self, ticks: f32, half_life: f32) -> Self {
        check_ge0(&[ticks, half_life], "look_ahead");
        self.look_ahead = (ticks, half_life);
        self
    }

    /// Sets world bounds for an orthographic lens rolled in the XY plane.
    /// Refuses a perspective lens or an orientation tilted out of the XY plane.
    pub fn bounds(mut self, bounds: Bounds) -> Self {
        if !matches!(self.lens, Lens::Orthographic { .. }) {
            crate::refusal::bounds_ortho();
        }
        check_bounds_rot(self.rotation);
        self.bounds = Some(bounds);
        self
    }

    seeded_fn!();

    fn clamp(&self, pos: Vec3, at: &RigTick) -> Vec3 {
        let fl = (
            is_fault!(self, BoundsOnCenter),
            is_fault!(self, BoundsUnrotated),
        );
        let lens = safe_lens(self.lens, at.size, at.safe);
        match (self.bounds, lens) {
            (Some(b), Lens::Orthographic { height, .. }) => {
                let shift = lens.shift();
                let centre = self.rotation.rotate(Vec3::new(
                    shift.x * height * 0.5 * at.size.width / at.size.height,
                    shift.y * height * 0.5,
                    0.0,
                ));
                b.clamp_pos(pos - centre, self.rotation, height, at.size, fl) + centre
            }
            _ => pos,
        }
    }

    fn cam(&self, pos: Vec3, at: &RigTick) -> Camera {
        Camera::new(
            pose(self.clamp(pos, at), self.rotation),
            safe_lens(self.lens, at.size, at.safe),
        )
    }

    fn in_dead_zone(&self, cam: &Camera, target: Vec3, at: &RigTick) -> bool {
        if self.dead_zone == Vec2::ZERO || is_fault!(self, IgnoreDeadZone) {
            return false;
        }
        let Some(ndc) = project_ndc(cam, at.size, target) else {
            return false;
        };
        let [x0, x1, y0, y1] = ndc_box(at.size, at.safe, 0.0);
        let ok_x = (ndc.x - 0.5 * (x0 + x1)).abs() <= 0.5 * (x1 - x0) * self.dead_zone.x;
        let ok_y = (ndc.y - 0.5 * (y0 + y1)).abs() <= 0.5 * (y1 - y0) * self.dead_zone.y;
        ok_x && ok_y
    }

    fn step_inner(&mut self, w: &Read, at: &RigTick) -> Shot {
        let fb = || Camera::new(pose(self.offset, self.rotation), self.lens);
        if let Some(held) = hold_if_empty(at, &mut self.m.last, &mut self.m.was_empty, fb) {
            return held;
        }
        if std::mem::take(&mut self.m.was_empty) {
            (self.m, self.m.pending_cut) = (Motion::default(), true);
        }
        let cut = std::mem::take(&mut self.m.pending_cut);
        let Some(wp) = w.get::<WorldPose>(self.target) else {
            let cam = self.cam(self.m.last.map_or(self.offset, |c| c.pose.translation), at);
            self.m.last = Some(cam);
            return Shot::new(cam, cut, false);
        };
        let target = w.admit_world_pose(self.target, &wp).translation;
        let extra = self.offset;

        let (next, moving) = if let Some(cur) = self.m.focus {
            let cpos = self.clamp(cur + extra, at);
            let cur = if cpos == cur + extra {
                cur
            } else {
                cpos - extra
            };
            let raw_vel = self.m.prev.map_or(Vec3::ZERO, |p| target - p);
            self.m.prev = Some(target);
            self.m.vel = smooth_vec3(self.m.vel, raw_vel, self.look_ahead.1, 1e-5);
            if !self.m.tracking {
                let cam = self.cam(cur + extra, at);
                if self.in_dead_zone(&cam, target, at) {
                    (self.m.focus, self.m.last) = (Some(cur), Some(cam));
                    return Shot::new(cam, cut, false);
                }
                self.m.tracking = true;
            }
            let base_c = self.clamp(target + extra, at);
            let lead_c = self.clamp(target + self.m.vel * self.look_ahead.0 + extra, at);
            let goal = lead_c - extra;
            let n = smooth_vec3(cur, goal, self.half_life, 1e-4);
            #[cfg(debug_assertions)]
            let n = match is_fault!(self, SnapBelowResolution) {
                true if crate::math::stalls(cur, goal, self.half_life) => goal,
                _ => n,
            };
            let vel_on = self.look_ahead.0 > 0.0 && self.m.vel != Vec3::ZERO;
            if n == goal && !vel_on {
                self.m.tracking = false;
            }
            (n, n != goal || (vel_on && lead_c != base_c))
        } else {
            self.m.prev = Some(target);
            (self.clamp(target + extra, at) - extra, false)
        };
        self.m.focus = Some(next);
        let cam = self.cam(next + extra, at);
        self.m.last = Some(cam);
        self.h.shot(cam, cut, moving)
    }

    fn cut_inner(&mut self) {
        if !is_fault!(self, CutSkipsReset) {
            self.m = Motion::default();
        }
        self.m.pending_cut = true;
    }
}

rig_impl!(Follow);
