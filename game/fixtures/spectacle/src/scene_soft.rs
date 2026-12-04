//! Showstopper IV — Wind Pavilion (LLP 1208.008):
//! Tiered crimson-lacquer & stone pagoda pavilion with 4 fluttering swallowtail
//! silk banners, 2 swinging braided XPBD ropes carrying glowing dynamic lanterns,
//! and translucent volume-preserving squishy tetrahedral jelly cushions bouncing
//! on stepped stone pedestals.

use crate::shapes::{kit_ids, Kit, Slot};
use exact_game_3d::{
    Emitter3D, Environment, Fill, Fog, Lamp, ParticleBlend, ParticleShape, Solid, SpawnShape, Sun,
};
use exact_game_atmosphere::{AgxToneMap, AtmosphericFog};
use exact_game_core::math::{sqrt, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{AmbientOcclusion, Bloom, ViewPost};
use exact_game_render_core::Place;
use exact_game_soft::{
    step as step_soft, BannerSpec, JellySpec, RopeSpec, SoftBodyId, SoftLighting, SoftSceneLook,
    SoftWorld,
};

/// Saved entity IDs of the Pavilion's soft-body showcase pieces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct PavilionSoft {
    pub banners: [u32; 4],
    pub ropes: [u32; 2],
    pub gust_start_tick: u64,
    pub gust_seed: u32,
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

pub fn pavilion_fog() -> AtmosphericFog {
    let mut f = AtmosphericFog::crisp_dawn();
    let d = norm3(Vec3::new(-0.48, 0.36, -0.80));
    f.sun = [d.x, d.y, d.z, 2.6];
    f.sun_colour = [1.0, 0.78, 0.56, 0.020];
    f.zenith_fog = [0.055, 0.14, 0.44, 0.014];
    f.horizon_fog = [0.74, 0.44, 0.32, 1.0];
    // Mist thick on the plaza far off and thin at the pavilion.
    f.ground_fog = [0.10, 0.08, 0.07, 0.2];
    f.shafts = [0.36, 0.93, 0.74, 0.84];
    f
}

pub fn setup(w: &mut World) {
    let mut soft = SoftWorld::new();
    soft.set_floor_y(0.0);
    // Stepped courtyard stone pedestals for jellies to land, squash, and rebound on!
    soft.add_box(Vec3::new(-2.2, 0.0, -1.9), Vec3::new(2.2, 0.60, 2.5));
    soft.add_box(Vec3::new(-1.35, 0.60, -1.05), Vec3::new(1.35, 1.04, 1.65));
    soft.add_box(Vec3::new(-0.68, 1.04, -0.38), Vec3::new(0.68, 1.44, 0.98));
    // A breeze the banners ripple in rather than stand out flat on; a gust
    // still streams them.
    soft.set_wind(norm3(Vec3::new(1.0, 0.08, 0.28)), 2.4);

    // 4 swallowtail silk pennants with woven gold trim hanging from the pagoda
    // eaves: three along the back, where the breeze runs along them, and one
    // off the downwind side, where it streams clear of the pavilion. The cloth
    // does not collide with the columns, so none hangs upwind of them.
    let banner_specs = [
        BannerSpec {
            top_left: Vec3::new(-2.0, 4.75, -2.55),
            top_right: Vec3::new(-0.85, 4.75, -2.55),
            height: 2.70,
            color: [0.82, 0.12, 0.18, 1.0], // Royal crimson
            trim_color: [0.95, 0.76, 0.28, 1.0],
            ..BannerSpec::default()
        },
        BannerSpec {
            top_left: Vec3::new(2.45, 4.75, -1.6),
            top_right: Vec3::new(2.45, 4.75, -0.25),
            height: 2.85,
            color: [0.12, 0.36, 0.78, 1.0], // Deep sapphire
            trim_color: [0.95, 0.78, 0.32, 1.0],
            ..BannerSpec::default()
        },
        BannerSpec {
            top_left: Vec3::new(-0.575, 4.75, -2.55),
            top_right: Vec3::new(0.575, 4.75, -2.55),
            height: 2.70,
            color: [0.10, 0.58, 0.44, 1.0], // Jade emerald
            trim_color: [0.95, 0.80, 0.34, 1.0],
            ..BannerSpec::default()
        },
        BannerSpec {
            top_left: Vec3::new(0.85, 4.75, -2.55),
            top_right: Vec3::new(2.0, 4.75, -2.55),
            height: 2.70,
            color: [0.92, 0.56, 0.12, 1.0], // Saffron gold
            trim_color: [0.98, 0.88, 0.46, 1.0],
            ..BannerSpec::default()
        },
    ];
    let mut banners = [0u32; 4];
    for (i, spec) in banner_specs.into_iter().enumerate() {
        banners[i] = soft.spawn_banner(&spec).0;
    }

    // 2 braided XPBD ropes suspended across the pavilion beams with swinging midpoint lanterns
    let r0 = soft.spawn_rope(&RopeSpec {
        start: Vec3::new(-2.2, 4.65, 2.0),
        end: Vec3::new(2.2, 4.65, 2.0),
        segments: 14,
        sag: 0.75,
        half_width: 0.045,
        color: [0.64, 0.48, 0.28, 1.0],
        trim_color: [0.92, 0.76, 0.36, 1.0],
        ..RopeSpec::default()
    });
    let r1 = soft.spawn_rope(&RopeSpec {
        start: Vec3::new(-2.2, 4.65, -2.0),
        end: Vec3::new(2.2, 4.65, 2.0),
        segments: 14,
        sag: 0.85,
        half_width: 0.042,
        color: [0.62, 0.44, 0.26, 1.0],
        trim_color: [0.92, 0.76, 0.36, 1.0],
        ..RopeSpec::default()
    });
    // Gentle initial cross-pluck so the rope lanterns sway alive on frame 1
    soft.pluck(r0, Vec3::new(0.0, 3.8, 2.0), Vec3::new(1.4, 0.0, 1.8), 1.6);
    soft.pluck(r1, Vec3::new(0.0, 3.8, 0.0), Vec3::new(-1.5, 0.0, 1.2), 1.6);

    // 2 translucent squishy jellies starting right above the lower pedestals (3rd auto-drops at t=0.5s!)
    soft.spawn_jelly(&JellySpec {
        center: Vec3::new(-1.15, 1.55, 0.95),
        half_extent: 0.46,
        color: [0.12, 0.86, 0.92, 1.0], // Cyan glass jelly
        trim_color: [0.76, 0.98, 1.0, 1.0],
        ..JellySpec::default()
    });
    soft.spawn_jelly(&JellySpec {
        center: Vec3::new(1.15, 1.95, 0.85),
        half_extent: 0.46,
        color: [0.98, 0.68, 0.16, 1.0], // Warm amber honey jelly
        trim_color: [1.0, 0.94, 0.66, 1.0],
        ..JellySpec::default()
    });

    w.insert_resource(soft);
    w.insert_resource(PavilionSoft {
        banners,
        ropes: [r0.0, r1.0],
        gust_start_tick: 0,
        gust_seed: 1,
    });
}

pub fn drop_new_jelly(w: &mut World, at: Vec3, serial: u32) {
    let palette: [([f32; 4], [f32; 4]); 4] = [
        ([0.98, 0.32, 0.44, 1.0], [1.0, 0.78, 0.84, 1.0]), // Coral rose
        ([0.14, 0.88, 0.94, 1.0], [0.76, 0.98, 1.0, 1.0]), // Electric cyan
        ([0.98, 0.70, 0.16, 1.0], [1.0, 0.95, 0.64, 1.0]), // Golden amber
        ([0.62, 0.36, 0.96, 1.0], [0.88, 0.78, 1.0, 1.0]), // Amethyst
    ];
    let (color, trim_color) = palette[(serial as usize) % palette.len()];
    let center = Vec3::new(
        at.x.max(-2.0).min(2.0),
        at.y.max(3.2).min(4.8),
        at.z.max(-1.6).min(2.2),
    );
    w.resource_mut::<SoftWorld>().drop_jelly_spec(
        &JellySpec {
            center,
            half_extent: 0.47,
            color,
            trim_color,
            ..JellySpec::default()
        },
        6,
    );
}

pub fn trigger_wind_gust(w: &mut World, total_ticks: u64) {
    let seed = {
        let mut pav = w.resource_mut::<PavilionSoft>();
        pav.gust_start_tick = total_ticks;
        pav.gust_seed = pav.gust_seed.wrapping_add(1);
        pav.gust_seed
    };
    let dir = if seed.is_multiple_of(2) {
        norm3(Vec3::new(1.0, 0.12, 0.36))
    } else {
        norm3(Vec3::new(1.0, 0.10, -0.32))
    };
    w.resource_mut::<SoftWorld>().trigger_gust(dir, 14.5, 90);
}

pub fn pluck_at(w: &mut World, hit_pos: Vec3, ray_dir: Vec3) -> bool {
    let pav = *w.resource::<PavilionSoft>();
    let impulse = Vec3::new(ray_dir.x * 6.5, 1.8, ray_dir.z * 6.5);
    let mut soft = w.resource_mut::<SoftWorld>();
    // Check if the ray passed close to any banner or rope anchor; pluck closest soft body.
    let mut plucked = false;
    for raw_id in pav.banners.iter().chain(pav.ropes.iter()) {
        if *raw_id != 0 && soft.pluck(SoftBodyId(*raw_id), hit_pos, impulse, 2.2) {
            plucked = true;
        }
    }
    plucked
}

pub fn tick(w: &mut World, scene_ticks: u64, dt: f32) {
    // Immediate first-2-seconds delight: drop vivid coral jelly onto the top pedestal at t = 0.5 s!
    if scene_ticks == 30 {
        drop_new_jelly(w, Vec3::new(0.0, 3.85, 0.32), 0);
    }
    step_soft(w, dt);
}

pub fn present_global(read: &Read, out: &mut GlobalOut<'_>) {
    let kit: Kit = kit_ids();
    let fog = pavilion_fog();
    let to_sun = Vec3::new(fog.sun[0], fog.sun[1], fog.sun[2]);
    let soft_world = read.resource::<SoftWorld>();
    let pav = *read.resource::<PavilionSoft>();
    let sun_col = [fog.sun_colour[0], fog.sun_colour[1], fog.sun_colour[2]];
    let zenith = [fog.zenith_fog[0], fog.zenith_fog[1], fog.zenith_fog[2]];
    let horizon = [
        fog.horizon_fog[0] * 0.85,
        fog.horizon_fog[1] * 0.85,
        fog.horizon_fog[2] * 0.85,
    ];
    let ground = [0.22, 0.19, 0.16];

    out.instance("pav_sun")
        .look(Sun::new(-to_sun, 2.6).colour(sun_col).shadows(true));
    out.instance("pav_fill").look(Fill {
        direction: norm3(Vec3::new(0.5, -0.45, 0.72)),
        colour: [0.60, 0.74, 0.96],
        illuminance: 0.45,
    });
    out.instance("pav_env").look(Environment {
        zenith,
        horizon: [horizon[0] * 0.52, horizon[1] * 0.52, horizon[2] * 0.52],
        ground,
        ambient: 0.42,
        sun_disc: 0.0,
        fog: Fog {
            density: 0.0,
            falloff: 0.0,
            base: 0.0,
        },
    });

    // Soft-body scene snapshot & matching linear unit-HDR lighting
    out.instance("pav_soft_scene")
        .look(SoftSceneLook::from_world(&soft_world));
    out.instance("pav_soft_light").look(
        SoftLighting::day()
            .sun(-to_sun, sun_col, 2.8)
            .fill(norm3(Vec3::new(0.5, -0.45, 0.72)), [0.60, 0.74, 0.96], 0.52)
            .sky(
                zenith,
                [horizon[0] * 0.52, horizon[1] * 0.52, horizon[2] * 0.52],
                ground,
                0.48,
            )
            .fog(0.0, 0.0, 0.0),
    );

    // Stone courtyard plaza, running out to where the mist takes it.
    out.instance("pav_plaza")
        .look(Place(pose_box(
            Vec3::new(0.0, -0.35, 0.0),
            Vec3::new(240.0, 0.7, 240.0),
        )))
        .look(Solid::new(kit.block, kit.courtyard_stone));

    // 3 stepped stone pedestals matching SoftWorld static boxes 1:1!
    out.instance("pav_step_0")
        .look(Place(pose_box(
            Vec3::new(0.0, 0.30, 0.3),
            Vec3::new(4.4, 0.60, 4.4),
        )))
        .look(Solid::new(kit.block, kit.travertine));
    out.instance("pav_step_1")
        .look(Place(pose_box(
            Vec3::new(0.0, 0.82, 0.3),
            Vec3::new(2.7, 0.44, 2.7),
        )))
        .look(Solid::new(kit.block, kit.sandstone));
    out.instance("pav_step_2")
        .look(Place(pose_box(
            Vec3::new(0.0, 1.24, 0.3),
            Vec3::new(1.36, 0.40, 1.36),
        )))
        .look(Solid::new(kit.block, kit.travertine));

    // 4 Crimson-lacquer pagoda corner columns + gold plinth rings
    let corners: [(f32, f32); 4] = [(-2.35, -2.35), (2.35, -2.35), (-2.35, 2.35), (2.35, 2.35)];
    for (i, (cx, cz)) in corners.iter().enumerate() {
        out.instance(&Slot(40, i as u32))
            .look(Place(pose_box(
                Vec3::new(*cx, 2.55, *cz),
                Vec3::new(0.36, 5.1, 0.36),
            )))
            .look(Solid::new(kit.block, kit.crimson_lacquer));
        out.instance(&Slot(41, i as u32))
            .look(Place(pose_box(
                Vec3::new(*cx, 0.16, *cz),
                Vec3::new(0.56, 0.32, 0.56),
            )))
            .look(Solid::new(kit.block, kit.gold_bronze));
    }

    // Crossbeams & sweeping upturned pagoda eaves roof
    out.instance("pav_roof")
        .look(Place(Pose {
            translation: Vec3::new(0.0, 5.10, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::splat(1.22),
        }))
        .look(Solid::new(kit.pagoda_roof, kit.seabed_mat));

    // Lanterns suspended directly from the live XPBD rope midpoints!
    let rope_mats = [kit.lantern_amber, kit.lantern_teal];
    let rope_cols = [[1.0, 0.62, 0.20], [0.18, 0.94, 0.90]];
    for i in 0..2 {
        let rid = SoftBodyId(pav.ropes[i]);
        if let Some(mid) = soft_world.rope_midpoint(rid) {
            out.instance(&Slot(42, i as u32))
                .look(Place(Pose {
                    translation: mid + Vec3::new(0.0, -0.34, 0.0),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::splat(0.86),
                }))
                .look(Solid::new(kit.lantern, rope_mats[i]))
                .look(Lamp::new(rope_cols[i], 7.5, 9.5));
        }
    }

    // Framing cypresses & courtyard garden rocks
    for (i, pos) in [
        Vec3::new(-7.5, 0.0, -5.8),
        Vec3::new(7.8, 0.0, -5.4),
        Vec3::new(-8.4, 0.0, 3.2),
        Vec3::new(8.2, 0.0, 3.6),
    ]
    .iter()
    .enumerate()
    {
        out.instance(&Slot(43, i as u32))
            .look(Place(pose_at(*pos)))
            .look(Solid::new(kit.cypress, kit.foliage_mat));
    }

    // Wind-streak gust particle burst whenever the player unleashes Gust Wind!
    if pav.gust_start_tick > 0 {
        out.instance("pav_gust_streaks")
            .look(Place(pose_at(Vec3::new(-5.5, 3.2, 0.0))))
            .look(Emitter3D {
                count: 64,
                start_tick: pav.gust_start_tick,
                seed: 4200 + pav.gust_seed,
                tick_hz: 60.0,
                life: [0.55, 1.15],
                spawn: SpawnShape::Box(Vec3::new(1.5, 2.2, 4.2)),
                velocity: Vec3::new(12.5, 0.8, 1.2),
                velocity_spread: 2.2,
                accel: Vec3::new(1.2, 0.2, 0.0),
                drag: 0.35,
                turbulence: 0.9,
                colour_start: [1.6, 1.75, 1.9, 0.0],
                colour_end: [1.4, 1.55, 1.7, 0.85],
                size: [0.06, 0.02],
                stretch: 4.5,
                shape: ParticleShape::Streak,
                blend: ParticleBlend::Additive,
                looping: false,
                world_space: true,
                fade_in: true,
            });
    }
}

pub fn post(view: &mut ViewTick) {
    view.post(AmbientOcclusion::medium());
    view.post(pavilion_fog());
    view.post(Bloom {
        threshold: 1.40,
        intensity: 0.24,
        radius: 2.0,
    });
    view.post(AgxToneMap {
        exposure: -0.92,
        contrast: 1.26,
        saturation: 1.34,
        punch: 0.42,
    });
}
