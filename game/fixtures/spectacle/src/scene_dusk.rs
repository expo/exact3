//! Showstopper I — Lantern Dusk Valley (LLP 1208.005):
//! Pierced sandstone colonnade, pale travertine alcoves, wet slate reflecting basin,
//! swaying colored lanterns casting Radiance Cascades GI bounce, drifting sky lanterns,
//! golden dust motes, and low-angle volumetric god rays.

use crate::shapes::{kit_ids, Kit, Slot};
use exact_game_3d::{
    Emitter3D, Environment, Fill, Fog, Lamp, ParticleBlend, ParticleShape, Solid, SpawnShape, Sun,
};
use exact_game_atmosphere::{AgxToneMap, AtmosphericFog, RadianceCascades};
use exact_game_core::math::{sin_cos, sqrt, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{AmbientOcclusion, Bloom, ViewPost};
use exact_game_render_core::Place;

const MAX_SKY_LANTERNS: usize = 16;

/// Drifting sky lantern entity in Scene 0.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct SkyLantern {
    pub origin: Vec3,
    pub speed_y: f32,
    pub phase: f32,
    pub age_ticks: u32,
    pub color_idx: u8,
}

fn norm3(v: Vec3) -> Vec3 {
    let l2 = v.x * v.x + v.y * v.y + v.z * v.z;
    if l2 <= 1e-12 {
        Vec3::new(0.0, 0.5, -0.866)
    } else {
        v * (1.0 / sqrt(l2))
    }
}

fn pose_at(pos: Vec3) -> Pose {
    Pose {
        translation: pos,
        ..Pose::IDENTITY
    }
}

fn pose_box(pos: Vec3, scale: Vec3) -> Pose {
    Pose {
        translation: pos,
        rotation: Quat::IDENTITY,
        scale,
    }
}

pub fn setup(w: &mut World) {
    // Seed 5 gracefully drifting sky lanterns immediately on frame 1.
    let seeds: [(Vec3, f32, f32, u8); 5] = [
        (Vec3::new(-2.4, 2.6, -2.0), 0.34, 0.4, 0),
        (Vec3::new(1.8, 3.8, -3.2), 0.30, 1.7, 3),
        (Vec3::new(-0.5, 5.2, -5.0), 0.28, 3.1, 0),
        (Vec3::new(3.4, 2.2, -1.0), 0.36, 4.4, 1),
        (Vec3::new(-3.8, 4.1, -3.6), 0.31, 5.5, 2),
    ];
    for (pos, speed_y, phase, color_idx) in seeds {
        w.spawn((
            Transform(pose_at(pos)),
            SkyLantern {
                origin: pos,
                speed_y,
                phase,
                age_ticks: 0,
                color_idx,
            },
        ));
    }
}

pub fn launch_lantern(w: &mut World, at: Vec3, serial: u32) {
    let mut existing: Vec<(Entity, u32)> = Vec::new();
    w.query::<&SkyLantern>()
        .for_each_entity(|e, l| existing.push((e, l.age_ticks)));
    if existing.len() >= MAX_SKY_LANTERNS {
        if let Some((oldest, _)) = existing.iter().max_by_key(|(_, age)| *age) {
            let _ = w.despawn(*oldest);
        }
    }
    let clamped = Vec3::new(
        at.x.max(-10.0).min(10.0),
        at.y.max(0.9).min(4.0),
        at.z.max(-9.0).min(5.0),
    );
    w.spawn((
        Transform(pose_at(clamped)),
        SkyLantern {
            origin: clamped,
            speed_y: 0.36 + (serial % 4) as f32 * 0.05,
            phase: (serial as f32) * 1.13,
            age_ticks: 0,
            color_idx: (serial % 4) as u8,
        },
    ));
}

pub fn tick(w: &mut World, dt: f32) {
    let mut updates: Vec<(Entity, Vec3, u32)> = Vec::new();
    w.query::<(&Transform, &SkyLantern)>()
        .for_each_entity(|e, (tr, l)| {
            let age = l.age_ticks.wrapping_add(1);
            let t = age as f32 * dt + l.phase;
            let (s1, c1) = sin_cos(t * 0.85);
            let mut y = tr.0.translation.y + l.speed_y * dt;
            if y > 13.5 {
                y = 1.4;
            }
            let x = l.origin.x + s1 * 0.75;
            let z = l.origin.z + c1 * 0.55;
            updates.push((e, Vec3::new(x, y, z), age));
        });
    for (e, pos, age) in updates {
        if let Some(mut tr) = w.get_mut::<Transform>(e) {
            tr.0.translation = pos;
        }
        if let Some(mut l) = w.get_mut::<SkyLantern>(e) {
            l.age_ticks = age;
        }
    }
}

pub fn fog_for(tod_preset: u8, rays_on: bool, ticks: u64) -> AtmosphericFog {
    let mut fog = match tod_preset % 4 {
        // 0: Golden Dusk — deep cobalt zenith to tangerine horizon behind colonnade arches for dramatic god rays!
        0 => {
            let mut f = AtmosphericFog::golden_dusk();
            // Four degrees up and aimed through the arch left of centre, so the
            // shafts stream through the colonnade toward the camera.
            let d = norm3(Vec3::new(-0.15, 0.07, -0.986));
            f.sun = [d.x, d.y, d.z, 2.8];
            f.sun_colour = [1.0, 0.54, 0.18, 0.024];
            // Valley mist: dense at the flagstones, thin by the cornice. The
            // in-scatter toward a low sun is several times brighter than the
            // colonnade's shaded faces, so fog at eye height would flatten them.
            f.zenith_fog = [0.028, 0.055, 0.20, 0.008];
            f.horizon_fog = [0.82, 0.30, 0.11, 0.0];
            f.ground_fog = [0.05, 0.035, 0.03, 0.35];
            f.shafts = [1.6, 0.95, 0.80, 0.90];
            f.scatter = [1.25, 0.0, 1.0, 0.44];
            f
        }
        // 1: Starry Night — deep indigo sky with crisp stars & rich colored lantern GI bounce!
        1 => {
            let mut f = AtmosphericFog::starry_night();
            f.time_of_day = 0.05 + (ticks as f32) * 0.00025;
            f.zenith_fog[3] = 0.008;
            f
        }
        // 2: Crisp Dawn — pastel rose-gold sunrise streaming diagonally from the east.
        2 => {
            let mut f = AtmosphericFog::crisp_dawn();
            let d = norm3(Vec3::new(0.26, 0.155, -0.953));
            f.sun = [d.x, d.y, d.z, 2.7];
            f.shafts = [1.2, 0.95, 0.78, 0.90];
            f.zenith_fog[3] = 0.006;
            f.horizon_fog[3] = 0.0;
            f.ground_fog[3] = 0.35;
            f
        }
        // 3: Bright Afternoon — vivid azure sky & sunlit travertine.
        _ => {
            let mut f = AtmosphericFog::harbor_afternoon();
            let d = norm3(Vec3::new(-0.30, 0.56, -0.77));
            f.sun = [d.x, d.y, d.z, 3.4];
            f.shafts = [0.35, 0.92, 0.72, 0.85];
            f
        }
    };
    if !rays_on {
        fog.shafts[0] = 0.0;
    }
    fog
}

pub fn present_global(out: &mut GlobalOut<'_>, tod_preset: u8, ticks: u64) {
    let kit: Kit = kit_ids();
    let t = ticks as f32 / 60.0;
    let fog = fog_for(tod_preset, true, ticks);
    let to_sun = Vec3::new(fog.sun[0], fog.sun[1], fog.sun[2]);
    let is_night = (tod_preset % 4) == 1;

    // Direct sun / moonlight + hemisphere environment calibrated for dramatic golden dusk contrast.
    let sun_illum = if is_night { 0.18 } else { 2.4 };
    let sun_col = if is_night {
        [0.45, 0.60, 0.96]
    } else {
        [fog.sun_colour[0], fog.sun_colour[1], fog.sun_colour[2]]
    };
    let sun_dir = if is_night {
        norm3(Vec3::new(0.32, -0.58, 0.74))
    } else {
        -to_sun
    };
    out.instance("dusk_sun")
        .look(Sun::new(sun_dir, sun_illum).colour(sun_col).shadows(true));
    out.instance("dusk_fill").look(Fill {
        direction: norm3(Vec3::new(0.45, -0.42, 0.78)),
        colour: if is_night {
            [0.18, 0.28, 0.56]
        } else {
            [0.42, 0.58, 0.92]
        },
        illuminance: if is_night { 0.08 } else { 0.34 },
    });
    out.instance("dusk_env").look(Environment {
        zenith: [fog.zenith_fog[0], fog.zenith_fog[1], fog.zenith_fog[2]],
        horizon: [
            fog.horizon_fog[0] * 0.42,
            fog.horizon_fog[1] * 0.42,
            fog.horizon_fog[2] * 0.42,
        ],
        ground: [fog.ground_fog[0], fog.ground_fog[1], fog.ground_fog[2]],
        ambient: if is_night { 0.38 } else { 0.36 },
        sun_disc: 0.0,
        fog: Fog {
            density: 0.0,
            falloff: 0.0,
            base: 0.0,
        },
    });

    // Main terraced courtyard plinth
    out.instance("dusk_plaza")
        .look(Place(pose_box(
            Vec3::new(0.0, -0.35, -0.8),
            Vec3::new(26.0, 0.7, 22.0),
        )))
        .look(Solid::new(kit.block, kit.courtyard_stone));

    // Wet dark-slate reflecting basin in center foreground
    out.instance("dusk_basin_water")
        .look(Place(pose_box(
            Vec3::new(0.0, 0.02, -0.4),
            Vec3::new(8.6, 0.06, 5.4),
        )))
        .look(Solid::new(kit.block, kit.wet_slate));
    // Travertine raised rim around basin
    let rims: [(&str, Vec3, Vec3); 4] = [
        (
            "dusk_rim_n",
            Vec3::new(0.0, 0.14, -3.25),
            Vec3::new(9.2, 0.28, 0.34),
        ),
        (
            "dusk_rim_s",
            Vec3::new(0.0, 0.14, 2.45),
            Vec3::new(9.2, 0.28, 0.34),
        ),
        (
            "dusk_rim_w",
            Vec3::new(-4.45, 0.14, -0.4),
            Vec3::new(0.34, 0.28, 5.4),
        ),
        (
            "dusk_rim_e",
            Vec3::new(4.45, 0.14, -0.4),
            Vec3::new(0.34, 0.28, 5.4),
        ),
    ];
    for (name, pos, scale) in rims {
        out.instance(name)
            .look(Place(pose_box(pos, scale)))
            .look(Solid::new(kit.block, kit.travertine));
    }

    // Pierced sandstone colonnade (7 fluted columns + 6 semicircular arches directly facing the sun)
    let col_z = -4.6f32;
    for i in 0..7u32 {
        let x = -9.0 + (i as f32) * 3.0;
        out.instance(&Slot(10, i))
            .look(Place(pose_at(Vec3::new(x, 0.0, col_z))))
            .look(Solid::new(kit.column, kit.sandstone));
    }
    for i in 0..6u32 {
        let x = -7.5 + (i as f32) * 3.0;
        out.instance(&Slot(11, i))
            .look(Place(pose_at(Vec3::new(x, 4.55, col_z))))
            .look(Solid::new(kit.arch, kit.sandstone));
    }
    // Upper pierced stone cornice crown
    out.instance("dusk_cornice")
        .look(Place(pose_box(
            Vec3::new(0.0, 6.45, col_z),
            Vec3::new(19.4, 0.38, 1.15),
        )))
        .look(Solid::new(kit.block, kit.travertine));

    // Left & Right concave pale-travertine GI bounce alcoves facing forward/inward so both lanterns shine cleanly!
    let alcoves: [(f32, f32, u32); 2] = [(-7.2, 1.0, 0), (7.2, -1.0, 1)];
    for (ax, inward, idx) in alcoves {
        out.instance(&Slot(12, idx))
            .look(Place(pose_box(
                Vec3::new(ax, 2.3, -1.6),
                Vec3::new(0.6, 4.6, 4.2),
            )))
            .look(Solid::new(kit.block, kit.travertine));
        out.instance(&Slot(13, idx))
            .look(Place(pose_box(
                Vec3::new(ax + inward * 1.15, 2.3, -3.5),
                Vec3::new(2.3, 4.6, 0.55),
            )))
            .look(Solid::new(kit.block, kit.travertine));
        out.instance(&Slot(15, idx))
            .look(Place(pose_box(
                Vec3::new(ax + inward * 1.0, 4.82, -1.6),
                Vec3::new(2.7, 0.45, 4.6),
            )))
            .look(Solid::new(kit.block, kit.sandstone));
    }

    // Three large swaying hero lanterns casting vibrant colored GI bounce + clustered Lamps
    let lamp_gain = if is_night { 12.0 } else { 8.5 };
    let heroes: [(u32, Vec3, f32, exact_game_3d::MaterialId, [f32; 3]); 3] = [
        (
            0,
            Vec3::new(-5.7, 2.95, -1.4),
            0.0,
            kit.lantern_amber,
            [1.0, 0.52, 0.12],
        ),
        (
            1,
            Vec3::new(0.0, 3.65, -3.9),
            2.1,
            kit.lantern_teal,
            [0.12, 0.90, 0.86],
        ),
        (
            2,
            Vec3::new(5.7, 2.95, -1.4),
            4.2,
            kit.lantern_magenta,
            [0.98, 0.20, 0.58],
        ),
    ];
    for (idx, anchor, phase, mat, col) in heroes {
        let (sw, _) = sin_cos(t * 1.35 + phase);
        let pos = anchor + Vec3::new(sw * 0.24, 0.0, sw * 0.12);
        let tilt = Quat::from_axis_angle(Vec3::Z, sw * 0.12);
        out.instance(&Slot(16, idx))
            .look(Place(Pose {
                translation: pos,
                rotation: tilt,
                scale: Vec3::splat(1.38),
            }))
            .look(Solid::new(kit.lantern, mat))
            .look(Lamp::new(col, lamp_gain, 11.5));
        // Hanging bronze rod
        out.instance(&Slot(17, idx))
            .look(Place(pose_box(
                pos + Vec3::new(0.0, 0.95, 0.0),
                Vec3::new(0.05, 1.35, 0.05),
            )))
            .look(Solid::new(kit.block, kit.dark_iron));
    }

    // Framing Mediterranean cypresses & canyon boulders in background
    let trees: [(Vec3, f32); 6] = [
        (Vec3::new(-11.2, 0.0, -7.8), 1.15),
        (Vec3::new(-9.6, 0.0, -9.4), 0.95),
        (Vec3::new(10.8, 0.0, -7.6), 1.22),
        (Vec3::new(9.2, 0.0, -9.8), 0.92),
        (Vec3::new(-10.5, 0.0, 2.4), 1.05),
        (Vec3::new(10.6, 0.0, 2.8), 1.08),
    ];
    for (i, (pos, sc)) in trees.iter().enumerate() {
        out.instance(&Slot(18, i as u32))
            .look(Place(Pose {
                translation: *pos,
                rotation: Quat::IDENTITY,
                scale: Vec3::splat(*sc),
            }))
            .look(Solid::new(kit.cypress, kit.foliage_mat));
    }
    let rocks: [(Vec3, Vec3); 4] = [
        (Vec3::new(-14.0, 0.6, -12.0), Vec3::new(4.2, 3.2, 3.4)),
        (Vec3::new(14.5, 0.8, -11.5), Vec3::new(4.8, 3.6, 3.6)),
        (Vec3::new(-12.5, 0.1, -3.5), Vec3::new(2.2, 1.4, 2.2)),
        (Vec3::new(12.8, 0.1, -3.2), Vec3::new(2.4, 1.6, 2.0)),
    ];
    for (i, (pos, sc)) in rocks.iter().enumerate() {
        out.instance(&Slot(19, i as u32))
            .look(Place(pose_box(*pos, *sc)))
            .look(Solid::new(kit.boulder, kit.rock_mat));
    }

    // Floating golden dust motes drifting across the colonnade god rays
    let motes = Emitter3D {
        count: 72,
        start_tick: 0,
        seed: 12081,
        tick_hz: 60.0,
        life: [3.2, 6.0],
        spawn: SpawnShape::Box(Vec3::new(6.8, 2.4, 2.8)),
        velocity: Vec3::new(0.16, 0.20, 0.04),
        velocity_spread: 0.22,
        accel: Vec3::new(0.0, 0.02, 0.0),
        drag: 0.4,
        turbulence: 0.30,
        colour_start: [2.8, 1.6, 0.5, 0.0],
        colour_end: [2.4, 1.3, 0.4, 0.80],
        size: [0.036, 0.012],
        stretch: 1.0,
        shape: ParticleShape::Sparkle,
        blend: ParticleBlend::Additive,
        looping: true,
        world_space: true,
        fade_in: true,
    };
    out.instance("dusk_motes")
        .look(Place(pose_at(Vec3::new(0.0, 2.8, -2.8))))
        .look(motes);
}

pub fn present_entities(read: &Read, p: &mut Present) {
    let kit: Kit = kit_ids();
    // Drifting sky lanterns (each glows & casts warm GI bounce)
    p.each::<SkyLantern>(read, |_e, l, out| {
        let mat = match l.color_idx % 4 {
            0 => kit.lantern_sky,
            1 => kit.lantern_teal,
            2 => kit.lantern_magenta,
            _ => kit.lantern_amber,
        };
        let lamp_col = match l.color_idx % 4 {
            0 => [1.0, 0.64, 0.22],
            1 => [0.20, 0.92, 0.88],
            2 => [0.96, 0.28, 0.64],
            _ => [1.0, 0.56, 0.16],
        };
        out.look(Solid::new(kit.lantern, mat))
            .look(Lamp::new(lamp_col, 4.5, 7.5));
    });
}

pub fn post(view: &mut ViewTick, tod_preset: u8, gi_on: bool, rays_on: bool, ticks: u64) {
    view.post(AmbientOcclusion::medium());
    view.post(fog_for(tod_preset, rays_on, ticks));
    if gi_on {
        view.post(if (tod_preset % 4) == 1 {
            RadianceCascades {
                intensity: 1.10,
                radius_px: 220.0,
                emissive_boost: 0.95,
                sky_bounce: 0.14,
                falloff: 1.15,
            }
        } else {
            RadianceCascades {
                intensity: 0.78,
                radius_px: 190.0,
                emissive_boost: 0.72,
                sky_bounce: 0.16,
                falloff: 1.20,
            }
        });
    }
    view.post(Bloom {
        threshold: 1.45,
        intensity: 0.24,
        radius: 2.0,
    });
    view.post(AgxToneMap {
        exposure: -1.10,
        contrast: 1.24,
        saturation: 1.32,
        punch: 0.40,
    });
}
