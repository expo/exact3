//! [`Orbit`]: orbits an entity's pivot using yaw and pitch from a saved component,
//! with clamped pitch and clearance-aware arm distance along the camera arm.

use crate::math::{
    check_finite, check_ge0, check_lens, check_pos, clamp_f32, hold_if_empty, pose, safe_lens,
    smooth_angle, smooth_f32,
};
use crate::{is_fault, rig_impl, Hook, RigTick, Shot};
use exact_game_core::{Camera, Entity, Lens, Read, Saved, Stored, WorldPose};
use exact_game_math::{Quat, Vec3};

/// Free fraction of the segment `from -> to`, in `0.0..=1.0` (`1.0` = unobstructed).
///
/// A `Clearance` must be a function of the world (`w`) and its arguments (`from`, `to`):
/// it must not share mutable state across clones or depend on prior calls, so that a copied
/// [`Orbit`] rig produces the same shots as its original over the same worlds.
pub trait Clearance: Send + 'static {
    /// Returns the unobstructed fraction of the segment `from -> to` in `0.0..=1.0`.
    fn clear(&self, w: &Read, from: Vec3, to: Vec3) -> f32;
    /// Returns an independent copy of this clearance query for cloning an [`Orbit`] rig.
    fn clone_clearance(&self) -> Box<dyn Clearance>;
}

impl<F: Fn(&Read, Vec3, Vec3) -> f32 + Clone + Send + 'static> Clearance for F {
    fn clear(&self, w: &Read, from: Vec3, to: Vec3) -> f32 {
        self(w, from, to)
    }
    fn clone_clearance(&self) -> Box<dyn Clearance> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn Clearance> {
    fn clone(&self) -> Self {
        (**self).clone_clearance()
    }
}

trait AimRead: Send + 'static {
    fn read(&self, w: &Read, e: Entity) -> Option<(f32, f32)>;
    fn clone_box(&self) -> Box<dyn AimRead>;
}

impl Clone for Box<dyn AimRead> {
    fn clone(&self) -> Self {
        (**self).clone_box()
    }
}

struct ComponentAim<C: Saved + Stored>(fn(&C) -> (f32, f32));

impl<C: Saved + Stored> AimRead for ComponentAim<C> {
    fn read(&self, w: &Read, e: Entity) -> Option<(f32, f32)> {
        w.get::<C>(e).map(|c| (self.0)(&c))
    }
    fn clone_box(&self) -> Box<dyn AimRead> {
        Box::new(ComponentAim::<C>(self.0))
    }
}

#[derive(Clone, Default)]
struct Motion {
    ready: bool,
    yaw: f32,
    pitch: f32,
    dist: f32,
    last: Option<Camera>,
    pending_cut: bool,
    was_empty: bool,
}

/// Orbits an entity at a pivot offset using yaw and pitch from a saved component.
///
/// # Rest
/// With stationary target, aim, and clearance:
/// - Each angle (`yaw`, `pitch`) from angular distance `D_a` at `aim_half_life = H_a`
///   settles at tick `N_a = ceil(H_a * log2(D_a / 1e-5))` (`0` if `D_a == 0`, `1` if
///   `H_a == 0` or `D_a <= 1e-5`).
/// - Arm distance from error `D_d` toward `target_dist` at active half-life `H_d`
///   (`shorten` when decreasing, `recover` when increasing) settles at tick
///   `N_d = ceil(H_d * log2(D_d / eps_d))` where `eps_d = max(1e-4, target_dist * 1e-4)`.
/// - `Shot::moving` turns `false` and the shot stops changing bit for bit at tick
///   `max(N_yaw, N_pitch, N_d)`.
///
/// Where a tick's step is below a float's resolution at the camera's coordinates
/// (a long half-life far from the origin), the camera moves at that resolution, one
/// representable step a tick toward its goal, and so settles later than this; it never
/// jumps to its goal from outside its tolerance.
#[derive(Clone)]
pub struct Orbit {
    target: Entity,
    lens: Lens,
    read_aim: Box<dyn AimRead>,
    pivot: Vec3,
    distance: f32,
    aim_hl: f32,
    pitch_range: (f32, f32),
    clearance: Option<Box<dyn Clearance>>,
    #[cfg(debug_assertions)]
    shared_clearance: Option<std::sync::Arc<std::sync::Mutex<Box<dyn Clearance>>>>,
    dist_hl: (f32, f32),
    m: Motion,
    h: Hook<Motion>,
}

impl Orbit {
    /// Creates an orbit rig reading `(yaw, pitch)` in radians from saved component `C` on `target`.
    pub fn new<C: Saved + Stored>(target: Entity, lens: Lens, read: fn(&C) -> (f32, f32)) -> Self {
        check_lens(lens);
        Self {
            target,
            lens,
            read_aim: Box::new(ComponentAim::<C>(read)),
            pivot: Vec3::ZERO,
            distance: 5.0,
            aim_hl: 0.0,
            pitch_range: (-1.4, 1.4),
            clearance: None,
            #[cfg(debug_assertions)]
            shared_clearance: None,
            dist_hl: (0.0, 8.0),
            m: Motion::default(),
            h: Hook::default(),
        }
    }

    /// Sets the world-space offset from `target` to the orbit pivot.
    pub fn pivot_offset(mut self, offset: Vec3) -> Self {
        check_finite(&[offset.x, offset.y, offset.z], "orbit pivot_offset");
        self.pivot = offset;
        self
    }

    /// Sets the unobstructed arm distance (`> 0`).
    pub fn distance(mut self, distance: f32) -> Self {
        check_pos(distance, "orbit distance");
        self.distance = distance;
        self
    }

    /// Sets yaw/pitch smoothing half-life in ticks (`>= 0`).
    pub fn aim_half_life(mut self, ticks: f32) -> Self {
        check_ge0(&[ticks], "orbit aim_half_life");
        self.aim_hl = ticks;
        self
    }

    /// Sets pitch limits strictly within `(-PI/2, PI/2)` with `min <= max`.
    pub fn pitch_limits(mut self, min: f32, max: f32) -> Self {
        let pole = core::f32::consts::FRAC_PI_2;
        check_finite(&[min, max], "pitch_limits");
        if !(-pole < min && min <= max && max < pole) {
            crate::refusal::orbit_pitch();
        }
        self.pitch_range = (min, max);
        self
    }

    /// Sets the [`Clearance`] query used to shorten the arm when obstructed.
    pub fn clearance(mut self, clearance: impl Clearance) -> Self {
        #[cfg(debug_assertions)]
        if is_fault!(self, CloneSharesClearance) {
            self.shared_clearance = Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(
                clearance,
            ))));
            self.clearance = None;
            return self;
        }
        self.clearance = Some(Box::new(clearance));
        self
    }

    /// Sets arm distance half-lives for shortening and recovery (`0 <= shorten <= recover`).
    pub fn distance_half_lives(mut self, shorten: f32, recover: f32) -> Self {
        check_ge0(&[shorten, recover], "orbit distance half-life");
        if shorten > recover {
            crate::refusal::orbit_recover();
        }
        self.dist_hl = (shorten, recover);
        self
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seeded(mut self, fault: crate::CameraFault) -> Self {
        self.h.set(fault, &self.m);
        if fault == crate::CameraFault::CloneSharesClearance {
            self.shared_clearance = self
                .clearance
                .take()
                .map(|c| std::sync::Arc::new(std::sync::Mutex::new(c)));
        }
        self
    }

    fn step_inner(&mut self, w: &Read, at: &RigTick) -> Shot {
        let fb = || {
            Camera::new(
                pose(Vec3::new(0.0, 0.0, self.distance), Quat::IDENTITY),
                self.lens,
            )
        };
        if let Some(held) = hold_if_empty(at, &mut self.m.last, &mut self.m.was_empty, fb) {
            return held;
        }
        if std::mem::take(&mut self.m.was_empty) {
            (self.m, self.m.pending_cut) = (Motion::default(), true);
        }
        let cut = std::mem::take(&mut self.m.pending_cut);
        let Some(wp) = w.get::<WorldPose>(self.target) else {
            return Shot::new(self.m.last.unwrap_or_else(fb), cut, false);
        };
        let pivot = w.admit_world_pose(self.target, &wp).translation + self.pivot;
        let (tyaw, raw_p) = self
            .read_aim
            .read(w, self.target)
            .unwrap_or((self.m.yaw, self.m.pitch));
        check_finite(&[tyaw, raw_p], "aim angles");
        let (pmin, pmax) = self.pitch_range;
        let tp = clamp_f32(raw_p, pmin, pmax);
        let hl_a = if self.m.ready { self.aim_hl } else { 0.0 };
        let past = is_fault!(self, StepPastAim);
        self.m.yaw = smooth_angle(self.m.yaw, tyaw, hl_a, 1e-5, past);
        self.m.pitch = clamp_f32(smooth_angle(self.m.pitch, tp, hl_a, 1e-5, past), pmin, pmax);
        let rot = (Quat::from_axis_angle(Vec3::Y, self.m.yaw)
            * Quat::from_axis_angle(Vec3::X, self.m.pitch))
        .unit();
        let back = rot.rotate(Vec3::Z);

        #[cfg(debug_assertions)]
        let shared = self.shared_clearance.as_ref().map(|c| c.lock().unwrap());
        #[cfg(debug_assertions)]
        let cl = self
            .clearance
            .as_deref()
            .or_else(|| shared.as_deref().map(|c| &**c));
        #[cfg(not(debug_assertions))]
        let cl = self.clearance.as_deref();
        let frac = match cl {
            Some(c) if !is_fault!(self, IgnoreClearance) => {
                let to = pivot + back * self.distance;
                let to = if is_fault!(self, ClearanceWrongSegment) {
                    to + Vec3::X
                } else {
                    to
                };
                let f = c.clear(w, pivot, to);
                check_finite(&[f], "Clearance::clear");
                clamp_f32(f, 0.0, 1.0)
            }
            _ => 1.0,
        };
        let td = self.distance * frac;
        let hl_d = if !self.m.ready {
            0.0
        } else if td < self.m.dist {
            self.dist_hl.0
        } else {
            self.dist_hl.1
        };
        (self.m.dist, self.m.ready) = (smooth_f32(self.m.dist, td, hl_d, 1e-4), true);
        let pos = pivot + back * self.m.dist;
        let cam = Camera::new(pose(pos, rot), safe_lens(self.lens, at.size, at.safe));
        self.m.last = Some(cam);
        self.h.shot(
            cam,
            cut,
            self.m.yaw != tyaw || self.m.pitch != tp || self.m.dist != td,
        )
    }

    fn cut_inner(&mut self) {
        if is_fault!(self, CutSkipsReset) {
            self.m.ready = false;
        } else {
            self.m = Motion::default();
        }
        self.m.pending_cut = true;
    }
}

rig_impl!(Orbit);
