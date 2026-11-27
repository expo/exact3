//! A high-resolution device picture of a lamp, a close spot and an extinguished lamp.
#![cfg(not(target_arch = "wasm32"))]
mod device;
mod grid_scene;
mod room;
use exact_game_3d::{Lamp, MaterialId, ShapeId, Solid, Spot};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::Post;
use exact_game_render_core::{Place, Renderer};
struct Picture;
impl Game for Picture {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_render_core::list())
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(_: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            for (key, translation, rotation) in [
                (0, Vec3::ZERO, Quat::IDENTITY),
                (
                    1,
                    Vec3::new(0.0, -1.8, 2.0),
                    Quat::from_axis_angle(Vec3::X, -core::f32::consts::FRAC_PI_2),
                ),
                (
                    2,
                    Vec3::new(-3.0, 0.0, 2.0),
                    Quat::from_axis_angle(Vec3::Y, core::f32::consts::FRAC_PI_2),
                ),
                (
                    3,
                    Vec3::new(3.0, 0.0, 2.0),
                    Quat::from_axis_angle(Vec3::Y, -core::f32::consts::FRAC_PI_2),
                ),
            ] {
                out.instance(&key)
                    .look(Solid::new(ShapeId(0), MaterialId(0)))
                    .look(Place(Pose {
                        translation,
                        rotation,
                        ..Pose::IDENTITY
                    }));
            }
            for (key, x, z) in [(10, -1.3, 0.8), (11, 0.1, 1.5), (12, 1.4, 0.5)] {
                out.instance(&key)
                    .look(Solid::new(ShapeId(1), MaterialId(0)))
                    .look(Place(Pose {
                        translation: Vec3::new(x, -1.4, z),
                        scale: Vec3::splat(1.7),
                        ..Pose::IDENTITY
                    }));
            }
            out.instance("lamp")
                .look(Lamp::new([1.0, 0.55, 0.2], 18.0, 7.0))
                .look(Place(Pose {
                    translation: Vec3::new(-1.2, 0.4, 2.0),
                    ..Pose::IDENTITY
                }));
            out.instance("spot")
                .look(Spot::new([0.25, 0.55, 1.0], 1.0, 2.0, 0.3, 0.7))
                .look(Place(Pose {
                    translation: Vec3::new(1.0, 0.65, 0.05),
                    ..Pose::IDENTITY
                }));
            out.instance("out")
                .look(Lamp::new([0.2, 1.0, 0.3], 18.0, 0.0))
                .look(Place(Pose {
                    translation: Vec3::new(1.7, 0.4, 2.0),
                    ..Pose::IDENTITY
                }));
        });
    }
    fn view(_: &Read, out: &mut ViewTick) {
        out.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 0.0, 6.0),
                ..Pose::IDENTITY
            },
            Lens::perspective(0.9, 0.1),
        ));
    }
}
#[test]
#[ignore = "writes the requested device evidence"]
fn room_with_close_spot_and_zero_range_lamp() {
    let size = [768, 512];
    let mut sim = Sim::new::<Picture>((), 1, Identity::default()).unwrap();
    let mut v = grid_scene::view(size);
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(room::solids());
    r.add(Post::builtins().lit());
    r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
    let pixels = device::draw(
        &mut device::device().expect("picture needs an adapter"),
        &[grid_scene::draw(&sim, &v, &mut r, size, true)],
    )
    .remove(0);
    let mut ppm = format!("P6\n{} {}\n255\n", size[0], size[1]).into_bytes();
    ppm.extend(pixels.chunks_exact(4).flat_map(|p| p[..3].iter()).copied());
    std::fs::write(
        std::env::var("CLUSTER_PICTURE").expect("set CLUSTER_PICTURE"),
        ppm,
    )
    .unwrap();
}
