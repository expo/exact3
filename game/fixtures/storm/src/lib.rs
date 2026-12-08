//! "Approaching Storm" cinematic procedural 3D showcase (LLP 1228.004 D2).
//!
//! Exercises every `LLP 1228` opt-in rendering crate together (`exact-game-sky`,
//! `exact-game-terrain`, `exact-game-foliage`, `exact-game-mesh-gen`, `AgX`,
//! `AerialPerspective`, `VolumetricVortex`, `Solids::no_sky()`, `Solids::cloud_shadow()`,
//! 3-cascade shadows, `Particles3D`, `AmbientOcclusion`, `Bloom`, `Vignette`).
#![forbid(unsafe_code)]

pub mod props;

use exact_game_3d::{
    cloud_shadow_list, effects_list, lamp_list, particles_list, Atmosphere, CloudShadow, Emitter3D,
    Environment, Fill, Lamp, MaterialId, ParticleBlend, ParticleShape, Particles3D, SceneLighting,
    Shadows, ShapeId, Solid, Solids, SpawnShape, Sun,
};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_foliage::{foliage_list, FoliageField, FoliageFieldProducer};
use exact_game_post::{
    aerial_list, agx_list, ao_list, bloom_list, post, AerialPerspective, AgX, AmbientOcclusion,
    Bloom, Grade, ToneCurve, ToneMap, ViewPost, Vignette,
};
use exact_game_render_core::{Place, Renderer};
use exact_game_sky::{sky_list, vortex_list, StormSky, VolumetricSky, VolumetricVortex};
use exact_game_terrain::{terrain_list, ProceduralTerrain, RoadProfile, TerrainPatch};

/// Stable identity for deterministic held snapshots and shader tables.
pub const IDENTITY: Identity = Identity {
    logic: 1228,
    content: 1,
};

/// Shared analytical country-road & prairie elevation law (`P11`).
pub fn road_profile() -> RoadProfile {
    RoadProfile {
        road_half_width: 2.75,
        verge_width: 1.75,
        rut_offset: 1.05,
        rut_width: 0.46,
        rut_depth: 0.075,
        hill_amp: 0.36,
        hill_freq: 0.018,
        road_curve: 0.0,
    }
}

/// Single-source scene lighting constructed once in `present` (`P12`).
pub fn scene_lighting() -> SceneLighting {
    // Low warm golden sun breaking through the left sky (-X, slightly forward -Z).
    let toward_sun = Vec3::new(-0.84, 0.22, -0.49).normalize_or_zero();
    SceneLighting {
        sun: Sun {
            direction: -toward_sun,
            colour: [1.0, 0.78, 0.46],
            illuminance: 82_000.0,
            shadows: true,
        },
        fill: Fill {
            direction: Vec3::new(-0.6, -0.72, 0.35).normalize_or_zero(),
            colour: [0.62, 0.72, 0.92],
            illuminance: 8_500.0,
        },
        environment: Environment {
            zenith: [1_050.0, 1_450.0, 2_750.0],
            horizon: [6_600.0, 5_200.0, 3_550.0],
            ground: [420.0, 300.0, 180.0],
            sun_disc: 0.0,
            ambient: 0.64,
            fog: Default::default(), // AerialPerspective owns distance haze (no double fog).
        },
        atmosphere: Atmosphere {
            wind: [0.88, -0.47, 0.40, 2.6],
            dusk_colour: [14_000.0, 6_500.0, 2_400.0],
            dusk_strength: 0.0,
            linear_fog: [0.0, 0.0, 0.0],
            tick_hz: 60.0,
            rim_colour: [14_000.0, 10_000.0, 5_000.0],
            rim_strength: 0.0,
        },
        cloud_shadow: CloudShadow {
            origin_xz: [-1.0, -12.0],
            storm_axis_xz: [0.94, -0.34],
            coverage: 0.72,
            scale: 0.0044,
            speed: 7.5,
            min_transmittance: 0.14,
            storm_split: 0.96,
            cloud_base_m: 180.0,
            tick_hz: 60.0,
        },
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct StormArgs;

/// The Approaching Storm showcase `Game`.
pub struct ApproachingStorm;

impl Game for ApproachingStorm {
    type Args = StormArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_render_core::list())
            .list(exact_game_3d::list())
            .list(effects_list())
            .list(cloud_shadow_list())
            .list(lamp_list())
            .list(particles_list())
            .list(sky_list())
            .list(vortex_list())
            .list(terrain_list())
            .list(foliage_list())
            .list(exact_game_post::list())
            .list(ao_list())
            .list(aerial_list())
            .list(bloom_list())
            .list(agx_list())
    }

    fn setup(_w: &mut World, _: &StormArgs) {}

    fn tick(_w: &mut World, _: &Input, _: &StormArgs) {}

    fn present(_w: &Read, p: &mut Present, _: &Settings) {
        let road = road_profile();
        let lighting = scene_lighting();

        let mut storm_sky = StormSky::from_lighting(&lighting);
        storm_sky.storm_colour = [340.0, 420.0, 760.0];
        storm_sky.horizon_glow_colour = [38_000.0, 24_000.0, 10_200.0];
        storm_sky.horizon_glow = 1.45;
        storm_sky.cloud_coverage = 0.77;
        storm_sky.cloud_density = 2.05;
        storm_sky.cloud_base_m = 280.0;
        storm_sky.cloud_top_m = 920.0;
        storm_sky.cloud_scale = 0.00135;
        storm_sky.silver_lining = 2.55;

        let terrain_patch = TerrainPatch::from_lighting(&lighting, road);

        let mut wheat = FoliageField::from_lighting(&lighting, road);
        wheat.bounds_min_xz = [-215.0, -230.0];
        wheat.bounds_max_xz = [215.0, 22.0];
        wheat.focus_xz = [0.0, 9.0];
        wheat.hero_extent_xz = [42.0, 56.0];
        wheat.blade_count = 155_000;
        wheat.blade_height = 1.06;
        wheat.blade_width = 0.034;
        wheat.translucency = 2.05;
        wheat.base_colour = [0.115, 0.074, 0.020];
        wheat.tip_colour = [0.64, 0.45, 0.115];
        wheat.vortex_xz = [1.5, -165.0];
        wheat.vortex_pull = 0.62;
        wheat.exclude_yard = [-25.0, -44.0, -12.5, -31.5];

        let fh_y = road.elevation(-18.5, -38.0);
        let debris = Emitter3D {
            count: 260,
            start_tick: 0,
            seed: 1228,
            tick_hz: 60.0,
            life: [2.2, 4.8],
            spawn: SpawnShape::Box(Vec3::new(42.0, 48.0, 28.0)),
            velocity: Vec3::new(11.0, 8.5, -3.0),
            velocity_spread: 7.5,
            accel: Vec3::new(-1.8, -0.6, 0.0),
            drag: 0.15,
            turbulence: 6.5,
            colour_start: [260.0, 210.0, 170.0, 0.96],
            colour_end: [140.0, 120.0, 110.0, 0.0],
            size: [0.78, 0.32],
            stretch: 0.45,
            shape: ParticleShape::SoftDisc,
            blend: ParticleBlend::Alpha,
            looping: true,
            world_space: true,
            fade_in: true,
        };

        p.global(|out| {
            // Single authoritative lighting on Solids:
            out.instance("sun").look(lighting.sun);
            out.instance("fill").look(lighting.fill);
            out.instance("env").look(lighting.environment);
            out.instance("atmo").look(lighting.atmosphere);
            out.instance("cloud_shadow").look(lighting.cloud_shadow);

            // Sibling opt-in producers derived from lighting:
            out.instance("storm_sky").look(storm_sky);
            out.instance("terrain").look(terrain_patch);
            out.instance("wheat").look(wheat);

            // Warm interior farmhouse spill lamp lighting the porch & yard.
            out.instance("house_lamp")
                .look(Place(Pose {
                    translation: Vec3::new(-18.5, fh_y + 2.4, -33.2),
                    ..Pose::IDENTITY
                }))
                .look(Lamp {
                    colour: [1.0, 0.68, 0.32],
                    intensity: 420.0,
                    range: 14.0,
                });

            // Swirling debris cloud around the tornado funnel base.
            out.instance("vortex_debris")
                .look(Place(Pose {
                    translation: Vec3::new(2.0, 28.0, -140.0),
                    ..Pose::IDENTITY
                }))
                .look(debris);

            // All grounded procedural architectural & prairie hero props at world origin.
            let items: [(&str, ShapeId, MaterialId); 18] = [
                ("fh_walls", props::FARMHOUSE_WALLS, props::MAT_CLAPBOARD),
                ("fh_roof", props::FARMHOUSE_ROOF, props::MAT_SLATE_ROOF),
                (
                    "fh_dim_win",
                    props::FARMHOUSE_DIM_WINDOWS,
                    props::MAT_DIM_GLASS,
                ),
                (
                    "fh_windows",
                    props::FARMHOUSE_WINDOWS,
                    props::MAT_WARM_WINDOW,
                ),
                ("fh_door", props::FARMHOUSE_DOOR, props::MAT_BARN_RED),
                ("barn_walls", props::BARN_WALLS, props::MAT_BARN_RED),
                ("barn_roof", props::BARN_ROOF, props::MAT_SLATE_ROOF),
                ("barn_trim", props::BARN_TRIM, props::MAT_CLAPBOARD),
                ("windmill", props::WINDMILL, props::MAT_GALVANIZED),
                ("poles", props::UTILITY_POLES, props::MAT_TIMBER_DARK),
                ("lines", props::POWER_LINES, props::MAT_WIRE_DARK),
                ("fence_posts", props::FENCE_POSTS, props::MAT_TIMBER_DARK),
                ("fence_wires", props::FENCE_WIRES, props::MAT_WIRE_DARK),
                ("mailbox", props::MAILBOX, props::MAT_MAILBOX_WHITE),
                ("chimes_post", props::CHIMES_POST, props::MAT_TIMBER_DARK),
                ("chimes_tubes", props::CHIMES_TUBES, props::MAT_SILVER_CHIME),
                ("tree_trunks", props::TREE_TRUNKS, props::MAT_TIMBER_DARK),
                (
                    "tree_canopies",
                    props::TREE_CANOPIES,
                    props::MAT_TREE_FOLIAGE,
                ),
            ];
            for (name, shape, mat) in items {
                out.instance(name)
                    .look(Place(Pose::IDENTITY))
                    .look(Solid::new(shape, mat));
            }
        });
    }

    fn view(_w: &Read, v: &mut ViewTick) {
        let lighting = scene_lighting();
        let toward_sun = (-lighting.sun.direction).normalize_or_zero();

        // Eye-level camera on the country dirt road looking slightly up at the towering storm.
        let cam_pose = Pose {
            translation: Vec3::new(0.0, 2.05, 12.0),
            rotation: Quat::from_axis_angle(Vec3::X, 0.068),
            scale: Vec3::ONE,
        };
        v.camera(Camera::new(cam_pose, Lens::perspective(0.78, 0.25)));

        // Exact LLP 1228 post chain:
        // AmbientOcclusion -> AerialPerspective -> VolumetricVortex -> Grade -> Bloom -> AgX -> Vignette
        v.post(AmbientOcclusion {
            intensity: 0.72,
            radius: 0.85,
            bias: 0.08,
            samples: 12,
        });
        v.post(AerialPerspective {
            sun_dir_mie_g: [toward_sun.x, toward_sun.y, toward_sun.z, 0.76],
            sun_colour_strength: [16_000.0, 10_200.0, 4_200.0, 0.34],
            haze_colour_density: [12_500.0, 9_000.0, 4_800.0, 0.0012],
            shadow_haze_falloff: [3_400.0, 3_900.0, 5_100.0, 0.022],
            height_range: [0.0, 18.0, 0.48, 1.0],
            shafts: [0.035, 0.80, 0.93, 0.46],
            shaft_samples: 14,
        });
        // Towering sculpted supercell tornado straight down the country road (bound_r < cam_dist!).
        v.post(VolumetricVortex {
            origin_base_r: [2.5, -2.0, -170.0, 13.5],
            funnel_shape: [44.0, 154.0, 5.4, 9.5],
            sun_dir_density: [toward_sun.x, toward_sun.y, toward_sun.z, 0.22],
            sun_colour_silver: [38_000.0, 24_500.0, 10_500.0, 2.65],
            core_colour_dust_r: [165.0, 150.0, 175.0, 40.0],
            dust_colour_dust_h: [2_600.0, 1_850.0, 1_100.0, 16.0],
            wall_cloud: [108.0, 124.0, 0.0004, 60.0],
            haze_colour_enable: [4_800.0, 3_900.0, 3_000.0, 1.0],
        });
        // Bring physical cd/m² into working HDR before Bloom and AgX.
        v.post(Grade {
            exposure: -12.74,
            contrast: 1.0,
            saturation: 1.0,
            lift: 0.0,
            gain: 1.0,
        });
        v.post(Bloom {
            threshold: 1.10,
            intensity: 0.26,
            radius: 2.6,
        });
        v.post(AgX {
            exposure: -0.05,
            contrast: 1.44,
            saturation: 1.24,
        });
        v.post(Vignette {
            strength: 0.32,
            radius: 0.65,
            softness: 0.38,
            colour: [10, 8, 6, 255],
        });
        v.post(ToneMap {
            curve: ToneCurve::None,
        });
    }
}

/// Registers all producers in the exact LLP 1228 order:
/// `Solids -> ProceduralTerrain -> FoliageField -> VolumetricSky -> Particles3D -> Post`.
pub fn producers(r: &mut Renderer) {
    let road = road_profile();
    let mut solids = Solids::new();
    solids.no_sky();
    solids.effects();
    solids.cloud_shadow();
    solids.lamps();
    solids.shadows(Shadows::new().cascades(3).size(2048).distance(130.0));
    props::populate_solids(&mut solids, &road);

    r.add(solids);
    r.add(ProceduralTerrain::new(
        3,
        [-180.0, -230.0],
        [180.0, 24.0],
        128,
        160,
        road,
    ));
    r.add(FoliageFieldProducer::new(3));
    r.add(VolumetricSky::new());
    r.add(Particles3D::new());
    r.add(post!(
        lit;
        builtins,
        AmbientOcclusion,
        AerialPerspective,
        VolumetricVortex,
        Bloom,
        AgX
    ));
    r.light(ViewId(0));
}

/// Native window / held CLI entry point (`--held --ticks 60 --screenshot out.png --report out.json --size 1280x720`).
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub fn window() -> exact_game_native::Options<ApproachingStorm> {
    let mut start = exact_game_native::Start::new(IDENTITY, StormArgs)
        .seed(1228)
        .producers(producers);
    if let Ok(path) = std::env::var("EXACT_STORM_SHADERS") {
        let bundle = std::fs::read(&path).expect("read EXACT_STORM_SHADERS bundle");
        start = start.shaders(bundle);
    }
    exact_game_native::Options {
        title: "Approaching Storm",
        start,
        bindings: None,
        size: [1280.0, 720.0],
    }
}
