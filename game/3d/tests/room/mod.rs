//! A room with three lamps and a spot, shared by native and page checks.
#![allow(dead_code)]
use exact_game_3d::{Lamp, Material, MaterialId, Shape, ShapeId, Solid, Solids, Spot, Vertex};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::*;
use exact_gpu_device::{
    Capabilities, Command, Frame, Handle, PresentTarget, SampleCount, TextureDesc, TextureUsage,
};

pub const SIZE: [u32; 2] = [96, 64];
#[derive(Clone, Copy, PartialEq, Data)]
pub struct Args {
    pub bright: u32,
    pub instances: u32,
    pub lamps: u32,
    pub moving: u32,
    pub intensity: f32,
    pub distance: f32,
    pub camera: bool,
    pub ortho: bool,
    pub sun: bool,
}
impl Default for Args {
    fn default() -> Self {
        Self {
            bright: u32::MAX,
            instances: 3,
            lamps: 4,
            moving: 0,
            intensity: 12.0,
            distance: 2.0,
            camera: false,
            ortho: false,
            sun: false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Data)]
pub struct Clock(pub u32);
components! { resources: [Args, Clock] }
pub struct Room;
impl Game for Room {
    type Args = Args;
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_render_core::list())
    }
    fn setup(w: &mut World, args: &Args) {
        w.insert_resource(*args);
        w.insert_resource(Clock(0));
    }
    fn tick(w: &mut World, _: &Input, _: &Args) {
        w.resource_mut::<Clock>().0 += 1;
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let a = *out.resource::<Args>(w);
            let clock = out.resource::<Clock>(w).0;
            if a.sun {
                out.instance("sun")
                    .look(exact_game_3d::Sun::new(Vec3::new(-0.4, -1.0, -0.3), 12.0).shadows(true));
            }
            out.instance("wall")
                .look(Solid::new(ShapeId(0), MaterialId(0)));
            for i in 0..a.instances {
                let p = Vec3::new((i % 3) as f32 * 1.4 - 1.4, (i / 3) as f32 - 0.7, 0.4);
                out.instance(&i)
                    .look(Solid::new(ShapeId(1), MaterialId(0)))
                    .look(Place(Pose {
                        translation: p,
                        ..Pose::IDENTITY
                    }));
            }
            for i in 0..a.lamps {
                let shift = if a.moving != 0 && i % a.moving == 0 {
                    clock as f32 * 0.12
                } else {
                    0.0
                };
                let p = Vec3::new(
                    if a.lamps == 1 {
                        shift
                    } else {
                        (i % 4) as f32 - 1.5 + shift
                    },
                    (i / 4 % 4) as f32 * 0.3,
                    a.distance,
                );
                let lamp = out.instance(&(1_000_000 + i)).look(Place(Pose {
                    translation: p,
                    ..Pose::IDENTITY
                }));
                let colour = if a.lamps == 1 {
                    [1.0; 3]
                } else {
                    [
                        [1.0, 0.15, 0.05],
                        [0.1, 1.0, 0.2],
                        [0.15, 0.25, 1.0],
                        [1.0; 3],
                    ][i as usize % 4]
                };
                let intensity = a.intensity * if i == a.bright { 1000.0 } else { 1.0 };
                if i == 3 {
                    lamp.look(Spot::new(colour, intensity, 8.0, 0.3, 0.7));
                } else {
                    lamp.look(Lamp::new(
                        colour,
                        intensity,
                        if a.lamps == 1 { 100.0 } else { 3.0 },
                    ));
                }
            }
        });
    }
    fn view(w: &Read, out: &mut ViewTick) {
        let a = w.resource::<Args>();
        let x = if a.camera {
            w.resource::<Clock>().0 as f32 * 0.1
        } else {
            0.0
        };
        let lens = if a.ortho {
            Lens::orthographic(6.0)
        } else {
            Lens::perspective(0.9, 0.1)
        };
        out.camera(Camera::new(
            Pose {
                translation: Vec3::new(x, 0.0, 6.0),
                ..Pose::IDENTITY
            },
            lens,
        ));
    }
}
pub fn solids() -> Solids {
    let mut s = Solids::new();
    s.lamps();
    s.shape(Shape {
        vertices: [(-4.0, -3.0), (4.0, -3.0), (4.0, 3.0), (-4.0, 3.0)]
            .map(|(x, y)| Vertex::new(Vec3::new(x, y, 0.0), Vec3::Z))
            .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
    });
    s.shape(Shape::cuboid(Vec3::splat(0.4)));
    s.material(Material::new([0.65, 0.65, 0.65]).roughness(1.0));
    s
}
pub fn prepare(a: Args, s: impl Producer) -> (Sim, View, Renderer) {
    let mut sim = Sim::new::<Room>(a, 1, Identity::default()).unwrap();
    let mut v = View::new(
        ViewId(0),
        Size {
            width: SIZE[0] as f32,
            height: SIZE[1] as f32,
        },
        1.0,
    )
    .lit();
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    r.add(s);
    r.add(Post::builtins().lit());
    r.advance(&mut sim, &mut [&mut v], 2, &Settings::default());
    (sim, v, r)
}
pub fn draw(sim: &Sim, v: &View, r: &mut Renderer, phase: f32, first: bool) -> Frame {
    let target = Handle::new(0, 1);
    let mut f = r.frame(sim, v, phase, PresentTarget::SharedTexture(target));
    if first {
        f.commands.insert(
            0,
            Command::CreateTexture(
                target,
                TextureDesc {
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
                },
            ),
        );
    }
    f.commands.push(Command::ReadTexture {
        texture: target,
        into: 1,
    });
    f
}
pub fn frames() -> Vec<Frame> {
    let (mut sim, mut v, mut r) = prepare(
        Args {
            moving: 4,
            ..Args::default()
        },
        solids(),
    );
    let first = draw(&sim, &v, &mut r, 1.0, true);
    r.advance(&mut sim, &mut [&mut v], 1, &Settings::default());
    let half = draw(&sim, &v, &mut r, 0.5, false);
    vec![first, half]
}
