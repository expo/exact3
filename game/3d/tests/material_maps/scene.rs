//! The same camera, material arrival and draw on native and WebAssembly.
use exact_game_3d::{Environment, Fog, ModelAssets, ModelLook, Solids, Sun};
use exact_game_asset::{Model, Shelf};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::Renderer;
use exact_gpu_device::{Command, Frame, Handle, PresentTarget};

#[derive(Clone, Copy, Default, Debug, PartialEq, Data)]
struct Override(bool);
components! { resources: [Override] }
struct Plane;
impl Game for Plane {
    type Args = Override;
    fn registration() -> Registration {
        Registration::new().list(exact_game_3d::list()).list(list())
    }
    fn setup(world: &mut World, args: &Override) {
        world.insert_resource(*args);
    }
    fn tick(_: &mut World, _: &Input, _: &Override) {}
    fn present(read: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let mut look = ModelLook::of(Model::named("plane.glb"));
            if out.resource::<Override>(read).0 {
                look = look
                    .base([0.2, 0.5, 0.8, 1.0])
                    .emissive([0.6, 0.3, 0.2])
                    .roughness(0.5)
                    .metallic(0.4);
            }
            out.instance("plane").look(look);
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.4, -0.5, -1.0), 2.0));
            out.instance("sky").look(Environment {
                zenith: [0.35; 3],
                horizon: [0.35; 3],
                ground: [0.35; 3],
                sun_disc: 0.0,
                ambient: 1.0,
                fog: Fog::default(),
            });
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::Z,
                ..Pose::IDENTITY
            },
            Lens::orthographic(2.0),
        ));
    }
}

#[path = "../probe/target.rs"]
mod target;
use target::{read_scene, SIDE};

pub fn render(
    overridden: bool,
    catalogue: &[u8],
    record: impl Fn(u64) -> Vec<u8>,
) -> (Frame, Frame) {
    let assets = ModelAssets::new(Shelf::default(), catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    renderer.layer_bound(4 << 20);
    renderer.add(solids);
    renderer.add(Post::builtins().lit());
    let mut arrival = assets.group("start", 65536).unwrap();
    while let Some(digest) = {
        let next = arrival.wanted().next();
        next
    } {
        arrival.record(digest, record(digest)).unwrap();
    }
    while !arrival.step(&mut renderer).unwrap() {
        assert!(arrival.written() <= 65536);
    }
    let mut sim = Sim::new::<Plane>(Override(overridden), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: SIDE as f32,
            height: SIDE as f32,
        },
        1.0,
    )
    .lit();
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let target = Handle::new(0, 1);
    let mut frame = renderer.frame(&sim, &view, 1.0, PresentTarget::SharedTexture(target));
    read_scene(&mut frame, target);
    let mut steady = renderer.frame(&sim, &view, 1.0, PresentTarget::SharedTexture(target));
    steady.commands.push(Command::ReadTexture {
        texture: target,
        into: 1,
    });
    (frame, steady)
}
