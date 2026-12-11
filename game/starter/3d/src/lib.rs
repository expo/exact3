//! A sunlit 3D courtyard starter: move the explorer across the stone plaza with
//! WASD or arrow keys, press Space to cycle lighting moods, and watch shadows,
//! procedural PBR stone/shingles/planks/stucco/water, sky clouds, swaying backlit
//! grass tufts, local lamp light, ambient occlusion, and bloom respond.
#![forbid(unsafe_code)]

use exact_game_3d::{
    effects_list, lamp_list, Lamp, Lighting, Material, MaterialId, ShadowQuality, Shadows, Shape,
    ShapeId, Solid, Solids, SurfacePattern,
};
use exact_game_core::math::{powf, sin_cos, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{
    ao_list, bloom_list, contact_shadows_list, AmbientOcclusion, Bloom, ContactShadows, LookPreset,
};
use exact_game_render_core::Place;
use exact_game_web::{Capabilities, Renderer, WebGame};

/// The game's identity, which a save carries and a load checks: change `logic` when
/// a change to the rules makes an older save mean something else.
pub const IDENTITY: Identity = Identity {
    logic: 0x3d7e_9a4c_1b52_f801,
    content: 0,
};

/// The seed the page, the window and the tests start a world from.
pub const SEED: u64 = 1;

/// What a host starts the game with.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Args {
    /// No tick runs while this is set.
    pub paused: bool,
    /// How far one tick of an action sends the explorer, in sixty-fourths of a metre.
    /// The default is one glide, so the explorer arrives in the tick that sends it.
    pub stride: u8,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            paused: false,
            stride: 8,
        }
    }
}

/// The active lighting preset, cycled with the `mood` action (`Space`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum Mood {
    #[default]
    GoldenHour,
    Day,
    Twilight,
    Night,
}

impl Mood {
    pub fn next(self) -> Self {
        match self {
            Self::GoldenHour => Self::Day,
            Self::Day => Self::Twilight,
            Self::Twilight => Self::Night,
            Self::Night => Self::GoldenHour,
        }
    }

    pub fn lighting(self) -> Lighting {
        match self {
            Self::GoldenHour => Lighting::golden_hour(),
            Self::Day => Lighting::day(),
            Self::Twilight => Lighting::twilight(),
            Self::Night => Lighting::night(),
        }
    }

    pub fn look(self, exposure: f32) -> LookPreset {
        match self {
            Self::GoldenHour => LookPreset::golden_hour(exposure),
            Self::Day => LookPreset::daylight(exposure),
            Self::Twilight => LookPreset::twilight(exposure),
            Self::Night => LookPreset::night(exposure),
        }
    }
}

/// The saved courtyard mood resource.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct SkyMood {
    pub mood: Mood,
}

/// The explorer: where it is and where it is going on the courtyard plaza, in
/// sixty-fourths of a metre from the centre.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Rover {
    pub x: i32,
    pub z: i32,
    pub target_x: i32,
    pub target_z: i32,
}

/// What the explorer tells the host when it comes to rest, on the topic `arrived`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct Arrived {
    pub x: i32,
    pub z: i32,
}

/// What the courtyard tells the host when lighting mood changes, on `mood`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Data)]
pub struct MoodChanged {
    pub mood: Mood,
}

components! {
    saved: [Rover],
    resources: [SkyMood],
}

/// The farthest the explorer travels from the centre, in sixty-fourths of a metre (3.0 m).
pub const REACH: i32 = 192;

/// How far the explorer glides toward its target in one tick.
pub const GLIDE: i32 = 8;

const TERRAIN: ShapeId = ShapeId(0);
const PLINTH: ShapeId = ShapeId(1);
const COURT: ShapeId = ShapeId(2);
const CURB_X: ShapeId = ShapeId(3);
const CURB_Z: ShapeId = ShapeId(4);
const ARCHWAY: ShapeId = ShapeId(5);
const TOWER: ShapeId = ShapeId(6);
const GABLE: ShapeId = ShapeId(7);
const CHIMNEY: ShapeId = ShapeId(8);
const BASIN_RIM: ShapeId = ShapeId(9);
const BASIN_WATER: ShapeId = ShapeId(10);
const TRUNK: ShapeId = ShapeId(11);
const FOLIAGE: ShapeId = ShapeId(12);
const BRAZIER: ShapeId = ShapeId(13);
const RING: ShapeId = ShapeId(14);
const ORB: ShapeId = ShapeId(15);
const ROVER_BODY: ShapeId = ShapeId(16);
const TUFT: ShapeId = ShapeId(17);
const RAMP: ShapeId = ShapeId(18);

const GRASS: MaterialId = MaterialId(0);
const LIMESTONE: MaterialId = MaterialId(1);
const FLAGSTONE: MaterialId = MaterialId(2);
const STUCCO: MaterialId = MaterialId(3);
const TERRACOTTA: MaterialId = MaterialId(4);
const BRICK: MaterialId = MaterialId(5);
const CEDAR: MaterialId = MaterialId(6);
const WATER: MaterialId = MaterialId(7);
const PINE_DARK: MaterialId = MaterialId(8);
const PINE_BRIGHT: MaterialId = MaterialId(9);
const TUFT_GREEN: MaterialId = MaterialId(10);
const BRASS: MaterialId = MaterialId(11);
const GLAZE: MaterialId = MaterialId(12);
const LANTERN: MaterialId = MaterialId(13);

fn at(x: f32, y: f32, z: f32) -> Place {
    Place(Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    })
}

fn scaled(x: f32, y: f32, z: f32, sx: f32, sy: f32, sz: f32) -> Place {
    Place(Pose {
        translation: Vec3::new(x, y, z),
        rotation: Quat::IDENTITY,
        scale: Vec3::new(sx, sy, sz),
    })
}

fn yaw(radians: f32) -> Quat {
    let (s, c) = sin_cos(radians * 0.5);
    Quat {
        x: 0.0,
        y: s,
        z: 0.0,
        w: c,
    }
}

fn look_at(eye: Vec3, target: Vec3) -> Pose {
    let back = (eye - target).normalize_or_zero();
    let right = Vec3::Y.cross(back).normalize_or_zero();
    let up = back.cross(right);
    Pose {
        translation: eye,
        rotation: Quat::from_columns(right, up, back),
        scale: Vec3::splat(1.0),
    }
}

// A build selects one set of producers and shaders for both the window and the page.
const LOW_POWER_BUILD: bool = match option_env!("EXACT_3D_QUALITY") {
    None => false,
    Some(value) => match value.as_bytes() {
        b"high" => false,
        b"low" => true,
        _ => panic!("unknown EXACT_3D_QUALITY, fix: use high or low"),
    },
};

pub type TheGame = Courtyard<LOW_POWER_BUILD>;
pub struct Courtyard<const LOW_POWER: bool>;

impl<const LOW_POWER: bool> Game for Courtyard<LOW_POWER> {
    type Args = Args;

    fn registration() -> Registration {
        let mut game = Registration::new()
            .hz(60)
            .pause("paused")
            .list(list())
            .list(exact_game_3d::list())
            .list(effects_list())
            .list(lamp_list())
            .list(exact_game_post::list())
            .list(exact_game_post::grade_list())
            .list(exact_game_post::tone_map_list());
        if !LOW_POWER {
            game = game
                .list(ao_list())
                .list(contact_shadows_list())
                .list(bloom_list());
        }
        game.list(exact_game_render_core::list())
    }

    fn setup(world: &mut World, _: &Args) {
        world.insert_resource(SkyMood::default());
        world.spawn((
            Rover {
                x: -24,
                z: 72,
                target_x: -24,
                target_z: 72,
            },
            Transform(Pose {
                translation: Vec3::new(-0.375, 0.62, 1.125),
                ..Pose::IDENTITY
            }),
        ));
    }

    fn tick(world: &mut World, input: &Input, args: &Args) {
        let player = input.player(Player(0));
        if player.pressed("mood") {
            let next = world.resource::<SkyMood>().mood.next();
            world.resource_mut::<SkyMood>().mood = next;
            world.emit("mood", MoodChanged { mood: next });
        }
        let moving = |action| i32::from(player.held(action) || player.pressed(action));
        let dx = moving("right") - moving("left");
        let dz = moving("back") - moving("forward");
        let mut rovers = world.query::<&Rover>();
        let found = rovers.iter().next().map(|(entity, rover)| (entity, *rover));
        drop(rovers);
        let Some((entity, was)) = found else { return };
        let stride = i32::from(args.stride);
        let target_x = (was.target_x + dx * stride).clamp(-REACH, REACH);
        let target_z = (was.target_z + dz * stride).clamp(-REACH, REACH);
        let step_x = (target_x - was.x).clamp(-GLIDE, GLIDE);
        let step_z = (target_z - was.z).clamp(-GLIDE, GLIDE);
        let rover = Rover {
            x: was.x + step_x,
            z: was.z + step_z,
            target_x,
            target_z,
        };
        if rover == was {
            return;
        }
        *world.require_mut::<Rover>(entity) = rover;
        if step_x != 0 || step_z != 0 {
            let t = &mut world.require_mut::<Transform>(entity).0.translation;
            t.x = rover.x as f32 / 64.0;
            t.z = rover.z as f32 / 64.0;
            if rover.x == rover.target_x && rover.z == rover.target_z {
                world.emit(
                    "arrived",
                    Arrived {
                        x: rover.x,
                        z: rover.z,
                    },
                );
            }
        }
    }

    fn present(read: &Read, present: &mut Present, _: &Settings) {
        present.global(|out| {
            let mood = out.resource::<SkyMood>(read).mood;
            let lighting = mood.lighting();
            lighting.present_with_atmosphere(out);
            let glow_unit = powf(2.0, -lighting.exposure);
            let lantern_glow = [glow_unit * 2.2, glow_unit * 1.15, glow_unit * 0.34];
            let window_glow = [glow_unit * 1.85, glow_unit * 1.0, glow_unit * 0.34];
            let lamp_gain = match mood {
                Mood::Day => 6.0,
                Mood::GoldenHour => 10.0,
                Mood::Twilight => 22.0,
                Mood::Night => 28.0,
            };

            // Continuous rolling meadow heightfield fading into horizon haze.
            out.instance("terrain")
                .look(at(0.0, -1.08, 0.0))
                .look(Solid::new(TERRAIN, GRASS));

            // Beveled coursed-stone island terrace and cobblestone courtyard.
            out.instance("plinth")
                .look(at(0.0, -0.58, 0.0))
                .look(Solid::new(PLINTH, LIMESTONE));
            out.instance("court")
                .look(at(0.0, 0.0, 0.0))
                .look(Solid::new(COURT, FLAGSTONE));
            for (name, p, s) in [
                ("curb-n", at(0.0, 0.24, -5.56), CURB_X),
                ("curb-s", at(0.0, 0.24, 5.56), CURB_X),
                ("curb-w", at(-5.56, 0.24, 0.0), CURB_Z),
                ("curb-e", at(5.56, 0.24, 0.0), CURB_Z),
            ] {
                out.instance(name).look(p).look(Solid::new(s, LIMESTONE));
            }
            // Stepped wedge entry ramp on the south terrace edge.
            out.instance("entry-ramp")
                .look(at(-1.2, -0.45, 6.9))
                .look(Solid::new(RAMP, LIMESTONE));

            // Reflecting animated water pool framed by beveled limestone rim.
            out.instance("basin-rim")
                .look(at(3.25, 0.14, 1.45))
                .look(Solid::new(BASIN_RIM, LIMESTONE));
            out.instance("basin-water")
                .look(at(3.25, 0.295, 1.45))
                .look(Solid::new(BASIN_WATER, WATER));

            // Semicircular cut-stone architectural archway on the north plaza.
            out.instance("stone-arch")
                .look(at(1.15, 0.06, -3.55))
                .look(Solid::new(ARCHWAY, LIMESTONE));

            // Cozy northwest stucco cottage tower with pitched shingled gable roof,
            // brick chimney, plank door, and glowing warm upper window.
            out.instance("tower-base")
                .look(scaled(-3.35, 0.24, -3.25, 1.12, 0.16, 1.12))
                .look(Solid::new(TOWER, LIMESTONE));
            out.instance("tower-body")
                .look(at(-3.35, 1.75, -3.25))
                .look(Solid::new(TOWER, STUCCO));
            out.instance("tower-door")
                .look(scaled(-3.35, 0.88, -2.07, 0.30, 0.44, 0.09))
                .look(Solid::new(TOWER, CEDAR));
            out.instance("tower-window")
                .look(scaled(-3.35, 2.38, -2.07, 0.22, 0.28, 0.08))
                .look(Solid::new(TOWER, LANTERN).emissive(window_glow));
            out.instance("tower-roof")
                .look(at(-3.35, 3.24, -3.25))
                .look(Solid::new(GABLE, TERRACOTTA));
            out.instance("tower-chimney")
                .look(at(-2.55, 3.95, -3.70))
                .look(Solid::new(CHIMNEY, BRICK));

            // Turned stone lantern pedestal (Shape::lathe) with brass ring, blooming
            // orb, and warm local firelight lamp.
            out.instance("brazier-base")
                .look(at(0.45, 0.06, -1.05))
                .look(Solid::new(BRAZIER, LIMESTONE));
            out.instance("brazier-ring")
                .look(at(0.45, 0.90, -1.05))
                .look(Solid::new(RING, BRASS));
            out.instance("brazier-orb")
                .look(at(0.45, 1.16, -1.05))
                .look(Solid::new(ORB, LANTERN).emissive(lantern_glow));
            out.instance("brazier-lamp")
                .look(at(0.45, 1.60, -1.05))
                .look(Lamp::new([1.0, 0.64, 0.26], glow_unit * lamp_gain, 11.0));

            // Layered wind-swaying, backlit cypress and pine trees framing the terrace.
            for (idx, (tx, tz, scale)) in [
                (-4.25f32, 2.15f32, 1.02f32),
                (-4.45, -0.45, 0.86),
                (4.05, -3.45, 1.12),
                (4.35, -1.35, 0.82),
                (-0.75, -4.55, 0.80),
                (-7.6, -6.4, 1.35),
                (6.8, -7.2, 1.28),
            ]
            .into_iter()
            .enumerate()
            {
                let base_y = if tx.abs() > 5.8 || tz.abs() > 5.8 {
                    -1.05
                } else {
                    0.06
                };
                out.instance(&format!("trunk-{idx}"))
                    .look(scaled(tx, base_y + 0.65 * scale, tz, scale, scale, scale))
                    .look(Solid::new(TRUNK, CEDAR));
                out.instance(&format!("pine-a-{idx}"))
                    .look(scaled(
                        tx,
                        base_y + 1.85 * scale,
                        tz,
                        1.1 * scale,
                        scale,
                        1.1 * scale,
                    ))
                    .look(Solid::new(FOLIAGE, PINE_DARK));
                out.instance(&format!("pine-b-{idx}"))
                    .look(scaled(
                        tx,
                        base_y + 2.72 * scale,
                        tz,
                        0.82 * scale,
                        0.88 * scale,
                        0.82 * scale,
                    ))
                    .look(Solid::new(FOLIAGE, PINE_BRIGHT));
                out.instance(&format!("pine-c-{idx}"))
                    .look(scaled(
                        tx,
                        base_y + 3.45 * scale,
                        tz,
                        0.52 * scale,
                        0.72 * scale,
                        0.52 * scale,
                    ))
                    .look(Solid::new(FOLIAGE, PINE_BRIGHT));
            }

            // Swaying, backlit grass tufts with baked root-to-tip AO along walls & pool.
            for (idx, (gx, gz, s, rot)) in [
                (-4.95f32, 3.3f32, 1.0f32, 0.2f32),
                (-4.85, 0.9, 0.85, 1.4),
                (-1.95, -4.85, 0.92, 0.8),
                (4.85, 0.4, 0.95, 2.1),
                (4.75, 2.7, 1.05, 0.5),
                (1.55, 2.45, 0.78, 1.9),
                (3.65, 3.05, 0.88, 2.8),
                (-3.95, 4.75, 1.0, 1.1),
            ]
            .into_iter()
            .enumerate()
            {
                out.instance(&format!("tuft-{idx}"))
                    .look(Place(Pose {
                        translation: Vec3::new(gx, 0.08, gz),
                        rotation: yaw(rot),
                        scale: Vec3::splat(s),
                    }))
                    .look(Solid::new(TUFT, TUFT_GREEN));
            }
        });

        present.each::<Rover>(read, |_, _, out| {
            out.look(Solid::new(ROVER_BODY, GLAZE));
        });
    }

    fn view(read: &Read, view: &mut ViewTick) {
        let mood = read.resource::<SkyMood>().mood;
        let lighting = mood.lighting();
        let focus = read
            .query::<&Rover>()
            .iter()
            .next()
            .map(|(_, r)| Vec3::new(r.x as f32 / 64.0, 0.0, r.z as f32 / 64.0))
            .unwrap_or(Vec3::ZERO);
        let eye = Vec3::new(focus.x * 0.25 + 9.4, 4.45, focus.z * 0.25 + 10.6);
        let target = Vec3::new(focus.x * 0.35 - 0.35, 1.95, focus.z * 0.35 - 1.25);
        view.camera(Camera::new(
            look_at(eye, target),
            Lens::perspective(0.64, 0.1),
        ));
        let look = mood.look(lighting.exposure);
        if LOW_POWER {
            look.apply_builtins(view);
            return;
        }
        let sun_dir = lighting.sun.direction;
        let contact_strength = if mood == Mood::Night { 0.30 } else { 0.45 };
        look.contact_shadows(
            ContactShadows::sun([sun_dir.x, sun_dir.y, sun_dir.z])
                .max_distance(0.38)
                .strength(contact_strength),
        )
        .apply(view);
    }
}

/// Builds the 3D solids producer with shadows, local lamps, GPU surface patterns,
/// clouds, and backlit foliage translucency enabled.
pub fn solids() -> Solids {
    courtyard::<LOW_POWER_BUILD>()
}

fn courtyard<const LOW_POWER: bool>() -> Solids {
    let mut solids = Solids::new();
    let shadows = Shadows::new().distance(38.0);
    solids.shadows(if LOW_POWER {
        shadows.cascades(2).size(512)
    } else {
        shadows
            .size(1024)
            .quality(ShadowQuality::High)
            .filter_radius(1.6)
    });
    solids.effects();
    solids.translucency();
    solids.dither_discard(false);
    solids.lamps();

    let terrain = Shape::heightfield(36, 36, 120.0, 120.0, |x, z| {
        let r2 = x * x + z * z;
        // Flat meadow floor under the terrace, rising gently into rolling hills beyond 12 m.
        let flat = ((r2 - 110.0) / 220.0).clamp(0.0, 1.0);
        let (sx, cx) = sin_cos(x * 0.09 + 0.6);
        let (sz, cz) = sin_cos(z * 0.08 - 0.4);
        let (sx2, _) = sin_cos(x * 0.17 - z * 0.12);
        flat * (2.6 + 2.4 * sx * cz + 1.6 * cx * sz + 0.9 * sx2)
    });

    let brazier_profile = [
        [0.44, 0.0],
        [0.44, 0.14],
        [0.34, 0.24],
        [0.24, 0.52],
        [0.32, 0.72],
        [0.40, 0.84],
    ];

    let shapes = [
        terrain,
        Shape::beveled_cuboid(Vec3::new(6.4, 0.56, 6.4), 0.14),
        Shape::beveled_cuboid(Vec3::new(5.8, 0.09, 5.8), 0.04),
        Shape::beveled_cuboid(Vec3::new(5.8, 0.24, 0.24), 0.06),
        Shape::beveled_cuboid(Vec3::new(0.24, 0.24, 5.32), 0.06),
        Shape::arch(2.1, 3.1, 0.42, 0.58, 16),
        Shape::beveled_cuboid(Vec3::new(1.12, 1.54, 1.12), 0.08),
        Shape::gable_roof(1.16, 1.38, 1.18, 0.26),
        Shape::beveled_cuboid(Vec3::new(0.26, 0.85, 0.26), 0.05),
        Shape::beveled_cuboid(Vec3::new(1.62, 0.14, 1.22), 0.05),
        Shape::plane(1.44, 1.04),
        Shape::cylinder(0.14, 0.65, 12),
        Shape::cone(0.72, 1.15, 12),
        Shape::lathe(&brazier_profile, 20),
        Shape::torus(0.36, 0.06, 20, 10),
        Shape::sphere(0.26, 20),
        Shape::capsule(0.28, 0.26, 20),
        Shape::grass_tuft(9, 0.34, 0.52),
        Shape::wedge(Vec3::new(1.1, 0.52, 0.95)),
    ];
    for (shape, id) in shapes.into_iter().zip([
        TERRAIN,
        PLINTH,
        COURT,
        CURB_X,
        CURB_Z,
        ARCHWAY,
        TOWER,
        GABLE,
        CHIMNEY,
        BASIN_RIM,
        BASIN_WATER,
        TRUNK,
        FOLIAGE,
        BRAZIER,
        RING,
        ORB,
        ROVER_BODY,
        TUFT,
        RAMP,
    ]) {
        assert_eq!(solids.shape(shape), id, "shapes registered in order");
    }

    let materials = [
        Material::new([0.16, 0.30, 0.11])
            .roughness(0.90)
            .pattern(SurfacePattern::Grass, 3.5, 0.85),
        Material::new([0.66, 0.60, 0.51]).roughness(0.84).pattern(
            SurfacePattern::Stone,
            1.25,
            0.72,
        ),
        Material::new([0.74, 0.66, 0.55]).roughness(0.80).pattern(
            SurfacePattern::Cobble,
            1.125,
            0.55,
        ),
        Material::new([0.86, 0.80, 0.70]).roughness(0.84).pattern(
            SurfacePattern::Stucco,
            1.5,
            0.75,
        ),
        Material::new([0.62, 0.23, 0.13])
            .roughness(0.62)
            .clearcoat(0.16)
            .pattern(SurfacePattern::Shingles, 0.875, 0.85),
        Material::new([0.52, 0.22, 0.16]).roughness(0.82).pattern(
            SurfacePattern::Brick,
            0.75,
            0.85,
        ),
        Material::new([0.34, 0.21, 0.12]).roughness(0.80).pattern(
            SurfacePattern::Planks,
            0.75,
            0.80,
        ),
        Material::new([0.07, 0.32, 0.42])
            .roughness(0.08)
            .clearcoat(0.92)
            .pattern(SurfacePattern::Water, 1.0, 0.90),
        Material::new([0.14, 0.32, 0.15])
            .roughness(0.76)
            .sway(0.05)
            .translucency(0.45),
        Material::new([0.24, 0.46, 0.17])
            .roughness(0.72)
            .sway(0.08)
            .translucency(0.62),
        Material::new([0.22, 0.44, 0.14])
            .roughness(0.74)
            .sway(0.11)
            .translucency(0.70),
        Material::new([0.88, 0.68, 0.26])
            .metallic(0.90)
            .roughness(0.24),
        Material::new([0.10, 0.48, 0.56])
            .roughness(0.26)
            .clearcoat(0.55),
        Material::new([1.0, 0.90, 0.72])
            .roughness(0.20)
            .casts(false),
    ];
    for (material, id) in materials.into_iter().zip([
        GRASS,
        LIMESTONE,
        FLAGSTONE,
        STUCCO,
        TERRACOTTA,
        BRICK,
        CEDAR,
        WATER,
        PINE_DARK,
        PINE_BRIGHT,
        TUFT_GREEN,
        BRASS,
        GLAZE,
        LANTERN,
    ]) {
        assert_eq!(
            solids.material(material),
            id,
            "materials registered in order"
        );
    }
    solids
}

impl<const LOW_POWER: bool> WebGame for Courtyard<LOW_POWER> {
    fn renderer(capabilities: Capabilities, generation: u32, lifetime: u64) -> Renderer {
        Renderer::for_post(capabilities, generation, lifetime)
    }

    fn producers(renderer: &mut Renderer) {
        renderer.add(courtyard::<LOW_POWER>());
        if LOW_POWER {
            renderer.add(exact_game_post::post!(lit; builtins));
        } else {
            renderer.add(
                exact_game_post::post!(lit; builtins, AmbientOcclusion, ContactShadows, Bloom),
            );
        }
        renderer.light(ViewId(0));
    }

    fn identity() -> Identity {
        IDENTITY
    }
}

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(TheGame);

/// The window's keys, as the page binds them in `page.mjs`.
#[cfg(not(target_arch = "wasm32"))]
pub fn bindings() -> exact_game_native::Bindings {
    let mut bindings = exact_game_native::Bindings::new();
    for (action, key) in [
        ("left", "ArrowLeft"),
        ("left", "KeyA"),
        ("right", "ArrowRight"),
        ("right", "KeyD"),
        ("forward", "ArrowUp"),
        ("forward", "KeyW"),
        ("back", "ArrowDown"),
        ("back", "KeyS"),
        ("mood", "Space"),
    ] {
        let bound = bindings.bind_action(Player(0), action, key);
        bound.expect("the keys are distinct");
    }
    bindings
}
