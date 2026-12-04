//! Deterministic 4-wave Gerstner surface mathematics shared between CPU buoyancy and GPU shading.

use exact_game_core::Data;
use exact_game_math::{sin_cos, sqrt, Lerp, Vec3};

/// Maximum total Gerstner steepness allowed across all four waves to prevent looping crests.
pub const MAX_STEEPNESS_SUM: f32 = 0.85;

const STEEPNESS_SAFE_CAP: f32 = 0.849_999;

/// Single directional Gerstner wave component.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct GerstnerWave {
    pub dir: [f32; 2],
    pub amplitude: f32,
    pub wavelength: f32,
    pub steepness: f32,
    pub speed: f32,
}

/// Stylized physical water surface look and shared simulation parameters.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct WaterSurface {
    pub base_height: f32,
    pub sea_state: f32,
    pub tick_hz: f32,
    pub shallow_colour: [f32; 3],
    pub deep_colour: [f32; 3],
    pub absorption_depth: f32,
    pub foam_depth: f32,
    pub foam_colour: [f32; 3],
    pub caustics_strength: f32,
    pub sun_dir: [f32; 3],
    pub sun_colour: [f32; 3],
    pub sky_zenith: [f32; 3],
    pub sky_horizon: [f32; 3],
    pub waves: [GerstnerWave; 4],
}

impl Default for WaterSurface {
    fn default() -> Self {
        Self::harbor_swell()
    }
}

impl WaterSurface {
    /// Sheltered crystal-clear cove with gentle ripples and vivid shallow caustics.
    pub fn calm_cove() -> Self {
        Self {
            base_height: 0.0,
            sea_state: 1.0,
            tick_hz: 60.0,
            shallow_colour: [0.04, 0.44, 0.46],
            deep_colour: [0.012, 0.065, 0.16],
            absorption_depth: 5.5,
            foam_depth: 0.45,
            foam_colour: [0.95, 0.98, 1.0],
            caustics_strength: 1.15,
            sun_dir: unit_dir3([0.42, 0.46, -0.78]),
            sun_colour: [60_000.0, 56_000.0, 48_000.0],
            sky_zenith: [2_200.0, 3_800.0, 7_000.0],
            sky_horizon: [6_500.0, 7_500.0, 8_500.0],
            waves: [
                GerstnerWave {
                    dir: unit_dir2([0.92, 0.39]),
                    amplitude: 0.045,
                    wavelength: 9.0,
                    steepness: 0.10,
                    speed: 2.3,
                },
                GerstnerWave {
                    dir: unit_dir2([0.58, -0.81]),
                    amplitude: 0.025,
                    wavelength: 5.4,
                    steepness: 0.08,
                    speed: 1.7,
                },
                GerstnerWave {
                    dir: unit_dir2([-0.38, 0.92]),
                    amplitude: 0.014,
                    wavelength: 3.2,
                    steepness: 0.06,
                    speed: 1.3,
                },
                GerstnerWave {
                    dir: unit_dir2([0.84, 0.54]),
                    amplitude: 0.008,
                    wavelength: 1.9,
                    steepness: 0.04,
                    speed: 1.0,
                },
            ],
        }
    }

    /// Active coastal harbor swells with clear turquoise shoals and cobalt depths.
    pub fn harbor_swell() -> Self {
        Self {
            base_height: 0.0,
            sea_state: 1.0,
            tick_hz: 60.0,
            shallow_colour: [0.03, 0.37, 0.41],
            deep_colour: [0.008, 0.045, 0.135],
            absorption_depth: 4.0,
            foam_depth: 0.72,
            foam_colour: [0.94, 0.97, 1.0],
            caustics_strength: 1.0,
            sun_dir: unit_dir3([0.42, 0.46, -0.78]),
            sun_colour: [55_000.0, 51_000.0, 44_000.0],
            sky_zenith: [2_000.0, 3_500.0, 6_600.0],
            sky_horizon: [6_000.0, 7_100.0, 8_200.0],
            waves: [
                GerstnerWave {
                    dir: unit_dir2([0.92, 0.39]),
                    amplitude: 0.22,
                    wavelength: 14.5,
                    steepness: 0.28,
                    speed: 4.5,
                },
                GerstnerWave {
                    dir: unit_dir2([0.65, -0.76]),
                    amplitude: 0.13,
                    wavelength: 9.0,
                    steepness: 0.20,
                    speed: 3.5,
                },
                GerstnerWave {
                    dir: unit_dir2([-0.40, 0.91]),
                    amplitude: 0.065,
                    wavelength: 5.2,
                    steepness: 0.14,
                    speed: 2.7,
                },
                GerstnerWave {
                    dir: unit_dir2([0.82, 0.57]),
                    amplitude: 0.030,
                    wavelength: 2.8,
                    steepness: 0.10,
                    speed: 2.0,
                },
            ],
        }
    }

    /// Heavy coastal storm sea with steep surging swells, whitecaps, and broad surf foam.
    pub fn storm_sea() -> Self {
        Self {
            base_height: 0.0,
            sea_state: 1.0,
            tick_hz: 60.0,
            shallow_colour: [0.025, 0.23, 0.28],
            deep_colour: [0.005, 0.025, 0.075],
            absorption_depth: 2.8,
            foam_depth: 1.05,
            foam_colour: [0.90, 0.95, 0.98],
            caustics_strength: 0.55,
            sun_dir: unit_dir3([0.35, 0.38, -0.85]),
            sun_colour: [32_000.0, 31_000.0, 30_000.0],
            sky_zenith: [1_200.0, 1_900.0, 3_000.0],
            sky_horizon: [3_600.0, 4_400.0, 5_400.0],
            waves: [
                GerstnerWave {
                    dir: unit_dir2([0.92, 0.39]),
                    amplitude: 0.45,
                    wavelength: 20.0,
                    steepness: 0.32,
                    speed: 5.6,
                },
                GerstnerWave {
                    dir: unit_dir2([0.65, -0.76]),
                    amplitude: 0.26,
                    wavelength: 12.5,
                    steepness: 0.24,
                    speed: 4.4,
                },
                GerstnerWave {
                    dir: unit_dir2([-0.40, 0.91]),
                    amplitude: 0.13,
                    wavelength: 6.8,
                    steepness: 0.16,
                    speed: 3.2,
                },
                GerstnerWave {
                    dir: unit_dir2([0.80, 0.60]),
                    amplitude: 0.06,
                    wavelength: 3.6,
                    steepness: 0.12,
                    speed: 2.4,
                },
            ],
        }
    }

    /// Smoothly interpolates between two surface states (`t` clamped branchlessly to `0..=1`).
    pub fn blend(a: &Self, b: &Self, t: f32) -> Self {
        let t = clamp_f32(t, 0.0, 1.0);
        let lerp3 =
            |u: [f32; 3], v: [f32; 3]| [u[0].lerp(v[0], t), u[1].lerp(v[1], t), u[2].lerp(v[2], t)];
        let sun_dir = unit_dir3(lerp3(a.sun_dir, b.sun_dir));
        let waves = core::array::from_fn(|i| {
            let wa = a.waves[i];
            let wb = b.waves[i];
            GerstnerWave {
                dir: unit_dir2([wa.dir[0].lerp(wb.dir[0], t), wa.dir[1].lerp(wb.dir[1], t)]),
                amplitude: wa.amplitude.lerp(wb.amplitude, t),
                wavelength: wa.wavelength.lerp(wb.wavelength, t),
                steepness: wa.steepness.lerp(wb.steepness, t),
                speed: wa.speed.lerp(wb.speed, t),
            }
        });
        Self {
            base_height: a.base_height.lerp(b.base_height, t),
            sea_state: a.sea_state.lerp(b.sea_state, t),
            tick_hz: a.tick_hz.lerp(b.tick_hz, t),
            shallow_colour: lerp3(a.shallow_colour, b.shallow_colour),
            deep_colour: lerp3(a.deep_colour, b.deep_colour),
            absorption_depth: a.absorption_depth.lerp(b.absorption_depth, t),
            foam_depth: a.foam_depth.lerp(b.foam_depth, t),
            foam_colour: lerp3(a.foam_colour, b.foam_colour),
            caustics_strength: a.caustics_strength.lerp(b.caustics_strength, t),
            sun_dir,
            sun_colour: lerp3(a.sun_colour, b.sun_colour),
            sky_zenith: lerp3(a.sky_zenith, b.sky_zenith),
            sky_horizon: lerp3(a.sky_horizon, b.sky_horizon),
            waves,
        }
    }
}

/// Evaluated wave state at a horizontal world position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaveSample {
    pub displacement: Vec3,
    pub height: f32,
    pub normal: Vec3,
    pub velocity: Vec3,
}

/// Result of forward Gerstner evaluation at rest coordinates `(x0, z0)`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ForwardSample {
    pub world: Vec3,
    pub displacement: Vec3,
    pub normal: Vec3,
    pub velocity: Vec3,
    pub jacobian_det: f32,
    pub jxx: f32,
    pub jxz: f32,
    pub jzz: f32,
}

#[inline]
pub(crate) fn unit_dir2(dir: [f32; 2]) -> [f32; 2] {
    let x = if dir[0].is_finite() { dir[0] } else { 0.0 };
    let z = if dir[1].is_finite() { dir[1] } else { 0.0 };
    let len2 = x * x + z * z;
    if len2 > 1e-12 {
        let inv = 1.0 / sqrt(len2);
        [x * inv, z * inv]
    } else {
        [1.0, 0.0]
    }
}

#[inline]
pub(crate) fn unit_dir3(dir: [f32; 3]) -> [f32; 3] {
    let x = if dir[0].is_finite() { dir[0] } else { 0.0 };
    let y = if dir[1].is_finite() { dir[1] } else { 1.0 };
    let z = if dir[2].is_finite() { dir[2] } else { 0.0 };
    let len2 = x * x + y * y + z * z;
    if len2 > 1e-12 {
        let inv = 1.0 / sqrt(len2);
        [x * inv, y * inv, z * inv]
    } else {
        [0.0, 1.0, 0.0]
    }
}

#[inline]
#[allow(clippy::manual_clamp)]
pub(crate) fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

#[inline]
fn non_neg_finite(x: f32) -> f32 {
    if x.is_finite() {
        x.max(0.0)
    } else {
        0.0
    }
}

/// Normalizes the 4 wave steepness parameters branchlessly so `sum(steepness_i) <= 0.85`.
pub fn normalized_steepnesses(surface: &WaterSurface) -> [f32; 4] {
    let s0 = non_neg_finite(surface.waves[0].steepness);
    let s1 = non_neg_finite(surface.waves[1].steepness);
    let s2 = non_neg_finite(surface.waves[2].steepness);
    let s3 = non_neg_finite(surface.waves[3].steepness);
    let sum = s0 + s1 + s2 + s3;
    let over = u32::from(sum > MAX_STEEPNESS_SUM) as f32;
    let safe_sum = sum.max(MAX_STEEPNESS_SUM);
    let scale = (1.0 - over) + over * (STEEPNESS_SAFE_CAP / safe_sum);
    [s0 * scale, s1 * scale, s2 * scale, s3 * scale]
}

/// Evaluates forward Gerstner displacement at rest grid coordinates `(x0, z0)` using
/// explicit steepnesses (exposed for normalization and W1 seeded tests).
pub fn forward_with_steepnesses(
    surface: &WaterSurface,
    steepnesses: [f32; 4],
    x0: f32,
    z0: f32,
    time_s: f32,
) -> ForwardSample {
    let sea = if surface.sea_state.is_finite() {
        clamp_f32(surface.sea_state, 0.0, 2.5)
    } else {
        1.0
    };
    let (mut dx, mut dy, mut dz) = (0.0f32, 0.0f32, 0.0f32);
    let (mut vx, mut vy, mut vz) = (0.0f32, 0.0f32, 0.0f32);
    let (mut jxx, mut jxz, mut jzz) = (1.0f32, 0.0f32, 1.0f32);
    let (mut d_yx, mut d_yz) = (0.0f32, 0.0f32);

    for (wave, steepness) in surface.waves.iter().zip(steepnesses) {
        let dir = unit_dir2(wave.dir);
        let wavelength = if wave.wavelength.is_finite() {
            wave.wavelength.max(0.05)
        } else {
            1.0
        };
        let amp = non_neg_finite(wave.amplitude) * sea;
        let speed = if wave.speed.is_finite() {
            wave.speed
        } else {
            0.0
        };
        let k = core::f32::consts::TAU / wavelength;
        let h = (non_neg_finite(steepness) / k).min(amp);
        let omega = k * speed;
        let theta = k * (dir[0] * x0 + dir[1] * z0) - omega * time_s;
        let (s, c) = sin_cos(theta);

        dx += h * dir[0] * c;
        dz += h * dir[1] * c;
        dy += amp * s;

        let kh_s = k * h * s;
        jxx -= kh_s * dir[0] * dir[0];
        jzz -= kh_s * dir[1] * dir[1];
        jxz -= kh_s * dir[0] * dir[1];

        let ka_c = k * amp * c;
        d_yx += ka_c * dir[0];
        d_yz += ka_c * dir[1];

        vx += h * dir[0] * omega * s;
        vz += h * dir[1] * omega * s;
        vy -= amp * omega * c;
    }

    let tx = Vec3::new(jxx, d_yx, jxz);
    let tz = Vec3::new(jxz, d_yz, jzz);
    let normal = tz.cross(tx).normalize_or_zero();
    let jacobian_det = jxx * jzz - jxz * jxz;
    let displacement = Vec3::new(dx, dy, dz);
    ForwardSample {
        world: Vec3::new(x0 + dx, surface.base_height + dy, z0 + dz),
        displacement,
        normal,
        velocity: Vec3::new(vx, vy, vz),
        jacobian_det,
        jxx,
        jxz,
        jzz,
    }
}

/// Evaluates forward Gerstner displacement at rest coordinates `(x0, z0)` with normalized steepnesses.
pub fn forward_sample(surface: &WaterSurface, x0: f32, z0: f32, time_s: f32) -> ForwardSample {
    forward_with_steepnesses(surface, normalized_steepnesses(surface), x0, z0, time_s)
}

/// Evaluates the Gerstner wave height, displacement, normal, and orbital velocity at world `(x, z)`
/// using 2 horizontal-displacement inverse iterations with normalized steepnesses.
pub fn sample(surface: &WaterSurface, x: f32, z: f32, time_s: f32) -> WaveSample {
    sample_with_steepnesses(surface, normalized_steepnesses(surface), x, z, time_s)
}

/// Evaluates the surface at world `(x, z)` with explicit steepnesses (exposed for seeded checks).
pub fn sample_with_steepnesses(
    surface: &WaterSurface,
    steepnesses: [f32; 4],
    x: f32,
    z: f32,
    time_s: f32,
) -> WaveSample {
    let (mut px, mut pz) = (x, z);
    for _ in 0..2 {
        let f = forward_with_steepnesses(surface, steepnesses, px, pz, time_s);
        let rx = x - f.world.x;
        let rz = z - f.world.z;
        let det = f.jacobian_det.max(0.05);
        px += (f.jzz * rx - f.jxz * rz) / det;
        pz += (f.jxx * rz - f.jxz * rx) / det;
    }
    let resolved = forward_with_steepnesses(surface, steepnesses, px, pz, time_s);
    WaveSample {
        displacement: resolved.displacement,
        height: resolved.world.y,
        normal: resolved.normal,
        velocity: resolved.velocity,
    }
}
