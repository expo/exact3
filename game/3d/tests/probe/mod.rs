//! A plane under stated light, drawn on this machine's adapter, and the float
//! scene it leaves before any effect reads it.
#![allow(dead_code)]

use crate::device;
use exact_game_3d::{Environment, Fog, Material, Shape, Solid, Solids, SolidsFault, Sun};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::{Place, Renderer};
use exact_gpu_device::{Capabilities, Handle, PresentTarget};
use std::f32::consts::FRAC_PI_2;

mod target;
pub use target::{read_scene, SIDE};

/// Where the camera is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub enum Camera3 {
    /// Orthographic, five metres above the plane, looking straight down.
    #[default]
    Above,
    /// Orthographic, five metres below it, looking straight up.
    Below,
    /// Perspective, at `height`, looking along -z at the plane stood up as a
    /// wall five metres away, or at the sky when there is no wall.
    Level,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Light {
    pub camera: Camera3,
    pub wall: bool,
    pub height: f32,
    /// The sun's illuminance, travelling down (or up, for `up`).
    pub lux: f32,
    pub up: bool,
    /// An environment of these zenith, horizon and ground, when any is lit.
    pub sky: [[f32; 3]; 3],
    pub ambient: f32,
    pub fog: [f32; 3],
    /// The plane's owner is mirrored: its scale is (-1, 1, 1).
    pub mirror: bool,
}

components! { resources: [Light] }

struct Probe;

impl Game for Probe {
    type Args = Light;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, light: &Light) {
        w.insert_resource(*light);
    }
    fn tick(_: &mut World, _: &Input, _: &Light) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let light = *out.resource::<Light>(w);
            if light.lux > 0.0 {
                let down = Vec3::new(0.0, if light.up { 1.0 } else { -1.0 }, 0.0);
                out.instance("sun").look(Sun::new(down, light.lux));
            }
            if light.sky.iter().flatten().any(|l| *l > 0.0) {
                let [zenith, horizon, ground] = light.sky;
                out.instance("sky").look(Environment {
                    zenith,
                    horizon,
                    ground,
                    sun_disc: 0.0,
                    ambient: light.ambient,
                    fog: Fog {
                        density: light.fog[0],
                        falloff: light.fog[1],
                        base: light.fog[2],
                    },
                });
            }
            let pose = match light.camera {
                Camera3::Level => Pose {
                    translation: Vec3::new(0.0, light.height, -5.0),
                    rotation: Quat::from_axis_angle(Vec3::X, FRAC_PI_2),
                    ..Pose::IDENTITY
                },
                _ => Pose::IDENTITY,
            };
            let pose = match light.mirror {
                true => Pose {
                    scale: Vec3::new(-1.0, 1.0, 1.0),
                    ..pose
                },
                false => pose,
            };
            if light.camera != Camera3::Level || light.wall {
                let plane = Solid::new(exact_game_3d::ShapeId(0), exact_game_3d::MaterialId(0));
                out.instance("plane").look(Place(pose)).look(plane);
            }
        });
    }
    fn view(w: &Read, v: &mut ViewTick) {
        let light = *w.resource::<Light>();
        let (y, turn, lens) = match light.camera {
            Camera3::Above => (5.0, -FRAC_PI_2, Lens::orthographic(4.0)),
            Camera3::Below => (-5.0, FRAC_PI_2, Lens::orthographic(4.0)),
            Camera3::Level => (light.height, 0.0, Lens::perspective(1.0, 0.1)),
        };
        let pose = Pose {
            translation: Vec3::new(0.0, y, 0.0),
            rotation: Quat::from_axis_angle(Vec3::X, turn),
            ..Pose::IDENTITY
        };
        v.camera(Camera::new(pose, lens));
    }
}

/// A renderer of a material's plane under `light`, a tick in.
pub fn prepare(light: Light, material: Material, faults: &[SolidsFault]) -> (Sim, View, Renderer) {
    let mut sim = Sim::new::<Probe>(light, 1, Identity::default()).unwrap();
    let size = Size {
        width: SIDE as f32,
        height: SIDE as f32,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let mut solids = Solids::new();
    solids.shape(Shape::plane(10.0, 10.0));
    solids.material(material);
    for fault in faults {
        solids.inject(*fault);
    }
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(solids);
    renderer.add(Post::builtins().lit());
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    (sim, view, renderer)
}

/// A material's plane under `light`: what the view presents, and the float
/// scene, as two pictures of `SIDE` by `SIDE`, the second of linear values.
pub fn draw(
    light: Light,
    material: Material,
    faults: &[SolidsFault],
) -> Option<(Vec<u8>, Vec<f32>)> {
    let mut gpu = device::device()?;
    let (sim, view, mut renderer) = prepare(light, material, faults);
    let target = Handle::new(0, 1);
    let mut frame = renderer.frame(&sim, &view, 1.0, PresentTarget::SharedTexture(target));
    read_scene(&mut frame, target);
    let mut read = device::draw(&mut gpu, &[frame]);
    let float = read.pop().unwrap();
    let float = float.chunks_exact(2);
    let float = float.map(|h| device::half(u16::from_le_bytes([h[0], h[1]])));
    Some((read.pop().unwrap(), float.collect()))
}

/// The float scene's red, green and blue at a pixel.
pub fn at(float: &[f32], x: u32, y: u32) -> [f32; 3] {
    let at = ((y * SIDE + x) * 4) as usize;
    [float[at], float[at + 1], float[at + 2]]
}
