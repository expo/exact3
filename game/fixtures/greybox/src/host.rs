//! What draws and sounds the field, which the page and the window share: the
//! solids producer with the field's shapes and materials, the lit post, and the
//! sound bank.

use exact_game_3d::{Material, MaterialId, Shape, ShapeId, Solids, Vertex};
use exact_game_audio::{Audio, Envelope, Filter, Noise, Oscillator, SoundId, Source, Wave};
use exact_game_core::math::Vec3;
use exact_game_core::ViewId;
use exact_game_render_core::Renderer;

/// The shapes the producer is given, in this order.
pub const GROUND: ShapeId = ShapeId(0);
pub const CAPSULE: ShapeId = ShapeId(1);
pub const CUBE: ShapeId = ShapeId(2);
pub const BALL: ShapeId = ShapeId(3);
/// The materials, in this order.
pub const GRID: MaterialId = MaterialId(0);
pub const CLAY: MaterialId = MaterialId(1);
pub const WOOD: MaterialId = MaterialId(2);
pub const GLASS: MaterialId = MaterialId(3);

/// A footstep: a short burst of noise.
pub const FOOTSTEP: SoundId = SoundId::named("greybox.footstep");
/// The chime a beacon sounds when it is lit, and its overtone.
pub const CHIME: SoundId = SoundId::named("greybox.chime");
pub const OVERTONE: SoundId = SoundId::named("greybox.overtone");
/// Wind: noise held for as long as the field is shown.
pub const WIND: SoundId = SoundId::named("greybox.wind");

/// The sound bank: the footstep and the wind are noise through a low-pass
/// filter, at 650 Hz and 380 Hz.
pub fn sounds() -> Audio {
    let envelope = |attack, decay, sustain, release| Envelope {
        attack,
        decay,
        sustain,
        release,
    };
    let sine = |hz, seconds, release| {
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz,
            seconds,
            envelope: envelope(0.005, 0.15, 0.0, release),
        })
    };
    let noise = |seconds, envelope| Source::Noise(Noise { seconds, envelope });
    Audio::new()
        .sound(
            "greybox.footstep",
            noise(0.09, envelope(0.002, 0.15, 0.0, 0.08)),
        )
        .sound("greybox.chime", sine(880.0, 0.8, 0.7))
        .sound("greybox.overtone", sine(1320.0, 0.5, 0.45))
        .sound("greybox.wind", noise(2.0, envelope(0.0, 0.15, 1.0, 0.0)))
        .filter("greybox.footstep", Filter::low_pass(650.0))
        .filter("greybox.wind", Filter::low_pass(380.0))
}

/// The field's ground: forty metres a side, cells of a metre in the material's
/// colour at half, between lines of it at full. The grid is the game's own
/// geometry, coloured by vertex.
pub fn grid() -> Shape {
    const LINE: f32 = 0.02;
    let half = crate::FIELD;
    let mut shape = Shape {
        vertices: Vec::new(),
        indices: Vec::new(),
    };
    let mut quad = |x0: f32, z0: f32, x1: f32, z1: f32, shade: u8| {
        let base = shape.vertices.len() as u32;
        for (x, z) in [(x0, z0), (x0, z1), (x1, z1), (x1, z0)] {
            let colour = [shade, shade, shade, 255];
            shape
                .vertices
                .push(Vertex::new(Vec3::new(x, 0.0, z), Vec3::Y).colour(colour));
        }
        shape.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    };
    let cells = (2.0 * half) as i32;
    for i in 0..cells {
        for j in 0..cells {
            let (x, z) = (i as f32 - half, j as f32 - half);
            quad(x + LINE, z + LINE, x + 1.0 - LINE, z + 1.0 - LINE, 128);
        }
    }
    for i in 0..=cells {
        let at = i as f32 - half;
        quad(at - LINE, -half, at + LINE, half, 255);
        quad(-half, at - LINE, half, at + LINE, 255);
    }
    shape
}

/// The solids producer: the field's shapes and materials, in the order the ids
/// above name.
pub fn solids() -> Solids {
    let mut solids = Solids::new();
    // A page built with the seed `glow-dropped` draws no glow: a lit beacon is drawn as an unlit one.
    #[cfg(not(greybox_seed_glow_dropped))]
    solids.glows();
    let r = crate::RADIUS;
    let shapes = [
        grid(),
        Shape::capsule(r, crate::HEIGHT / 2.0 - r, 20),
        Shape::cuboid(Vec3::splat(0.5)),
        Shape::sphere(0.5, 24),
    ];
    for (shape, id) in shapes.into_iter().zip([GROUND, CAPSULE, CUBE, BALL]) {
        assert_eq!(solids.shape(shape), id, "the shapes are given in order");
    }
    let materials = [
        Material::new([0.5, 0.54, 0.6]).roughness(0.9),
        Material::new([0.8, 0.45, 0.15]).roughness(0.6),
        Material::new([0.55, 0.5, 0.42]).roughness(0.8),
        Material::new([0.15, 0.6, 0.8]).roughness(0.3),
    ];
    for (material, id) in materials.into_iter().zip([GRID, CLAY, WOOD, GLASS]) {
        assert_eq!(
            solids.material(material),
            id,
            "the materials are given in order"
        );
    }
    solids
}

/// Opt-in organic landscape solids built from deterministic boulder, canopy, and
/// ribbon shapes (`LLP 1232.007` D3) without altering the default greybox scene
/// or its web delivery bytes.
#[cfg(not(target_arch = "wasm32"))]
pub fn organic_landscape_solids() -> Solids {
    let mut solids = solids();
    solids.shape(Shape::boulder(1.2, 2, 11));
    solids.shape(Shape::canopy(1.75, 2.4, 5, 29));
    solids.shape(Shape::ribbon(
        &[
            Vec3::new(-4.0, 0.05, -3.0),
            Vec3::new(0.0, 0.05, -1.0),
            Vec3::new(4.0, 0.05, -2.5),
        ],
        0.45,
        0.08,
    ));
    solids
}

/// The field's producers: its solids and the lit post that exposes and
/// tone-maps them; both hosts attach the field's view as view 0.
pub fn producers(renderer: &mut Renderer) {
    renderer.add(solids());
    renderer.add(exact_game_post::post!(lit; builtins));
    #[cfg(feature = "screen-hud")]
    renderer.add(exact_game_2d::Sprites::screen_hud());
    renderer.light(ViewId(0));
}

#[cfg(not(target_os = "android"))]
impl exact_game_web::WebGame for crate::Greybox {
    fn renderer(
        capabilities: exact_game_web::Capabilities,
        generation: u32,
        lifetime: u64,
    ) -> exact_game_web::Renderer {
        exact_game_web::Renderer::for_post(capabilities, generation, lifetime)
    }
    fn producers(renderer: &mut exact_game_web::Renderer) {
        producers(renderer);
    }
    fn identity() -> exact_game_core::Identity {
        crate::IDENTITY
    }
}

#[cfg(target_arch = "wasm32")]
exact_game_web::export!(crate::Greybox);
#[cfg(target_arch = "wasm32")]
exact_game_web::export_bridge!();
#[cfg(target_arch = "wasm32")]
exact_game_web_sound::export!(sounds());
#[cfg(target_arch = "wasm32")]
exact_game_web::export_devices!(crate::bindings(), motion);
#[cfg(target_arch = "wasm32")]
exact_game_web::export_gamepad!();
