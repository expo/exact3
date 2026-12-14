use exact_game_2d::{write, Blend, PixelArt, Sprite, Sprites};
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::*;
use exact_game_render_core::{Filter, Place, Renderer};

#[derive(Clone, Copy, Data)]
struct Animation(u32);
components! { resources: [Animation] }

pub struct Scene;
fn at(x: f32, y: f32, z: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    }
}

impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_render_core::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Animation(0));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        w.resource_mut::<Animation>().0 += 1;
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let tick = out.resource::<Animation>(w).0;
            let cell = (tick / 2) % 2;
            let background = Sprite::in_layer(Filter::Nearest, 0, [0, 0, 8, 4], Vec2::new(16., 8.));
            out.instance("backdrop")
                .look(background)
                .look(Place(Pose::IDENTITY));
            let shadow = Sprite::cell(0, Vec2::new(5., 1.))
                .layer(1)
                .tint([0, 0, 0, 128])
                .blend(Blend::Alpha);
            out.instance("shadow")
                .look(shadow)
                .look(Place(at(0., -1., 0.)));
            let actor = Sprite::in_layer(Filter::Nearest, 1, [cell * 4, 0, 4, 4], Vec2::splat(4.))
                .layer(2)
                .pivot(Vec2::new(0.25, 0.5))
                .blend(Blend::Alpha);
            out.instance("actor")
                .look(actor)
                .look(Place(Pose::IDENTITY));
            let light = Sprite::cell(0, Vec2::ONE)
                .layer(3)
                .tint([255, 225, 80, 255]);
            out.instance("light")
                .look(light)
                .look(Place(at(-6.0 + (tick % 3) as f32, 2.0, 0.0)));
        });
    }
    fn view(_: &Read, view: &mut ViewTick) {
        view.camera(Camera::new(at(0., 0., 10.), Lens::orthographic(8.)));
    }
}

fn background() -> Vec<u8> {
    (0..32)
        .flat_map(|p| {
            if p % 8 < 4 {
                [32, 136, 168, 255]
            } else {
                [96, 176, 56, 255]
            }
        })
        .collect()
}

fn sheet(red: bool) -> Vec<u8> {
    let ink = if red {
        [240, 64, 48, 255]
    } else {
        [160, 64, 232, 255]
    };
    (0..32)
        .flat_map(|i| {
            let (x, y) = (i % 8, i / 8);
            if y == 1 || y == 2 && x % 4 == 1 + x / 4 {
                ink
            } else {
                [0; 4]
            }
        })
        .collect()
}

pub fn producers(renderer: &mut Renderer) {
    let pixel = PixelArt::new([16, 8])
        .integer_scale([9, 19, 29, 255])
        .snapping();
    renderer.add(
        Sprites::without_atlas()
            .layers(Filter::Nearest, 2, [8, 4])
            .pixel_art(pixel.clone()),
    );
    pixel.attach(renderer, ViewId(0));
    // Both 128-byte pages fit before the first draw. A later edit writes only one.
    renderer.layer_bound(256);
    write(renderer, Filter::Nearest, 0, [0, 0, 8, 4], &background());
    replace_sheet(renderer, true);
}

pub fn replace_sheet(renderer: &mut Renderer, red: bool) {
    write(renderer, Filter::Nearest, 1, [0, 0, 8, 4], &sheet(red));
}
