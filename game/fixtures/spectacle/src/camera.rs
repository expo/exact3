//! Orbit camera, trauma shake, and exact screen-space raycasting for Spectacle.

use exact_game_core::math::{atan2, sin_cos, sqrt, Pose, Quat, Vec3};
use exact_game_core::Data;

pub const FOV_Y: f32 = 0.84;
pub const NEAR_PLANE: f32 = 0.25;
pub const MIN_PITCH: f32 = 0.11;
pub const MAX_PITCH: f32 = 1.32;
pub const MIN_DIST: f32 = 5.5;
pub const MAX_DIST: f32 = 34.0;

#[inline]
fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

#[inline]
fn norm3(v: Vec3) -> Vec3 {
    let l2 = v.x * v.x + v.y * v.y + v.z * v.z;
    if l2 <= 1e-12 {
        Vec3::new(0.0, 0.0, -1.0)
    } else {
        v * (1.0 / sqrt(l2))
    }
}

/// Curated orbit camera state (saved deterministically in `State`).
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub trauma: f32,
    /// How far out a zoom may pull.
    pub far: f32,
}

impl OrbitCamera {
    /// Curated framing for each of the five showstopper scenes.
    pub fn for_scene(scene: u8) -> Self {
        match scene {
            // Scene 0: Lantern Dusk Valley — balanced view showing both glowing alcoves, wet basin & pierced colonnade into low dusk sun.
            0 => Self {
                target: Vec3::new(0.0, 2.6, -1.6),
                yaw: 0.08,
                pitch: 0.07,
                dist: 14.8,
                trauma: 0.0,
                far: MAX_DIST,
            },
            // Scene 1: Storm Harbor — diagonal coastal vista framing full lighthouse cupola, pier, turquoise shoal & buoyant props.
            1 => Self {
                target: Vec3::new(-2.2, 2.0, -2.2),
                yaw: 0.44,
                pitch: 0.28,
                dist: 19.6,
                trauma: 0.0,
                far: MAX_DIST,
            },
            // Scene 2: Demolition Yard — dramatic hero angle framing 3-story watchtower, arch bridge, and barrels.
            2 => Self {
                target: Vec3::new(0.2, 2.8, -0.8),
                yaw: -0.44,
                pitch: 0.27,
                dist: 17.8,
                trauma: 0.0,
                far: MAX_DIST,
            },
            // Scene 3: Wind Pavilion — lower profile angle showcasing all 4 streaming silk banners, rope lanterns, and jelly pedestals.
            _ => Self {
                target: Vec3::new(0.35, 2.45, 0.0),
                yaw: 0.30,
                pitch: 0.20,
                dist: 12.6,
                trauma: 0.0,
                far: MAX_DIST,
            },
        }
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * 0.0065;
        self.pitch = clamp_f32(self.pitch + dy * 0.0055, MIN_PITCH, MAX_PITCH);
    }

    pub fn zoom(&mut self, delta: f32) {
        self.dist = clamp_f32(self.dist + delta * 1.25, MIN_DIST, self.far);
    }

    pub fn add_trauma(&mut self, amount: f32) {
        self.trauma = clamp_f32(self.trauma + amount, 0.0, 1.0);
    }

    pub fn decay_trauma(&mut self, dt: f32) {
        self.trauma = (self.trauma - dt * 1.15).max(0.0);
    }

    /// World eye position and orthonormal `(right, up, forward)` camera basis.
    pub fn basis(&self, tick: u64) -> (Vec3, Vec3, Vec3, Vec3) {
        let (sy, cy) = sin_cos(self.yaw);
        let (sp, cp) = sin_cos(self.pitch);
        let offset = Vec3::new(sy * cp * self.dist, sp * self.dist, cy * cp * self.dist);
        let shake = self.trauma * self.trauma;
        let t = tick as f32 * 0.42;
        let jitter = if shake > 1e-4 {
            let (s1, c1) = sin_cos(t * 7.3);
            let (_s2, c2) = sin_cos(t * 11.7);
            Vec3::new(s1 * 0.36 * shake, c2 * 0.28 * shake, c1 * 0.24 * shake)
        } else {
            Vec3::ZERO
        };
        let eye = self.target + offset + jitter;
        let forward = norm3(self.target - eye);
        let right = norm3(forward.cross(Vec3::Y));
        let up = right.cross(forward);
        (eye, right, up, forward)
    }

    /// Camera world pose (`-Z` forward, `+Y` up) matching `exact-game-core::Camera`.
    pub fn pose(&self, tick: u64) -> Pose {
        let (eye, _right, _up, fwd) = self.basis(tick);
        look_pose(eye, eye + fwd)
    }

    /// An orbit about `target` that puts the eye at `eye`: where a flight hands
    /// over to the pointer.
    pub fn looking(eye: Vec3, target: Vec3, far: f32) -> Self {
        let off = eye - target;
        let dist = sqrt(off.dot(off)).max(MIN_DIST);
        let flat = sqrt(off.x * off.x + off.z * off.z);
        Self {
            target,
            yaw: atan2(off.x, off.z),
            pitch: clamp_f32(atan2(off.y, flat), MIN_PITCH, MAX_PITCH),
            dist,
            trauma: 0.0,
            far: far.max(dist),
        }
    }
}

/// The pose of an eye at `eye` looking at `target`, upright.
pub fn look_pose(eye: Vec3, target: Vec3) -> Pose {
    let fwd = norm3(target - eye);
    let horiz = sqrt(fwd.x * fwd.x + fwd.z * fwd.z).max(1e-6);
    let yaw = atan2(-fwd.x, -fwd.z);
    let pitch = atan2(fwd.y, horiz);
    let rot = Quat::from_axis_angle(Vec3::Y, yaw) * Quat::from_axis_angle(Vec3::X, pitch);
    Pose {
        translation: eye,
        rotation: rot,
        scale: Vec3::ONE,
    }
}

impl OrbitCamera {
    /// Screen-space ray in world space from pointer position `(px, py)` over `viewport`.
    pub fn screen_ray(&self, px: f32, py: f32, viewport: [f32; 2], tick: u64) -> (Vec3, Vec3) {
        let w = viewport[0].max(1.0);
        let h = viewport[1].max(1.0);
        let aspect = w / h;
        let (sin_h, cos_h) = sin_cos(FOV_Y * 0.5);
        let tan_half = sin_h / cos_h.max(1e-4);
        let ndc_x = (px / w) * 2.0 - 1.0;
        let ndc_y = 1.0 - (py / h) * 2.0;
        let (eye, right, up, fwd) = self.basis(tick);
        let dir = norm3(fwd + right * (ndc_x * aspect * tan_half) + up * (ndc_y * tan_half));
        (eye, dir)
    }
}

/// Intersects a ray `(origin, dir)` with horizontal plane `y = plane_y`, clamped to `max_dist`.
pub fn intersect_plane_y(origin: Vec3, dir: Vec3, plane_y: f32, max_dist: f32) -> Option<Vec3> {
    if dir.y.abs() < 1e-4 {
        return None;
    }
    let t = (plane_y - origin.y) / dir.y;
    if t <= 0.2 || t > max_dist {
        return None;
    }
    Some(origin + dir * t)
}

/// Distance from a ray `(origin, dir)` to point `p` (returns `Some(t)` if in front within `radius`).
pub fn ray_hits_sphere(origin: Vec3, dir: Vec3, center: Vec3, radius: f32) -> Option<f32> {
    let oc = center - origin;
    let t = oc.dot(dir);
    if t <= 0.0 {
        return None;
    }
    let closest = origin + dir * t;
    let d = closest - center;
    if d.dot(d) <= radius * radius {
        Some(t)
    } else {
        None
    }
}
