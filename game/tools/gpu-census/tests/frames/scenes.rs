//! The two scenes the frames check draws: a planar one with sprites, shapes,
//! tiles and text, and a spatial one with solids, the sun's shadows and a post
//! effect.
use exact_game_2d::{Atlas, Shape as Drawn, Sprite, Sprites, Text};
use exact_game_3d::{Material, MaterialId, Shadows, Shape, ShapeId, Solid, Solids, Sun};
use exact_game_core::math::{Pose, Quat, Vec2, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, Post, ToneCurve, ToneMap, ViewPost, Vignette};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_game_tiles::{Cell, Layer, SOLID, TileLayer, Tiles};
use exact_gpu_device::{
    Command, Frame, Handle, PresentTarget, SampleCount, Size as Pixels, TextureDesc, TextureUsage,
};

pub const SIDE: u32 = 64;

/// What makes a scene's simulation, its view and its renderer.
pub type Make = fn() -> (Sim, View, Renderer);

pub struct Scene {
    pub name: &'static str,
    pub make: Make,
    /// What the scene claims each picture shows: each feature, and the scene drawn
    /// with that feature suppressed alone.
    pub features: Vec<(&'static str, Make)>,
}

/// The planar scene's features a variant leaves out, by bit.
const TEXT: u8 = 1;
const GROUND: u8 = 2;
const CIRCLE: u8 = 4;
const SPRITES: u8 = 8;
/// The spatial scene's.
const SHADOW: u8 = 1;
const VIGNETTE: u8 = 2;
const MOVERS: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Mover(pub u32);

components! { saved: [Mover] }

fn spawn_movers(w: &mut World, count: u32, spread: f32) {
    for n in 0..count {
        let at = Vec3::new(spread * (n as f32 - 1.0), 0.5, 0.0);
        let entity = w.spawn(Transform(Pose {
            translation: at,
            ..Pose::IDENTITY
        }));
        w.insert(entity, Mover(n));
    }
}

fn step_movers(w: &mut World) {
    w.query::<(&Mover, &mut Transform)>()
        .for_each(|(m, mut t)| {
            t.0.translation += Vec3::new(0.05 * (m.0 as f32 - 1.0), 0.02, 0.0);
        });
}

struct Planar<const HIDE: u8>;

impl<const HIDE: u8> Game for Planar<HIDE> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_2d::list())
            .list(exact_game_tiles::list())
            .list(exact_game_render_core::list())
            .list(list())
            .paged::<Layer>()
    }
    fn setup(w: &mut World, _: &()) {
        let legend = [
            ('.', Cell::EMPTY),
            (
                '#',
                Cell {
                    tile: 1,
                    flags: SOLID,
                },
            ),
        ];
        let layer = Layer::from_text([-4, -4], "########\n#......#\n#..##..#\n########", &legend);
        w.insert_resource(layer.unwrap());
        spawn_movers(w, 3, 1.5);
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        step_movers(w);
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let layer = out.resource::<Layer>(w);
            if HIDE & GROUND == 0 {
                out.instance("ground").look(TileLayer::new(&layer));
            }
            if HIDE & TEXT == 0 {
                out.instance("title")
                    .look(Text::new("FRAMES", 0.6, [250, 240, 200, 255]));
            }
        });
        p.each::<Mover>(w, |_, mover, out| match mover.0 {
            1 if HIDE & CIRCLE == 0 => {
                out.look(Drawn::circle(0.4, [90, 200, 120, 255]));
            }
            0 | 2 if HIDE & SPRITES == 0 => {
                let size = [Vec2::splat(0.8), Vec2::new(0.6, 1.0)][mover.0 as usize / 2];
                out.look(Sprite::cell(mover.0 as u16 / 2, size));
            }
            _ => (),
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}

fn atlas() -> Atlas {
    Atlas::flat(
        1,
        2,
        &[
            [120, 210, 255, 255],
            [255, 210, 90, 255],
            [90, 140, 210, 255],
            [20, 24, 32, 255],
        ],
    )
}

fn planar_make<const HIDE: u8>() -> (Sim, View, Renderer) {
    let sim = Sim::new::<Planar<HIDE>>((), 1, Identity::default()).unwrap();
    let view = View::new(ViewId(0), square(), 1.0);
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    renderer.record_selections().unwrap();
    renderer.add(Tiles::new(atlas()));
    renderer.add(Sprites::new(atlas()).shapes().text());
    (sim, view, renderer)
}

pub fn planar() -> Scene {
    Scene {
        name: "planar",
        make: planar_make::<0>,
        features: vec![
            ("text", planar_make::<TEXT>),
            ("the tile ground", planar_make::<GROUND>),
            ("the circle", planar_make::<CIRCLE>),
            ("the sprites", planar_make::<SPRITES>),
        ],
    }
}

/// The seed: the planar scene claiming a feature its variant does not suppress.
pub fn planar_claiming_nothing() -> Scene {
    Scene {
        name: "planar",
        make: planar_make::<0>,
        features: vec![("a feature left in", planar_make::<0>)],
    }
}

struct Spatial<const HIDE: u8>;

impl<const HIDE: u8> Game for Spatial<HIDE> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_post::list())
            .list(exact_game_post::grade_list())
            .list(exact_game_post::tone_map_list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn(Transform(Pose::IDENTITY));
        spawn_movers(w, 3, 2.5);
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        step_movers(w);
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let sun = Sun::new(Vec3::new(1.0, -1.5, 0.4), 1000.0).shadows(HIDE & SHADOW == 0);
            out.instance("sun").look(sun);
            out.instance("ground")
                .look(Solid::new(ShapeId(0), MaterialId(0)));
        });
        p.each::<Mover>(w, |_, mover, out| {
            if HIDE & MOVERS == 0 {
                out.look(Solid::new(ShapeId(1), MaterialId(1 + mover.0 % 2)));
            }
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        // From ten metres above, looking down, sixteen metres across.
        let pose = Pose {
            translation: Vec3::new(0.0, 10.0, 0.0),
            rotation: Quat::from_axis_angle(Vec3::X, -std::f32::consts::FRAC_PI_2),
            ..Pose::IDENTITY
        };
        v.camera(Camera::new(pose, Lens::orthographic(16.0)));
        // Exposed and tone mapped, so the sun's light leaves the picture unclipped.
        v.post(Grade {
            exposure: -10.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
        if HIDE & VIGNETTE != 0 {
            return;
        }
        v.post(Vignette {
            strength: 0.6,
            ..Vignette::default()
        });
    }
}

fn spatial_make<const HIDE: u8>() -> (Sim, View, Renderer) {
    let sim = Sim::new::<Spatial<HIDE>>((), 1, Identity::default()).unwrap();
    let view = View::new(ViewId(0), square(), 1.0).lit();
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    renderer.record_selections().unwrap();
    let mut solids = Solids::new();
    solids.shape(Shape::plane(20.0, 20.0));
    solids.shape(Shape::cuboid(Vec3::splat(0.5)));
    solids.material(Material::new([0.9; 3]).roughness(1.0));
    solids.material(Material::new([0.8, 0.2, 0.1]).roughness(0.6));
    solids.material(Material::new([0.2, 0.4, 0.9]).roughness(0.4));
    solids.shadows(Shadows::new().cascades(1).size(256).distance(20.0));
    renderer.add(solids);
    renderer.add(Post::builtins().lit());
    renderer.light(ViewId(0));
    (sim, view, renderer)
}

pub fn spatial() -> Scene {
    Scene {
        name: "spatial",
        make: spatial_make::<0>,
        features: vec![
            ("the sun's shadow", spatial_make::<SHADOW>),
            ("the vignette", spatial_make::<VIGNETTE>),
            ("the moving solids", spatial_make::<MOVERS>),
        ],
    }
}

fn square() -> Size {
    Size {
        width: SIDE as f32,
        height: SIDE as f32,
    }
}

pub fn advance(sim: &mut Sim, view: &mut View, renderer: &mut Renderer) {
    renderer.advance(sim, &mut [view], 1, &Settings::default());
}

/// A frame of the view into the host's texture, made with the first frame, and
/// read back as id 1.
pub fn frame(sim: &Sim, view: &View, renderer: &mut Renderer, first: bool) -> Frame {
    let target = Handle::new(0, 1);
    let mut frame = renderer.frame(sim, view, 1.0, PresentTarget::SharedTexture(target));
    if first {
        let desc = TextureDesc {
            size: Pixels {
                width: SIDE,
                height: SIDE,
            },
            format: TARGET_FORMAT,
            usage: TextureUsage::RENDER_ATTACHMENT
                | TextureUsage::COPY_SRC
                | TextureUsage::TEXTURE_BINDING,
            samples: SampleCount::One,
            layers: 0,
        };
        frame
            .commands
            .insert(0, Command::CreateTexture(target, desc));
    }
    frame.commands.push(Command::ReadTexture {
        texture: target,
        into: 1,
    });
    frame
}
