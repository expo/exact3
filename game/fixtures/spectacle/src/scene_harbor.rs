//! Showstopper II — Storm Harbor (LLP 1208.006):
//! Sculpted bathymetric shoal & cobalt trench, radial 4-wave Gerstner water with
//! Beer-Lambert absorption, Voronoi caustics, shoreline/crest foam & GGX glitter,
//! curved timber pier, sweeping headland lighthouse, and deterministic buoyant props.

use crate::shapes::{kit_ids, Kit, Slot};
use exact_game_3d::{
    Emitter3D, Environment, Fill, Fog, Lamp, ParticleBlend, ParticleShape, Solid, SpawnShape, Sun,
};
use exact_game_atmosphere::{AgxToneMap, AtmosphericFog};
use exact_game_core::math::{sin_cos, sqrt, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_physics_3d::{
    spawn_body, BodyDef, BodyMass, BodyShape, Motion, Shape as PhysShape, Velocity3D,
};
use exact_game_post::{AmbientOcclusion, Bloom, ViewPost};
use exact_game_render_core::Place;
use exact_game_water::WaterSurface;
use exact_game_water_physics::{step_buoyancy, Buoyant};

const MAX_CARGO: usize = 16;
const MAX_SPLASHES: usize = 8;

/// Prop visual kind for buoyant rigid bodies in Scene 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum HarborPropKind {
    Crate,
    Barrel,
    Buoy,
    Raft,
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct HarborProp {
    pub kind: HarborPropKind,
    pub serial: u32,
    pub splashed: bool,
}

/// Ephemeral water splash particle burst marker.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct SplashBurst {
    pub start_tick: u64,
    pub seed: u32,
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

/// Computes the unit-HDR `AtmosphericFog` for a continuous sea blend (`0 = Calm`, `1 = Swell`, `2 = Storm`).
pub fn harbor_fog(sea_blend: f32) -> AtmosphericFog {
    let b = sea_blend.max(0.0).min(2.0);
    let clear = AtmosphericFog::harbor_afternoon();
    let storm = AtmosphericFog::storm_overcast();
    let t = (b - 0.6).max(0.0).min(1.4) / 1.4;
    let mix = |a: f32, c: f32| a + (c - a) * t;
    let sun_dir = norm3(Vec3::new(
        mix(0.40, 0.25),
        mix(0.44, 0.28),
        mix(-0.80, -0.92),
    ));
    AtmosphericFog {
        sun: [sun_dir.x, sun_dir.y, sun_dir.z, mix(3.6, 1.7)],
        sun_colour: [
            mix(clear.sun_colour[0], storm.sun_colour[0]),
            mix(clear.sun_colour[1], storm.sun_colour[1]),
            mix(clear.sun_colour[2], storm.sun_colour[2]),
            0.020,
        ],
        zenith_fog: [
            mix(clear.zenith_fog[0], storm.zenith_fog[0]),
            mix(clear.zenith_fog[1], storm.zenith_fog[1]),
            mix(clear.zenith_fog[2], storm.zenith_fog[2]),
            mix(0.0028, 0.0085),
        ],
        horizon_fog: [
            mix(clear.horizon_fog[0], storm.horizon_fog[0]),
            mix(clear.horizon_fog[1], storm.horizon_fog[1]),
            mix(clear.horizon_fog[2], storm.horizon_fog[2]),
            mix(0.5, 1.5),
        ],
        ground_fog: [
            mix(clear.ground_fog[0], storm.ground_fog[0]),
            mix(clear.ground_fog[1], storm.ground_fog[1]),
            mix(clear.ground_fog[2], storm.ground_fog[2]),
            0.06,
        ],
        shafts: [mix(0.28, 0.14), 0.92, 0.72, 0.88],
        scatter: [mix(0.32, 0.12), 0.0, mix(0.85, 0.55), 0.52],
        clock: [0.55, 0.0, 0.0, 0.0],
    }
}

/// Constructs a unit-HDR `WaterSurface` matching `harbor_fog(sea_blend)` 1:1.
pub fn water_surface(sea_blend: f32) -> WaterSurface {
    let b = sea_blend.max(0.0).min(2.0);
    let mut surface = if b <= 1.0 {
        WaterSurface::blend(&WaterSurface::calm_cove(), &WaterSurface::harbor_swell(), b)
    } else {
        WaterSurface::blend(
            &WaterSurface::harbor_swell(),
            &WaterSurface::storm_sea(),
            b - 1.0,
        )
    };
    let fog = harbor_fog(b);
    surface.sun_dir = [fog.sun[0], fog.sun[1], fog.sun[2]];
    let sun_scale = fog.sun[3] * 1.45;
    surface.sun_colour = [
        fog.sun_colour[0] * sun_scale,
        fog.sun_colour[1] * sun_scale,
        fog.sun_colour[2] * sun_scale,
    ];
    surface.sky_zenith = [fog.zenith_fog[0], fog.zenith_fog[1], fog.zenith_fog[2]];
    surface.sky_horizon = [fog.horizon_fog[0], fog.horizon_fog[1], fog.horizon_fog[2]];
    surface
}

fn spawn_splash(w: &mut World, pos: Vec3, tick: u64, seed: u32) {
    let mut existing: Vec<(Entity, u64)> = Vec::new();
    w.query::<&SplashBurst>()
        .for_each_entity(|e, s| existing.push((e, s.start_tick)));
    if existing.len() >= MAX_SPLASHES {
        if let Some((oldest, _)) = existing.iter().min_by_key(|(_, st)| *st) {
            let _ = w.despawn(*oldest);
        }
    }
    w.spawn((
        Transform(pose_at(Vec3::new(pos.x, 0.08, pos.z))),
        SplashBurst {
            start_tick: tick,
            seed,
        },
    ));
}

pub fn drop_cargo(w: &mut World, at: Vec3, serial: u32) {
    // Evict oldest dropped crate/barrel when cargo pool is full (never evict buoys/raft).
    let mut cargo: Vec<(Entity, u32)> = Vec::new();
    w.query::<&HarborProp>().for_each_entity(|e, p| {
        if matches!(p.kind, HarborPropKind::Crate | HarborPropKind::Barrel) {
            cargo.push((e, p.serial));
        }
    });
    if cargo.len() >= MAX_CARGO {
        if let Some((oldest, _)) = cargo.iter().min_by_key(|(_, s)| *s) {
            let _ = w.despawn(*oldest);
        }
    }
    let kind = if serial.is_multiple_of(3) {
        HarborPropKind::Barrel
    } else {
        HarborPropKind::Crate
    };
    let half = match kind {
        HarborPropKind::Barrel => Vec3::new(0.40, 0.52, 0.40),
        _ => Vec3::splat(0.50),
    };
    let spawn_pos = Vec3::new(
        at.x.max(-10.0).min(10.0),
        at.y.max(2.6).min(6.0),
        at.z.max(-10.0).min(5.5),
    );
    let mut def = BodyDef::new(Motion::Dynamic, pose_at(spawn_pos));
    def.mass = BodyMass::Density(0.46);
    if let Ok(e) = spawn_body(w, def, &[BodyShape::new(PhysShape::Box { half })]) {
        let mut buoy = Buoyant::box_probes(half, 0.46);
        buoy.linear_drag = 4.2;
        buoy.angular_drag = 3.2;
        w.insert(e, buoy);
        w.insert(
            e,
            HarborProp {
                kind,
                serial,
                splashed: false,
            },
        );
        // Gentle spin on drop for tactile liveliness
        let spin = sin_cos((serial as f32) * 1.7).0;
        exact_game_physics_3d::set(
            w,
            e,
            Velocity3D {
                linear: [spin * 0.4, -1.8, 0.0],
                angular: [0.6, spin * 1.2, -0.5],
                ..Velocity3D::default()
            },
        );
    }
}

pub fn setup(w: &mut World) {
    // Seabed floor guard collider at y = -4.5 so sunken debris stays bounded
    let floor_def = BodyDef::new(Motion::Static, pose_at(Vec3::new(0.0, -5.0, 0.0)));
    let _ = spawn_body(
        w,
        floor_def,
        &[BodyShape::new(PhysShape::Box {
            half: Vec3::new(40.0, 0.5, 40.0),
        })],
    );

    // Floating lantern timber raft in foreground turquoise lagoon
    let raft_half = Vec3::new(1.35, 0.18, 0.95);
    let mut raft_def = BodyDef::new(Motion::Dynamic, pose_at(Vec3::new(-1.8, 0.25, -0.6)));
    raft_def.mass = BodyMass::Density(0.36);
    if let Ok(e) = spawn_body(
        w,
        raft_def,
        &[BodyShape::new(PhysShape::Box { half: raft_half })],
    ) {
        w.insert(e, Buoyant::raft_probes(raft_half, 0.36));
        w.insert(
            e,
            HarborProp {
                kind: HarborPropKind::Raft,
                serial: 0,
                splashed: true,
            },
        );
    }

    // Two striped maritime bell buoys marking the harbor channel
    for (idx, pos) in [Vec3::new(-5.4, 0.25, -3.2), Vec3::new(4.6, 0.25, -4.4)]
        .iter()
        .enumerate()
    {
        let half = Vec3::new(0.55, 0.55, 0.55);
        let mut def = BodyDef::new(Motion::Dynamic, pose_at(*pos));
        def.mass = BodyMass::Density(0.42);
        if let Ok(e) = spawn_body(w, def, &[BodyShape::new(PhysShape::Box { half })]) {
            w.insert(e, Buoyant::box_probes(half, 0.42));
            w.insert(
                e,
                HarborProp {
                    kind: HarborPropKind::Buoy,
                    serial: idx as u32 + 1,
                    splashed: true,
                },
            );
        }
    }

    // Floating wooden crates & barrels already riding the harbor swell
    let initial: [(HarborPropKind, Vec3, u32); 5] = [
        (HarborPropKind::Crate, Vec3::new(1.9, 0.35, -1.2), 10),
        (HarborPropKind::Crate, Vec3::new(3.3, 0.35, 0.4), 11),
        (HarborPropKind::Barrel, Vec3::new(-3.6, 0.30, 1.4), 12),
        (HarborPropKind::Barrel, Vec3::new(0.5, 0.30, -3.5), 13),
        (HarborPropKind::Crate, Vec3::new(-0.8, 0.35, -4.2), 14),
    ];
    for (kind, pos, serial) in initial {
        let half = match kind {
            HarborPropKind::Barrel => Vec3::new(0.40, 0.52, 0.40),
            _ => Vec3::splat(0.50),
        };
        let mut def = BodyDef::new(Motion::Dynamic, pose_at(pos));
        def.mass = BodyMass::Density(0.46);
        if let Ok(e) = spawn_body(w, def, &[BodyShape::new(PhysShape::Box { half })]) {
            w.insert(e, Buoyant::box_probes(half, 0.46));
            w.insert(
                e,
                HarborProp {
                    kind,
                    serial,
                    splashed: true,
                },
            );
        }
    }
}

pub fn tick(w: &mut World, sea_blend: f32, scene_ticks: u64, total_ticks: u64, dt: f32) {
    // Immediate first-2-seconds delight: auto-drop 2 crates off the pier crane into the water!
    if scene_ticks == 15 {
        drop_cargo(w, Vec3::new(1.2, 3.8, 1.2), 101);
    } else if scene_ticks == 50 {
        drop_cargo(w, Vec3::new(-0.4, 4.1, 0.8), 102);
    }

    let surface = water_surface(sea_blend);
    let time_s = total_ticks as f32 * dt;
    step_buoyancy(w, &surface, time_s, dt);
    let _ = exact_game_physics_3d::step(w);

    // Detect newly dropped cargo hitting the waterline -> trigger crisp whitewater splash burst!
    let mut newly_splashed: Vec<(Entity, Vec3, u32)> = Vec::new();
    w.query::<(&Transform, &HarborProp)>()
        .for_each_entity(|e, (tr, p)| {
            if !p.splashed && tr.0.translation.y <= 0.35 {
                newly_splashed.push((e, tr.0.translation, p.serial));
            }
        });
    for (e, pos, serial) in newly_splashed {
        if let Some(mut p) = w.get_mut::<HarborProp>(e) {
            p.splashed = true;
        }
        spawn_splash(w, pos, total_ticks, 700 + serial);
    }
}

pub fn present_global(out: &mut GlobalOut<'_>, sea_blend: f32, ticks: u64) {
    let kit: Kit = kit_ids();
    let fog = harbor_fog(sea_blend);
    let to_sun = Vec3::new(fog.sun[0], fog.sun[1], fog.sun[2]);
    let t = ticks as f32 / 60.0;

    out.instance("harbor_sun").look(
        Sun::new(-to_sun, fog.sun[3] * 1.15)
            .colour([fog.sun_colour[0], fog.sun_colour[1], fog.sun_colour[2]])
            .shadows(true),
    );
    out.instance("harbor_fill").look(Fill {
        direction: norm3(Vec3::new(-0.4, -0.5, 0.7)),
        colour: [0.65, 0.82, 1.0],
        illuminance: 0.72,
    });
    out.instance("harbor_env").look(Environment {
        zenith: [fog.zenith_fog[0], fog.zenith_fog[1], fog.zenith_fog[2]],
        horizon: [
            fog.horizon_fog[0] * 0.85,
            fog.horizon_fog[1] * 0.85,
            fog.horizon_fog[2] * 0.85,
        ],
        ground: [0.18, 0.24, 0.28],
        ambient: 1.0,
        sun_disc: 0.0,
        fog: Fog {
            density: 0.0,
            falloff: 0.0,
            base: 0.0,
        },
    });

    // Sculpted bathymetric harbor seabed (beach -> turquoise shoal -> deep cobalt trench)
    out.instance("harbor_seabed")
        .look(Place(Pose::IDENTITY))
        .look(Solid::new(kit.seabed, kit.seabed_mat));

    // Stylized physical Gerstner ocean water surface
    out.instance("harbor_ocean")
        .look(Place(Pose::IDENTITY))
        .look(water_surface(sea_blend));

    // Timber pier deck + pilings jutting out from sandy shore into the turquoise shoal
    out.instance("pier_deck")
        .look(Place(pose_box(
            Vec3::new(1.0, 1.15, 5.2),
            Vec3::new(3.2, 0.22, 6.8),
        )))
        .look(Solid::new(kit.block, kit.timber));
    out.instance("pier_head")
        .look(Place(pose_box(
            Vec3::new(0.2, 1.15, 2.0),
            Vec3::new(4.8, 0.22, 2.2),
        )))
        .look(Solid::new(kit.block, kit.timber));
    let pilings: [(f32, f32); 8] = [
        (-0.4, 8.2),
        (2.4, 8.2),
        (-0.4, 5.2),
        (2.4, 5.2),
        (-1.8, 1.2),
        (2.4, 1.2),
        (-1.8, 2.8),
        (2.4, 2.8),
    ];
    for (i, (px, pz)) in pilings.iter().enumerate() {
        out.instance(&Slot(20, i as u32))
            .look(Place(pose_box(
                Vec3::new(*px, 0.25, *pz),
                Vec3::new(0.32, 3.6, 0.32),
            )))
            .look(Solid::new(kit.block, kit.timber));
    }
    // Warm pier lantern post
    out.instance("pier_lamp_post")
        .look(Place(pose_box(
            Vec3::new(-1.8, 2.35, 1.2),
            Vec3::new(0.14, 2.2, 0.14),
        )))
        .look(Solid::new(kit.block, kit.dark_iron));
    out.instance("pier_lamp")
        .look(Place(Pose {
            translation: Vec3::new(-1.8, 3.45, 1.2),
            rotation: Quat::IDENTITY,
            scale: Vec3::splat(0.75),
        }))
        .look(Solid::new(kit.lantern, kit.lantern_amber))
        .look(Lamp::new([1.0, 0.65, 0.24], 6.5, 9.0));

    // Headland rocky island + banded red/white lighthouse + rotating beacon
    let head_pos = Vec3::new(-13.8, 1.55, -6.4);
    out.instance("harbor_lighthouse")
        .look(Place(Pose {
            translation: head_pos,
            rotation: Quat::IDENTITY,
            scale: Vec3::splat(0.76),
        }))
        .look(Solid::new(kit.lighthouse, kit.seabed_mat));
    let (bs, bc) = sin_cos(t * 1.15);
    let beacon_pos = head_pos + Vec3::new(bs * 0.45, 7.50, bc * 0.45);
    out.instance("harbor_beacon")
        .look(Place(Pose {
            translation: beacon_pos,
            rotation: Quat::IDENTITY,
            scale: Vec3::splat(1.05),
        }))
        .look(Solid::new(kit.sphere, kit.beacon_glow))
        .look(Lamp::new([1.0, 0.90, 0.62], 14.0, 24.0));

    // Breakwater jetty boulders on the right (shoreline foam hugs every boulder!)
    let boulders: [(Vec3, Vec3); 6] = [
        (Vec3::new(9.2, 0.2, 2.4), Vec3::new(2.6, 1.8, 2.4)),
        (Vec3::new(11.4, 0.4, 0.4), Vec3::new(3.1, 2.2, 2.8)),
        (Vec3::new(13.2, 0.1, -1.8), Vec3::new(2.8, 1.9, 2.6)),
        (Vec3::new(14.5, -0.1, -4.0), Vec3::new(2.4, 1.5, 2.3)),
        (Vec3::new(-11.4, 0.3, -4.8), Vec3::new(2.8, 2.0, 2.5)),
        (Vec3::new(-16.5, 1.2, -8.0), Vec3::new(3.8, 2.6, 3.4)),
    ];
    for (i, (pos, sc)) in boulders.iter().enumerate() {
        out.instance(&Slot(21, i as u32))
            .look(Place(pose_box(*pos, *sc)))
            .look(Solid::new(kit.boulder, kit.rock_mat));
    }

    // Coastal pines on the lighthouse headland
    for (i, pos) in [
        Vec3::new(-11.8, 1.4, -7.8),
        Vec3::new(-16.0, 1.9, -4.6),
        Vec3::new(11.8, 1.2, 5.8),
    ]
    .iter()
    .enumerate()
    {
        out.instance(&Slot(22, i as u32))
            .look(Place(pose_at(*pos)))
            .look(Solid::new(kit.cypress, kit.foliage_mat));
    }
}

pub fn present_entities(read: &Read, p: &mut Present) {
    let kit: Kit = kit_ids();
    // Buoyant dynamic rigid bodies riding the exact Gerstner waves
    p.each::<HarborProp>(read, |e, prop, out| match prop.kind {
        HarborPropKind::Crate => {
            out.look(Solid::new(kit.crate_box, kit.seabed_mat));
        }
        HarborPropKind::Barrel => {
            out.look(Solid::new(kit.barrel, kit.timber));
        }
        HarborPropKind::Buoy => {
            out.look(Solid::new(kit.buoy, kit.seabed_mat));
            if let Some(tr) = read.get::<Transform>(e) {
                let top = tr.0.compose(pose_at(Vec3::new(0.0, 1.38, 0.0)));
                out.instance("buoy_light")
                    .look(Place(Pose {
                        translation: top.translation,
                        rotation: top.rotation,
                        scale: Vec3::splat(0.32),
                    }))
                    .look(Solid::new(kit.sphere, kit.lantern_amber))
                    .look(Lamp::new([1.0, 0.60, 0.18], 3.5, 6.0));
            }
        }
        HarborPropKind::Raft => {
            if let Some(tr) = read.get::<Transform>(e) {
                let deck_pose =
                    tr.0.compose(pose_box(Vec3::ZERO, Vec3::new(2.7, 0.30, 1.9)));
                out.instance("raft_deck")
                    .look(Place(deck_pose))
                    .look(Solid::new(kit.block, kit.timber));
                let mast_pose = tr.0.compose(pose_box(
                    Vec3::new(0.0, 0.95, 0.0),
                    Vec3::new(0.10, 1.6, 0.10),
                ));
                out.instance("raft_mast")
                    .look(Place(mast_pose))
                    .look(Solid::new(kit.block, kit.dark_iron));
                let lamp_pose = tr.0.compose(pose_at(Vec3::new(0.0, 1.65, 0.0)));
                out.instance("raft_lamp")
                    .look(Place(Pose {
                        translation: lamp_pose.translation,
                        rotation: lamp_pose.rotation,
                        scale: Vec3::splat(0.75),
                    }))
                    .look(Solid::new(kit.lantern, kit.lantern_sky))
                    .look(Lamp::new([1.0, 0.68, 0.25], 6.0, 8.5));
            }
        }
    });

    // Whitewater splash spray particle bursts
    p.each::<SplashBurst>(read, |_e, s, out| {
        out.look(Emitter3D {
            count: 42,
            start_tick: s.start_tick,
            seed: s.seed,
            tick_hz: 60.0,
            life: [0.45, 0.95],
            spawn: SpawnShape::Sphere(0.55),
            velocity: Vec3::new(0.0, 4.4, 0.0),
            velocity_spread: 2.8,
            accel: Vec3::new(0.0, -9.8, 0.0),
            drag: 0.85,
            turbulence: 0.4,
            colour_start: [1.35, 1.48, 1.55, 0.95],
            colour_end: [0.95, 1.15, 1.28, 0.0],
            size: [0.22, 0.06],
            stretch: 1.5,
            shape: ParticleShape::Droplet,
            blend: ParticleBlend::Alpha,
            looping: false,
            world_space: true,
            fade_in: false,
        });
    });
}

pub fn post(view: &mut ViewTick, sea_blend: f32) {
    view.post(AmbientOcclusion::medium());
    view.post(harbor_fog(sea_blend));
    view.post(Bloom {
        threshold: 1.40,
        intensity: 0.24,
        radius: 2.0,
    });
    view.post(AgxToneMap {
        exposure: -0.58,
        contrast: 1.20,
        saturation: 1.30,
        punch: 0.36,
    });
}
