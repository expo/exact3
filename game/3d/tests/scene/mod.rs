//! The example: lit primitives on a plane under a sun, a fill and a day sky, with
//! a sprite over them. Native tests and the page build it from this one text.
#![allow(dead_code)]

use exact_game_2d::{Atlas, Sprite, Sprites};
use exact_game_3d::{
    AlphaMode, Environment, Fill, Material, MaterialId, Shadows, Shape, ShapeId, Solid, Solids,
    Sun, Vertex,
};
use exact_game_core::math::{Pose, Quat, Vec2, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, Post, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{Place, Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Frame, Handle, PresentTarget, SampleCount, TextureDesc, TextureUsage,
};

/// The view's size in pixels.
pub const SIZE: [u32; 2] = [64, 48];

/// How many solids beside the example's own, and whether every solid turns
/// each tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Args {
    pub count: u32,
    pub moving: bool,
}

/// The shadowed example's own: how far its sun is turned from the example's,
/// for `present`. The unshadowed example registers none.
pub mod shade {
    use exact_game_core::*;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
    pub struct Shade {
        pub turn: f32,
    }

    components! { resources: [Shade] }
}
pub use shade::Shade;

/// The shapes and materials the producer is given, in this order.
pub const PLANE: ShapeId = ShapeId(0);
pub const CUBE: ShapeId = ShapeId(1);
pub const SPHERE: ShapeId = ShapeId(2);
pub const CYLINDER: ShapeId = ShapeId(3);
pub const CAPSULE: ShapeId = ShapeId(4);
pub const LEAF: ShapeId = ShapeId(5);
pub const GRASS: MaterialId = MaterialId(0);
pub const PAINT: MaterialId = MaterialId(1);
pub const GOLD: MaterialId = MaterialId(2);
pub const CHALK: MaterialId = MaterialId(3);
pub const CUT: MaterialId = MaterialId(4);

pub fn solids() -> Solids {
    with_ground(grass())
}

fn grass() -> Material {
    Material::new([0.25, 0.4, 0.15]).roughness(0.9)
}

fn with_ground(ground: Material) -> Solids {
    let mut solids = Solids::new();
    solids.shape(Shape::plane(6.0, 6.0));
    solids.shape(Shape::cuboid(Vec3::splat(0.5)));
    solids.shape(Shape::sphere(0.5, 24));
    solids.shape(Shape::cylinder(0.4, 0.5, 20));
    solids.shape(Shape::capsule(0.3, 0.4, 20));
    // A square whose one corner is transparent: a cut-out draws the rest.
    let corners = [
        (-0.6, 0.0, 0),
        (0.6, 0.0, 255),
        (0.6, 1.2, 255),
        (-0.6, 1.2, 255),
    ];
    solids.shape(Shape {
        vertices: corners
            .map(|(x, y, alpha)| {
                Vertex::new(Vec3::new(x, y, 0.0), Vec3::Z).colour([255, 255, 255, alpha])
            })
            .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
    });
    solids.material(ground);
    solids.material(Material::new([0.7, 0.1, 0.08]).roughness(0.4));
    solids.material(
        Material::new([1.0, 0.78, 0.34])
            .metallic(1.0)
            .roughness(0.3),
    );
    solids.material(Material::new([0.8, 0.8, 0.8]).roughness(1.0));
    let leaf = Material::new([0.2, 0.6, 0.2]).alpha(AlphaMode::CutOut(0.5));
    solids.material(leaf.double_sided(true));
    solids
}

/// The shadowed example's producer: the example's, with the sun's cascades.
pub fn shadowed_solids() -> Solids {
    let mut solids = solids();
    solids.shadows(Shadows::new());
    solids
}

/// What each entity is: the sprite's first, then the example's solids, then
/// the extra ones.
const PLACED: [(ShapeId, MaterialId, [f32; 3]); 6] = [
    (CUBE, PAINT, [-1.6, 0.5, 0.0]),
    (SPHERE, GOLD, [0.0, 0.5, 0.4]),
    (CYLINDER, PAINT, [1.6, 0.5, -0.2]),
    (CAPSULE, CHALK, [-0.6, 0.7, -1.8]),
    (LEAF, CUT, [1.0, 0.0, -2.2]),
    (CUBE, PAINT, [0.9, 0.5, 1.6]),
];

/// A team's colour, which the solid an entity shows wears in place of its
/// material's base colour.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Team {
    pub colour: [u8; 3],
}

components! { saved: [Team] }

/// The example, its sun casting shadows when `SHADED`.
pub struct Example<const SHADED: bool>;

impl<const SHADED: bool> Game for Example<SHADED> {
    type Args = Args;
    fn registration() -> Registration {
        let registration = Registration::new()
            .list(exact_game_2d::list())
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(exact_game_post::grade_list())
            .list(exact_game_post::tone_map_list())
            .list(list());
        match SHADED {
            true => registration.list(shade::list()),
            false => registration,
        }
    }
    fn setup(w: &mut World, args: &Args) {
        if SHADED {
            w.insert_resource(Shade { turn: 0.0 });
        }
        let at = |x: f32, y: f32, z: f32| {
            Transform(Pose {
                translation: Vec3::new(x, y, z),
                ..Pose::IDENTITY
            })
        };
        w.spawn(at(-2.0, 1.4, 2.5));
        for (n, (_, _, [x, y, z])) in PLACED.into_iter().enumerate() {
            let entity = w.spawn(at(x, y, z));
            // The last cube wears a team's colour.
            if n + 1 == PLACED.len() {
                w.insert(
                    entity,
                    Team {
                        colour: [25, 50, 205],
                    },
                );
            }
        }
        for n in 0..args.count {
            let (column, row) = ((n % 100) as f32, (n / 100) as f32);
            w.spawn(at(column * 0.3 - 15.0, 0.1, -4.0 - row * 0.3));
        }
    }
    fn tick(w: &mut World, _: &Input, args: &Args) {
        if args.moving {
            let turn = Quat::from_axis_angle(Vec3::Y, 0.05);
            w.query::<&mut Transform>()
                .for_each(|mut t| t.0.rotation = turn * t.0.rotation);
        }
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let turn = if SHADED {
                out.resource::<Shade>(w).turn
            } else {
                0.0
            };
            let sun = Sun::new(Vec3::new(-0.4 + turn, -1.0, -0.3), 100_000.0).shadows(SHADED);
            out.instance("sun").look(sun);
            let fill = Fill::new(Vec3::new(0.6, -0.3, 0.5), 15_000.0);
            out.instance("fill").look(Fill {
                colour: [0.8, 0.9, 1.0],
                ..fill
            });
            out.instance("sky").look(Environment::day());
            out.instance("ground")
                .look(Place(Pose::IDENTITY))
                .look(Solid::new(PLANE, GRASS));
        });
        p.each::<Transform>(w, |entity, _, out| {
            let n = entity.index as usize;
            if n == 0 {
                out.look(Sprite::cell(0, Vec2::splat(0.6)));
                return;
            }
            let solid = match PLACED.get(n - 1) {
                Some((shape, material, _)) => Solid::new(*shape, *material),
                None => Solid::new([CUBE, SPHERE][n % 2], [PAINT, GOLD][n / 2 % 2]),
            };
            match w.get::<Team>(entity) {
                Some(team) => {
                    let [r, g, b] = team.colour.map(|c| c as f32 / 255.0);
                    out.look(solid.base([r, g, b, 1.0]))
                }
                None => out.look(solid),
            };
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        let pose = Pose {
            translation: Vec3::new(0.0, 3.2, 6.5),
            rotation: Quat::from_axis_angle(Vec3::X, -0.42),
            ..Pose::IDENTITY
        };
        v.camera(Camera::new(pose, Lens::perspective(0.9, 0.1)));
        v.post(Grade {
            exposure: -15.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

/// The example's simulation, its lit view and a renderer of its producers, two
/// ticks in.
pub fn prepare(args: Args) -> (Sim, View, Renderer) {
    prepare_with(args, solids())
}

/// As `prepare`, with the producer given.
pub fn prepare_with(
    args: Args,
    solids: impl exact_game_render_core::Producer,
) -> (Sim, View, Renderer) {
    prepare_as::<false>(args, solids)
}

/// As `prepare_with`, of the example shadowed or not.
pub fn prepare_as<const SHADED: bool>(
    args: Args,
    solids: impl exact_game_render_core::Producer,
) -> (Sim, View, Renderer) {
    let mut sim = Sim::new::<Example<SHADED>>(args, 1, Identity::default()).unwrap();
    let size = Size {
        width: SIZE[0] as f32,
        height: SIZE[1] as f32,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(solids);
    renderer.add(Sprites::new(Atlas::flat(1, 1, &[[230, 200, 40, 255]])));
    renderer.add(Post::builtins().lit());
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    (sim, view, renderer)
}

/// A frame of the view into the host's target, which `create` makes first, and
/// the target read back after it.
pub fn draw(sim: &Sim, view: &View, renderer: &mut Renderer, phase: f32, create: bool) -> Frame {
    let target = Handle::new(0, 1);
    let mut frame = renderer.frame(sim, view, phase, PresentTarget::SharedTexture(target));
    if create {
        let desc = TextureDesc {
            size: exact_gpu_device::Size {
                width: SIZE[0],
                height: SIZE[1],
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

/// Each pair draws the first frame and one half a tick into the next.
/// The page replays the same pairs through WebGPU, including the grid shader.
pub fn frames() -> Vec<Frame> {
    let mut frames = frames_with(solids());
    frames.extend(frames_of::<true>(shadowed_solids()));
    for cell in [0.0, 2.0] {
        let mut grid = with_ground(grass().grid(cell, 0.055, 0.28));
        grid.effects();
        frames.extend(frames_with(grid));
    }
    frames
}

pub fn frames_with(solids: Solids) -> Vec<Frame> {
    frames_of::<false>(solids)
}

pub fn frames_of<const SHADED: bool>(solids: Solids) -> Vec<Frame> {
    let args = Args {
        count: 0,
        moving: true,
    };
    let (mut sim, mut view, mut renderer) = prepare_as::<SHADED>(args, solids);
    let first = draw(&sim, &view, &mut renderer, 1.0, true);
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let half = draw(&sim, &view, &mut renderer, 0.5, false);
    vec![first, half]
}
