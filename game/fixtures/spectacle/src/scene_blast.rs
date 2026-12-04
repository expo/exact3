//! Showstopper III — Demolition Yard (LLP 1208.007):
//! 3-story sandstone watchtower, twin flying masonry arch bridge, stacked timber crates,
//! hazard-red chain-reaction fuel barrels, 6-way directional lit fireballs & billowing smoke,
//! expanding screen-space shockwave distortion, and projected ember scorch decals.

use crate::shapes::{kit_ids, Kit, Slot};
use exact_game_3d::{
    Emitter3D, Environment, Fill, Fog, Lamp, MaterialId, ParticleBlend, ParticleShape, Solid,
    SpawnShape, Sun,
};
use exact_game_atmosphere::{AgxToneMap, AtmosphericFog, RadianceCascades};
use exact_game_core::math::{sqrt, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_destruction::{
    detonate, initialize as init_destruction, step_destruction, BlastPlume, DebrisShard,
    Destructible, DestructionState, FractureTable, PlumeLighting, ScorchDecal, ShockwaveDistort,
    RECIPE_ARCH_KEYSTONE, RECIPE_MASONRY_BLOCK, RECIPE_TOWER_PILLAR, RECIPE_WOODEN_CRATE,
};
use exact_game_physics_3d::{spawn_body, BodyDef, BodyMass, BodyShape, Motion, Shape as PhysShape};
use exact_game_post::{AmbientOcclusion, Bloom, ViewPost};
use exact_game_render_core::Place;

/// Visual tag for intact destructible structures in Scene 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub enum YardPieceKind {
    MasonryBlock,
    TowerPillar,
    ArchBlock,
    Crate,
    Barrel,
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct YardPiece {
    pub kind: YardPieceKind,
    pub half: Vec3,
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

pub fn yard_fog() -> AtmosphericFog {
    let mut f = AtmosphericFog::golden_dusk();
    let d = norm3(Vec3::new(0.46, 0.30, -0.83));
    f.sun = [d.x, d.y, d.z, 2.5];
    f.sun_colour = [1.0, 0.72, 0.42, 0.022];
    f.zenith_fog = [0.045, 0.085, 0.24, 0.0042];
    f.horizon_fog = [0.68, 0.36, 0.20, 1.2];
    f.ground_fog = [0.08, 0.065, 0.055, 0.07];
    f.shafts = [0.28, 0.92, 0.74, 0.84];
    f
}

fn spawn_destructible(
    w: &mut World,
    pos: Vec3,
    half: Vec3,
    kind: YardPieceKind,
    dest: Destructible,
    density: f32,
) {
    let mut def = BodyDef::new(Motion::Dynamic, pose_at(pos));
    def.mass = BodyMass::Density(density);
    if let Ok(e) = spawn_body(w, def, &[BodyShape::new(PhysShape::Box { half })]) {
        w.insert(e, dest);
        w.insert(e, YardPiece { kind, half });
    }
}

pub fn setup(w: &mut World) {
    init_destruction(w, Some(96));

    // Heavy static cobblestone courtyard ground collider (top surface at y = 0.0)
    let floor_def = BodyDef::new(Motion::Static, pose_at(Vec3::new(0.0, -0.5, 0.0)));
    let _ = spawn_body(
        w,
        floor_def,
        &[BodyShape::new(PhysShape::Box {
            half: Vec3::new(36.0, 0.5, 36.0),
        })],
    );

    let kit = kit_ids();

    // 3-story sandstone watchtower centered at (-1.5, 0, -1.5)
    let tx = -1.5f32;
    let tz = -1.5f32;
    // Story 1: 4 sturdy corner pillars (height 2.0) + cap slab
    for &(dx, dz) in &[(-1.2, -1.2), (1.2, -1.2), (-1.2, 1.2), (1.2, 1.2)] {
        spawn_destructible(
            w,
            Vec3::new(tx + dx, 1.0, tz + dz),
            Vec3::new(0.42, 1.0, 0.42),
            YardPieceKind::TowerPillar,
            Destructible::structure(RECIPE_TOWER_PILLAR, 18.0, kit.sandstone.0),
            1.8,
        );
    }
    // Story 1 lintel slabs
    for &dz in &[-1.2, 1.2] {
        spawn_destructible(
            w,
            Vec3::new(tx, 2.35, tz + dz),
            Vec3::new(1.65, 0.35, 0.48),
            YardPieceKind::MasonryBlock,
            Destructible::structure(RECIPE_MASONRY_BLOCK, 16.0, kit.travertine.0),
            1.6,
        );
    }
    // Story 2: 4 pillars + battlement deck
    for &(dx, dz) in &[(-1.1, -1.1), (1.1, -1.1), (-1.1, 1.1), (1.1, 1.1)] {
        spawn_destructible(
            w,
            Vec3::new(tx + dx, 3.60, tz + dz),
            Vec3::new(0.38, 0.90, 0.38),
            YardPieceKind::TowerPillar,
            Destructible::structure(RECIPE_TOWER_PILLAR, 14.0, kit.sandstone.0),
            1.6,
        );
    }
    spawn_destructible(
        w,
        Vec3::new(tx, 4.82, tz),
        Vec3::new(1.55, 0.32, 1.55),
        YardPieceKind::MasonryBlock,
        Destructible::structure(RECIPE_MASONRY_BLOCK, 14.0, kit.masonry.0),
        1.5,
    );
    // Story 3: 4 crown merlons
    for &(dx, dz) in &[(-1.05, -1.05), (1.05, -1.05), (-1.05, 1.05), (1.05, 1.05)] {
        spawn_destructible(
            w,
            Vec3::new(tx + dx, 5.56, tz + dz),
            Vec3::new(0.38, 0.42, 0.38),
            YardPieceKind::MasonryBlock,
            Destructible::structure(RECIPE_MASONRY_BLOCK, 10.0, kit.sandstone.0),
            1.4,
        );
    }

    // Twin flying masonry arch bridge on the right (+2.8 .. +6.4, z = -1.5)
    for &px in &[2.6, 5.8] {
        spawn_destructible(
            w,
            Vec3::new(px, 1.1, tz),
            Vec3::new(0.46, 1.1, 0.65),
            YardPieceKind::TowerPillar,
            Destructible::structure(RECIPE_TOWER_PILLAR, 18.0, kit.masonry.0),
            1.8,
        );
    }
    spawn_destructible(
        w,
        Vec3::new(4.2, 2.55, tz),
        Vec3::new(2.05, 0.35, 0.72),
        YardPieceKind::ArchBlock,
        Destructible::structure(RECIPE_ARCH_KEYSTONE, 14.0, kit.travertine.0),
        1.5,
    );
    // Wooden supply crates stacked beside the arch
    for &(cx, cy, cz) in &[(4.2, 0.50, 0.4), (5.3, 0.50, 0.5), (4.7, 1.48, 0.45)] {
        spawn_destructible(
            w,
            Vec3::new(cx, cy, cz),
            Vec3::splat(0.48),
            YardPieceKind::Crate,
            Destructible::structure(RECIPE_WOODEN_CRATE, 8.0, kit.timber.0),
            0.7,
        );
    }

    // Chain-reaction hazard-red explosive fuel barrels staged cleanly from watchtower to flying arch!
    let barrels: [(Vec3, f32, f32); 5] = [
        // Main watchtower base charge
        (Vec3::new(tx, 0.52, tz), 4.8, 108.0),
        // Mid-yard relay barrel catching the first blast wave
        (Vec3::new(1.5, 0.52, tz + 0.9), 4.6, 102.0),
        // Flying arch charge triggered as second link in chain
        (Vec3::new(4.1, 0.52, tz - 0.1), 4.8, 105.0),
        // Foreground crate barrel
        (Vec3::new(0.2, 0.52, 2.2), 4.2, 92.0),
        // Isolated perimeter barrel that auto-pops at t = 1.0 s (immediate delight without spoiling tower!)
        (Vec3::new(-6.6, 0.52, 2.8), 3.9, 86.0),
    ];
    for (pos, rad, pwr) in barrels {
        spawn_destructible(
            w,
            pos,
            Vec3::new(0.38, 0.52, 0.38),
            YardPieceKind::Barrel,
            Destructible::barrel(9.0, rad, pwr, kit.hazard_red.0),
            0.9,
        );
    }
}

pub fn trigger_blast(w: &mut World, origin: Vec3, radius: f32, power: f32, tick: u64, seed: u32) {
    let recipes = FractureTable::builtin();
    let _ = detonate(w, &recipes, origin, radius, power, tick, seed);
}

pub fn detonate_main_tower(w: &mut World, tick: u64, serial: u32) {
    trigger_blast(
        w,
        Vec3::new(-1.5, 0.9, -1.5),
        5.0,
        118.0,
        tick,
        9001u32.wrapping_add(serial.wrapping_mul(37)),
    );
}

pub fn tick(w: &mut World, scene_ticks: u64, total_ticks: u64) -> f32 {
    let recipes = FractureTable::builtin();
    let mut added_trauma = 0.0f32;
    // First-2-seconds delight: auto-pop the isolated perimeter barrel at t = 1.0 s!
    if scene_ticks == 60 {
        let _ = detonate(
            w,
            &recipes,
            Vec3::new(-6.4, 0.55, 2.8),
            4.5,
            92.0,
            total_ticks,
            12083,
        );
        added_trauma = 0.42;
    }
    let outcome = step_destruction(w, &recipes, total_ticks);
    if outcome.fractured_count > 0 || outcome.barrels_primed > 0 {
        added_trauma = added_trauma.max(0.55);
    }
    let _ = exact_game_physics_3d::step(w);
    added_trauma
}

pub fn present_global(read: &Read, out: &mut GlobalOut<'_>, total_ticks: u64) {
    let kit: Kit = kit_ids();
    let fog = yard_fog();
    let to_sun = Vec3::new(fog.sun[0], fog.sun[1], fog.sun[2]);
    let sun_col = [fog.sun_colour[0], fog.sun_colour[1], fog.sun_colour[2]];
    let zenith = [fog.zenith_fog[0], fog.zenith_fog[1], fog.zenith_fog[2]];
    let horizon = [
        fog.horizon_fog[0] * 0.80,
        fog.horizon_fog[1] * 0.80,
        fog.horizon_fog[2] * 0.80,
    ];
    let ground = [0.20, 0.16, 0.13];

    let dstate = read.resource::<DestructionState>();

    out.instance("yard_sun")
        .look(Sun::new(-to_sun, 2.4).colour(sun_col).shadows(true));
    out.instance("yard_fill").look(Fill {
        direction: norm3(Vec3::new(-0.5, -0.45, 0.72)),
        colour: [0.52, 0.64, 0.88],
        illuminance: 0.38,
    });
    out.instance("yard_env").look(Environment {
        zenith,
        horizon: [fog.horizon_fog[0], fog.horizon_fog[1], fog.horizon_fog[2]],
        ground,
        ambient: 0.44,
        sun_disc: 0.0,
        fog: Fog {
            density: 0.0,
            falloff: 0.0,
            base: 0.0,
        },
    });

    // Calibrated unit-HDR plume lighting: dark billowing soot + sculptural fiery orange fireball core!
    out.instance("yard_plume_light").look(PlumeLighting {
        sun_direction: -to_sun,
        sun_colour: sun_col,
        sun_intensity: 2.2,
        sky_colour: [horizon[0] * 0.42, horizon[1] * 0.42, horizon[2] * 0.42],
        ground_colour: [0.09, 0.07, 0.06],
        fireball_luminance: 2.4,
    });

    // Cobblestone blast courtyard + low perimeter barricade walls
    out.instance("yard_floor")
        .look(Place(pose_box(
            Vec3::new(0.0, -0.35, 0.0),
            Vec3::new(34.0, 0.7, 34.0),
        )))
        .look(Solid::new(kit.block, kit.courtyard_stone));
    let walls: [(Vec3, Vec3); 3] = [
        (Vec3::new(0.0, 0.55, -8.8), Vec3::new(22.0, 1.1, 0.7)),
        (Vec3::new(-10.8, 0.55, -1.2), Vec3::new(0.7, 1.1, 15.8)),
        (Vec3::new(10.8, 0.55, -1.2), Vec3::new(0.7, 1.1, 15.8)),
    ];
    for (i, (pos, sc)) in walls.iter().enumerate() {
        out.instance(&Slot(30, i as u32))
            .look(Place(pose_box(*pos, *sc)))
            .look(Solid::new(kit.block, kit.masonry));
    }

    // Background boulders & cypresses framing the demolition yard
    for (i, (pos, sc)) in [
        (Vec3::new(-13.5, 0.6, -10.5), Vec3::new(3.8, 2.6, 3.2)),
        (Vec3::new(13.2, 0.8, -10.0), Vec3::new(4.2, 3.0, 3.4)),
    ]
    .iter()
    .enumerate()
    {
        out.instance(&Slot(31, i as u32))
            .look(Place(pose_box(*pos, *sc)))
            .look(Solid::new(kit.boulder, kit.rock_mat));
    }

    // Active blast plumes + fiery transient flash lamps + incandescent spark bursts
    for (i, blast) in dstate.active_blasts.iter().enumerate() {
        let mut plume = BlastPlume::from_blast(blast, 60.0);
        plume.intensity = (blast.power / 95.0).max(0.75).min(1.85);
        out.instance(&Slot(32, i as u32))
            .look(Place(pose_at(blast.origin)))
            .look(plume);

        // Rapidly decaying warm flash lamp illuminating debris & courtyard walls
        let elapsed = total_ticks.saturating_sub(blast.start_tick) as f32 / 60.0;
        if elapsed < 0.85 {
            let fade = (1.0 - elapsed / 0.85).max(0.0);
            let lamp_int = 9.5 * fade * fade;
            out.instance(&Slot(33, i as u32))
                .look(Place(pose_at(blast.origin + Vec3::new(0.0, 1.2, 0.0))))
                .look(Lamp::new([1.0, 0.44, 0.10], lamp_int, 15.0));
        }

        // Ballistic hot spark streaks radiating from detonation origin
        out.instance(&Slot(34, i as u32))
            .look(Place(pose_at(blast.origin + Vec3::new(0.0, 0.5, 0.0))))
            .look(Emitter3D {
                count: 56,
                start_tick: blast.start_tick,
                seed: blast.seed ^ 0x51a7,
                tick_hz: 60.0,
                life: [0.45, 1.15],
                spawn: SpawnShape::Sphere(0.45),
                velocity: Vec3::new(0.0, 6.2, 0.0),
                velocity_spread: 7.5,
                accel: Vec3::new(0.0, -11.5, 0.0),
                drag: 0.55,
                turbulence: 1.2,
                colour_start: [6.5, 2.8, 0.5, 1.0],
                colour_end: [3.2, 0.6, 0.08, 0.0],
                size: [0.09, 0.02],
                stretch: 3.0,
                shape: ParticleShape::Streak,
                blend: ParticleBlend::Additive,
                looping: false,
                world_space: true,
                fade_in: false,
            });
    }

    // Persistent projected ground scorch marks with cooling HDR ember cracks
    for (i, mark) in dstate.scorch_marks.iter().enumerate() {
        let mut decal = ScorchDecal::from_mark(mark, 60.0);
        decal.center.y = 0.05;
        decal.ember_luminance = 5.5;
        out.instance(&Slot(35, i as u32))
            .look(Place(Pose {
                translation: decal.center,
                rotation: Quat::IDENTITY,
                scale: Vec3::new(decal.radius * 2.0, decal.height, decal.radius * 2.0),
            }))
            .look(decal);
    }
}

pub fn present_entities(read: &Read, p: &mut Present) {
    let kit: Kit = kit_ids();
    // Intact destructible structures & pulsing fuse barrels
    p.each::<YardPiece>(read, |e, piece, out| {
        let tr = read.get::<Transform>(e).map_or(Pose::IDENTITY, |t| t.0);
        match piece.kind {
            YardPieceKind::Barrel => {
                // Record DestructionState dependency inside the barrel scope so incremental
                // Present re-runs immediately when a barrel is primed without moving.
                let fusing = out.resource::<DestructionState>(read).is_barrel_primed(e);
                let mat = if fusing {
                    kit.fuse_glow
                } else {
                    kit.hazard_red
                };
                out.look(Solid::new(kit.barrel, mat));
                if fusing {
                    out.look(Lamp::new([1.0, 0.52, 0.14], 12.0, 8.0));
                }
            }
            YardPieceKind::Crate => {
                out.look(Solid::new(kit.crate_box, kit.seabed_mat));
            }
            _ => {
                let mat_id = read
                    .get::<Destructible>(e)
                    .map_or(kit.sandstone, |d| MaterialId(d.material_id));
                out.instance("piece_solid")
                    .look(Place(Pose {
                        translation: tr.translation,
                        rotation: tr.rotation,
                        scale: piece.half * 2.0,
                    }))
                    .look(Solid::new(kit.block, mat_id));
            }
        }
    });

    // Dynamic fractured debris shards tumbling through the yard
    p.each::<DebrisShard>(read, |e, shard, out| {
        let tr = read.get::<Transform>(e).map_or(Pose::IDENTITY, |t| t.0);
        let mat = MaterialId(shard.material_id.min(kit.fuse_glow.0));
        out.instance("shard_solid")
            .look(Place(Pose {
                translation: tr.translation,
                rotation: tr.rotation,
                scale: shard.half * 2.0,
            }))
            .look(Solid::new(kit.block, mat));
    });
}

pub fn post(read: &Read, view: &mut ViewTick, total_ticks: u64) {
    let dstate = read.resource::<DestructionState>();
    view.post(AmbientOcclusion::medium());
    view.post(yard_fog());
    // Radiance Cascades transfers warm orange fireball bounce onto nearby masonry & rubble!
    if !dstate.active_blasts.is_empty() {
        view.post(RadianceCascades {
            intensity: 0.55,
            radius_px: 165.0,
            emissive_boost: 0.65,
            sky_bounce: 0.14,
            falloff: 1.25,
        });
    }
    let shockwave = ShockwaveDistort::from_blasts(&dstate, total_ticks, 0.0);
    if shockwave.is_active() {
        view.post(shockwave);
    }
    view.post(Bloom {
        threshold: 1.75,
        intensity: 0.20,
        radius: 1.9,
    });
    view.post(AgxToneMap {
        exposure: -1.05,
        contrast: 1.26,
        saturation: 1.30,
        punch: 0.42,
    });
}
