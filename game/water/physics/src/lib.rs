//! Deterministic rigid-body buoyancy coupling [`exact_game_water`] with
//! [`exact_game_physics_3d`] (LLP 1208.006 §2).

#![forbid(unsafe_code)]

use exact_game_core::data::shared_sort_by_key;
use exact_game_core::math::Vec3;
use exact_game_core::{Data, Entity, Transform, World};
use exact_game_physics_3d::{
    apply_force, apply_torque, Gravity3D, MassProps3D, MotionKind, RigidBody3D, Velocity3D,
};
use exact_game_water::{sample, WaterSurface};

/// Multi-probe buoyancy and hydrodynamic drag component for dynamic rigid bodies.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Buoyant {
    pub density: f32,
    pub volume: f32,
    pub probe_radius: f32,
    pub linear_drag: f32,
    pub angular_drag: f32,
    pub probes: [Vec3; 8],
    pub probe_count: u8,
}

impl Default for Buoyant {
    fn default() -> Self {
        Self::box_probes(Vec3::splat(0.5), 0.5)
    }
}

impl Buoyant {
    /// Constructs an 8-corner probe layout for a box with half-extents `half`
    /// and relative density `density` (water = `1.0`).
    pub fn box_probes(half: Vec3, density: f32) -> Self {
        let hx = half.x.abs().max(0.05);
        let hy = half.y.abs().max(0.05);
        let hz = half.z.abs().max(0.05);
        let px = hx * 0.75;
        let py = hy * 0.75;
        let pz = hz * 0.75;
        Self {
            density,
            volume: 8.0 * hx * hy * hz,
            probe_radius: py,
            linear_drag: 4.4,
            angular_drag: 3.0,
            probes: [
                Vec3::new(-px, -py, -pz),
                Vec3::new(px, -py, -pz),
                Vec3::new(-px, -py, pz),
                Vec3::new(px, -py, pz),
                Vec3::new(-px, py, -pz),
                Vec3::new(px, py, -pz),
                Vec3::new(-px, py, pz),
                Vec3::new(px, py, pz),
            ],
            probe_count: 8,
        }
    }

    /// Constructs a wide-footprint 8-probe layout suited for flat rafts and barges.
    pub fn raft_probes(half: Vec3, density: f32) -> Self {
        let hx = half.x.abs().max(0.05);
        let hy = half.y.abs().max(0.05);
        let hz = half.z.abs().max(0.05);
        let px = hx * 0.88;
        let py = hy * 0.55;
        let pz = hz * 0.88;
        Self {
            density,
            volume: 8.0 * hx * hy * hz,
            probe_radius: py,
            linear_drag: 3.4,
            angular_drag: 3.0,
            probes: [
                Vec3::new(-px, -py, -pz),
                Vec3::new(px, -py, -pz),
                Vec3::new(-px, -py, pz),
                Vec3::new(px, -py, pz),
                Vec3::new(-px, py, -pz),
                Vec3::new(px, py, -pz),
                Vec3::new(-px, py, pz),
                Vec3::new(px, py, pz),
            ],
            probe_count: 8,
        }
    }
}

exact_game_core::components! {
    saved: [Buoyant],
}

/// Applies deterministic buoyancy and hydrodynamic drag forces for one fixed tick `dt`
/// across all dynamic rigid bodies carrying [`Buoyant`].
pub fn step_buoyancy(world: &mut World, surface: &WaterSurface, time_s: f32, dt: f32) {
    if !(dt.is_finite() && dt > 0.0 && time_s.is_finite()) {
        return;
    }

    let mut entities: Vec<Entity> = Vec::new();
    world
        .query::<(&Transform, &Buoyant)>()
        .for_each_entity(|entity, _| {
            entities.push(entity);
        });
    shared_sort_by_key(&mut entities, |e| {
        (u64::from(e.index) << 32) | u64::from(e.generation)
    });

    let gravity = world
        .try_resource::<Gravity3D>()
        .map_or(Vec3::new(0.0, -10.0, 0.0), |g| {
            Vec3::new(g.acceleration[0], g.acceleration[1], g.acceleration[2])
        });

    for entity in entities {
        let Some(rigid) = world.get::<RigidBody3D>(entity).map(|r| *r) else {
            continue;
        };
        if rigid.motion_kind != MotionKind::DYNAMIC {
            continue;
        }
        let Some(mass_props) = world.get::<MassProps3D>(entity).map(|r| *r) else {
            continue;
        };
        if !(mass_props.inv_mass.is_finite() && mass_props.inv_mass > 0.0) {
            continue;
        }

        let pose = world.require::<Transform>(entity).0;
        let buoyant = *world.require::<Buoyant>(entity);
        let n_probes = usize::from(buoyant.probe_count).min(8);
        if n_probes == 0 {
            continue;
        }

        let vel = world
            .get::<Velocity3D>(entity)
            .map(|r| *r)
            .unwrap_or_default();
        let lin_vel = Vec3::new(vel.linear[0], vel.linear[1], vel.linear[2]);
        let ang_vel = Vec3::new(vel.angular[0], vel.angular[1], vel.angular[2]);
        let mass = 1.0 / mass_props.inv_mass;
        let com_local = Vec3::new(
            mass_props.local_centre[0],
            mass_props.local_centre[1],
            mass_props.local_centre[2],
        );
        let com_world = pose.transform(com_local);

        let eff_gravity = gravity * rigid.gravity_scale;
        let g_mag = eff_gravity.length();
        let up_dir = if g_mag > 1e-6 {
            (-eff_gravity) / g_mag
        } else {
            Vec3::Y
        };

        let displaced_mass = if buoyant.density.is_finite() && buoyant.density > 0.0 {
            mass / buoyant.density.max(1e-4)
        } else if buoyant.volume.is_finite() {
            buoyant.volume.max(0.0)
        } else {
            0.0
        };
        let probe_radius = if buoyant.probe_radius.is_finite() {
            buoyant.probe_radius.max(1e-4)
        } else {
            0.25
        };
        let per_probe = 1.0 / (n_probes as f32);
        let per_probe_mass = mass * per_probe;
        let linear_drag = if buoyant.linear_drag.is_finite() {
            buoyant.linear_drag.max(0.0)
        } else {
            0.0
        };

        let mut sum_sub = 0.0f32;
        for probe_local in buoyant.probes.iter().take(n_probes) {
            let p_world = pose.transform(*probe_local);
            let wave = sample(surface, p_world.x, p_world.z, time_s);
            #[allow(clippy::manual_clamp)]
            let sub = ((wave.height - p_world.y) / probe_radius).max(0.0).min(1.0);
            if sub <= 0.0 {
                continue;
            }
            sum_sub += sub;

            let f_buoy = up_dir * (displaced_mass * g_mag * sub * per_probe);
            let arm = p_world - com_world;
            let v_point = lin_vel + ang_vel.cross(arm);
            let v_rel = v_point - wave.velocity;
            let v_rel_len = v_rel.length();
            let f_drag = if v_rel_len > 1e-6 && linear_drag > 0.0 {
                let raw = per_probe_mass * linear_drag * sub * v_rel_len;
                let cap = 0.90 * (per_probe_mass * v_rel_len) / dt;
                -v_rel * (raw.min(cap) / v_rel_len)
            } else {
                Vec3::ZERO
            };
            let _ = apply_force(world, entity, f_buoy + f_drag, Some(p_world));
        }

        let angular_drag = if buoyant.angular_drag.is_finite() {
            buoyant.angular_drag.max(0.0)
        } else {
            0.0
        };
        if sum_sub > 0.0 && angular_drag > 0.0 {
            let ang_speed = ang_vel.length();
            if ang_speed > 1e-6 {
                let w_local = pose.rotation.inverse().rotate(ang_vel);
                let [ixx, iyy, izz, ixy, ixz, iyz] = mass_props.inv_inertia;
                let inv_i_w = Vec3::new(
                    ixx * w_local.x + ixy * w_local.y + ixz * w_local.z,
                    ixy * w_local.x + iyy * w_local.y + iyz * w_local.z,
                    ixz * w_local.x + iyz * w_local.y + izz * w_local.z,
                );
                let denom = w_local.dot(inv_i_w);
                if denom > 1e-8 {
                    let mean_sub = sum_sub * per_probe;
                    let i_eff = w_local.length_squared() / denom;
                    let raw_tau = i_eff * angular_drag * mean_sub * ang_speed;
                    let cap_tau = 0.90 * (i_eff * ang_speed) / dt;
                    let tau = -ang_vel * (raw_tau.min(cap_tau) / ang_speed);
                    let _ = apply_torque(world, entity, tau);
                }
            }
        }
    }
}
