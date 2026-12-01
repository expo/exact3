#![forbid(unsafe_code)]
#![cfg(not(target_arch = "wasm32"))]
#[path = "../../2d/tests/common/mod.rs"]
mod host;
use exact_game_2d::{Atlas, Blend, Order};
use exact_game_core::*;
use exact_game_render_core::Renderer;
use exact_game_tiles::*;

#[derive(Clone, Copy, Default, PartialEq, Data)]
struct Mode {
    overlay: bool,
    entity: bool,
    style: u32,
}
components! { resources: [Mode], }
struct Picture;
impl Game for Picture {
    type Args = Mode;
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_tiles::list())
            .paged::<Layer>()
    }
    fn setup(w: &mut World, mode: &Mode) {
        w.insert_resource(*mode);
        w.insert_resource(layer(0));
        w.spawn(Transform(math::Pose::IDENTITY));
    }
    fn tick(_: &mut World, _: &Input, _: &Mode) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let mode = out.resource::<Mode>(w);
            if !mode.overlay && !mode.entity {
                let mut look = TileLayer::new(&out.resource::<Layer>(w));
                look.layer = mode.style as i16;
                look.order = Order::Key(mode.style as i32);
                look.blend = if mode.style == 0 {
                    Blend::Opaque
                } else {
                    Blend::Alpha
                };
                out.instance("ground").look(look);
            }
        });
        p.each::<Transform>(w, |_, _, out| {
            if out.resource::<Mode>(w).entity {
                let mut look = TileLayer::new(&w.resource::<Layer>());
                look.order = Order::Y;
                out.look(look);
            }
        });
    }
    fn view(w: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(math::Pose::IDENTITY, Lens::orthographic(4.0)));
        let mode = w.resource::<Mode>();
        if mode.overlay {
            let look = TileLayer::new(&w.resource::<Layer>());
            if mode.entity {
                let e = w.query::<&Transform>().iter().next().unwrap().0;
                v.look(e, look);
            } else {
                v.instance("ground").look(look);
            }
        }
    }
}
fn layer(n: i32) -> Layer {
    let mut l = Layer::default();
    l.set([8 * n, 0], Cell { tile: 1, flags: 0 });
    l
}
fn setup(overlay: bool, entity: bool, _seed: bool) -> (Sim, Renderer, View, View) {
    let sim = Sim::new::<Picture>(
        Mode {
            overlay,
            entity,
            style: 0,
        },
        0,
        Identity::default(),
    )
    .unwrap();
    let mut r = Renderer::new(Default::default(), 1, 1);
    let tiles = Tiles::new(Atlas::flat(1, 1, &[[255; 4]]));
    #[cfg(debug_assertions)]
    let tiles = {
        let mut tiles = tiles;
        if _seed {
            if overlay {
                tiles.seed_unscoped();
            } else {
                tiles.seed_retain_slots();
            }
        }
        tiles
    };
    r.add(tiles);
    (
        sim,
        r,
        host::view(32, 32, 1.0),
        View::new(
            ViewId(1),
            Size {
                width: 32.0,
                height: 32.0,
            },
            1.0,
        ),
    )
}
fn order_tile_at(pose: math::Pose) {
    let (mut sim, mut r, mut a, _) = setup(false, true, false);
    sim.edit(|w| {
        let entity = w.query::<&Transform>().iter().next().unwrap().0;
        w.require_mut::<Transform>(entity).0 = pose;
    });
    r.advance(&mut sim, &mut [&mut a], 0, &Settings::default());
    assert_eq!(r.counters().records_written, 1);
}

fn tile_pose() -> math::Pose {
    math::Pose {
        translation: math::Vec3::new(f32::NAN, 1.0, 0.0),
        ..math::Pose::IDENTITY
    }
}

#[test]
fn tile_order_reads_uploaded_y() {
    order_tile_at(tile_pose());
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "finite")]
fn seeded_tile_order_using_admitted_coordinates_is_refused() {
    order_tile_at(tile_pose().admitted());
}

#[test]
fn identical_tile_overlays_draw_in_both_views_and_beside_world_looks() {
    scope_check(false);
}
fn scope_check(seed: bool) {
    for entity in [false, true] {
        let (mut sim, mut r, mut a, mut b) = setup(true, entity, seed);
        r.advance(&mut sim, &mut [&mut a, &mut b], 0, &Settings::default());
        let mut gpu = host::gpu::open("tile scopes").expect("a device for the pixel check");
        host::gpu::attach(&mut gpu, 0, [32, 32]).unwrap();
        for v in [&a, &b] {
            let report = r.report(&sim, v, 1.0);
            let pixels =
                host::gpu::draw(&mut gpu, r.frame(&sim, v, 1.0, host::target(0, 1)), 0).unwrap();
            assert_eq!(pixels[12 * 32 + 20], [255; 4]);
            assert_eq!(report.seen.iter().filter(|s| s.overlay).count(), 1);
        }
    }
}
#[test]
fn retired_chunks_reuse_parts_before_new_chunks_take_them() {
    retirement_check(false);
}
fn retirement_check(seed: bool) {
    for (reverse, restyle) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut sim, mut r, mut v, _) = setup(false, false, seed);
        for n in 0..=1025 {
            sim.edit(|w| {
                w.insert_resource(layer(if reverse { -n } else { n }));
                if restyle {
                    w.resource_mut::<Mode>().style = n as u32 % 3;
                }
            });
            r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
        }
        sim.edit(|w| w.insert_resource(Layer::default()));
        r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
        assert!(r.report(&sim, &v, 1.0).seen.is_empty());
        sim.edit(|w| w.insert_resource(layer(0)));
        r.advance(&mut sim, &mut [&mut v], 0, &Settings::default());
        let mut gpu = host::gpu::open("reused tile parts").expect("a device for the pixel check");
        host::gpu::attach(&mut gpu, 0, [32, 32]).unwrap();
        let pixels =
            host::gpu::draw(&mut gpu, r.frame(&sim, &v, 1.0, host::target(0, 1)), 0).unwrap();
        assert_eq!(pixels[12 * 32 + 20], [255; 4]);
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_shared_scope_cache_is_refused() {
    assert!(std::panic::catch_unwind(|| scope_check(true)).is_err());
}
#[cfg(debug_assertions)]
#[test]
fn seeded_retired_part_leak_is_refused() {
    assert!(std::panic::catch_unwind(|| retirement_check(true)).is_err());
}
