//! A directly declared scene for whole-grid and device checks.
#![allow(dead_code)]
pub mod buffers;
pub mod record;
pub mod reference;
pub mod shader;
pub mod slices;

use exact_game_3d::{Lamp, Material, Shape, Solid, Solids, Spot, Vertex};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::*;
use exact_gpu_device::{
    Capabilities, Command, Frame, Handle, PresentTarget, SampleCount, TextureDesc, TextureUsage,
};

#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Source {
    pub pose: Pose,
    pub colour: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub cone: [f32; 2],
    pub spot: bool,
    pub enabled: bool,
}
impl Default for Source {
    fn default() -> Self {
        Self {
            pose: Pose {
                translation: Vec3::new(0.0, 0.0, -2.0),
                ..Pose::IDENTITY
            },
            colour: [1.0; 3],
            intensity: 1.0,
            range: 3.0,
            cone: [0.3, 0.7],
            spot: false,
            enabled: true,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Data)]
pub struct State {
    pub lights: [Source; 272],
    pub count: u32,
    pub eye: Pose,
    pub near: f32,
    pub ortho: bool,
    pub cut: bool,
    pub height: f32,
    pub wall: f32,
}
impl Default for State {
    fn default() -> Self {
        Self {
            lights: [Source::default(); 272],
            count: 1,
            eye: Pose::IDENTITY,
            near: 0.1,
            ortho: false,
            cut: false,
            height: 6.0,
            wall: -4.0,
        }
    }
}
impl State {
    pub fn camera(&self) -> Camera {
        Camera::new(
            self.eye,
            if self.ortho {
                Lens::orthographic(self.height)
            } else {
                Lens::perspective(0.9, self.near)
            },
        )
    }
}
components! { resources: [State] }
pub struct Scene;
impl Game for Scene {
    type Args = State;
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_render_core::list())
    }
    fn setup(w: &mut World, a: &State) {
        w.insert_resource(*a);
    }
    fn tick(_: &mut World, _: &Input, _: &State) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let s = out.resource::<State>(w);
            out.instance("wall")
                .look(Solid::new(
                    exact_game_3d::ShapeId(0),
                    exact_game_3d::MaterialId(0),
                ))
                .look(Place(Pose {
                    translation: Vec3::new(0.0, 0.0, s.wall),
                    scale: Vec3::splat(if s.ortho {
                        s.height / 1000.0
                    } else {
                        s.wall.abs() / 1000.0
                    }),
                    ..Pose::IDENTITY
                }));
            for (i, l) in s.lights[..s.count as usize].iter().enumerate() {
                if !l.enabled {
                    continue;
                }
                let row = out.instance(&(i as u32)).look(Place(l.pose));
                if l.spot {
                    row.look(Spot::new(
                        l.colour,
                        l.intensity,
                        l.range,
                        l.cone[0],
                        l.cone[1],
                    ));
                } else {
                    row.look(Lamp::new(l.colour, l.intensity, l.range));
                }
            }
        });
    }
    fn view(w: &Read, out: &mut ViewTick) {
        let s = w.resource::<State>();
        out.camera(s.camera());
        if s.cut {
            out.cut_camera();
        }
    }
}
pub fn solids() -> Solids {
    let mut s = Solids::new();
    s.lamps();
    s.shape(Shape {
        vertices: [
            (-2000.0, -2000.0),
            (2000.0, -2000.0),
            (2000.0, 2000.0),
            (-2000.0, 2000.0),
        ]
        .map(|(x, y)| Vertex::new(Vec3::new(x, y, 0.0), Vec3::Z))
        .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
    });
    s.material(Material::new([0.65; 3]).roughness(1.0));
    s
}
pub fn view(size: [u32; 2]) -> View {
    View::new(
        ViewId(0),
        Size {
            width: size[0] as f32,
            height: size[1] as f32,
        },
        1.0,
    )
    .lit()
}
pub fn prepare(s: State, size: [u32; 2]) -> (Sim, View, Renderer) {
    let mut sim = Sim::new::<Scene>(s, 1, Identity::default()).unwrap();
    let mut v = view(size);
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    r.add(solids());
    r.add(Post::builtins().lit());
    r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
    (sim, v, r)
}
pub fn sync(sim: &mut Sim, v: &mut View, r: &mut Renderer, s: &State) {
    sim.edit(|w| *w.resource_mut::<State>() = *s);
    r.advance(sim, &mut [v], 0, &Settings::default());
}
pub fn draw(sim: &Sim, v: &View, r: &mut Renderer, size: [u32; 2], first: bool) -> Frame {
    let target = Handle::new(0, 1);
    let mut f = r.frame(sim, v, 1.0, PresentTarget::SharedTexture(target));
    if first {
        f.commands.insert(
            0,
            Command::CreateTexture(
                target,
                TextureDesc {
                    size: exact_gpu_device::Size {
                        width: size[0],
                        height: size[1],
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
