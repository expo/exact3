//! Particles split ordinary spans at their place in the same order.
mod common;
use common::*;
use exact_game_2d::{Blend, Order, Sprite, Sprites};
use exact_game_core::{
    math::{Pose, Vec2},
    *,
};
use exact_game_fx::{Effect, Emit, Id, Named};
use exact_game_render_core::*;
use exact_gpu_device::Command;
#[derive(Clone, Copy, Data)]
struct Item {
    id: u32,
    mode: u32,
}
components! { saved: [Item], }
struct Scene;
impl Game for Scene {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_fx::list())
    }
    fn setup(w: &mut World, mode: &u32) {
        for id in 0..3 {
            w.spawn((
                Item { id, mode: *mode },
                Transform(at(0.0, 2.0 - id as f32, 0.0)),
            ));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Item>(w, |_, i, out| {
            if i.id == 1 {
                let emit = Emit::burst(Id(0));
                out.look(match i.mode {
                    0 => emit.layer(1),
                    1 => emit.order_y(),
                    _ => emit,
                });
            } else {
                let sprite = Sprite::cell(0, Vec2::splat(2.0))
                    .blend(Blend::Alpha)
                    .tint([255, 0, 0, 128]);
                out.look(match i.mode {
                    0 => sprite.layer(i.id as i16),
                    1 => sprite.order(Order::Y),
                    _ => sprite,
                });
            }
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}
struct Boundary {
    sprites: Sprites,
    seed: bool,
}
impl Producer for Boundary {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.sprites.register(r);
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        self.sprites.sync(c, out);
        if self.seed {
            for (owner, _) in c.of::<Emit>() {
                if let Some(r) = out.record(owner, 65_532) {
                    out.set(
                        owner,
                        65_532,
                        Draw::new((2u64 << 49) - 1)
                            .words(r.words)
                            .payload(r.payload.unwrap())
                            .count(64),
                    );
                }
            }
        }
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.sprites.draw(role, pass);
    }
    fn report(&self, _: &ViewMath, out: &mut Reported<'_>) {
        out.each(|_| Some(Placed::new([0.0; 4], 0.5)));
    }
}
fn order(seed: bool) -> Check {
    for mode in 0..3 {
        let effects = [Named::new("burst", Effect::burst(64).life(30).definition())];
        let mut r = new_renderer(
            Boundary {
                sprites: Sprites::without_atlas().particles(&effects),
                seed,
            },
            1,
        );
        let mut s = Sim::new::<Scene>(mode, 1, Identity::default()).unwrap();
        let mut v = view(32, 32, 1.0);
        r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
        let frame = r.frame(&s, &v, 1.0, target(0, 1));
        let draws: Vec<_> = frame
            .commands
            .iter()
            .filter_map(|c| match c {
                Command::Draw(v, i) => Some((v.end - v.start, i.end - i.start)),
                _ => None,
            })
            .collect();
        ensure!(
            draws == [(6, 1), (384, 1), (6, 1)],
            "particle is not between ordinary spans: {draws:?}"
        );
        let first: Vec<_> = r
            .report(&s, &v, 1.0)
            .seen
            .into_iter()
            .map(|s| s.owner)
            .collect();
        if mode == 2 {
            ensure!(
                first.windows(2).all(|w| w[0] < w[1]),
                "equal keys differ from owner order"
            );
        }
        if mode == 1 {
            #[cfg(debug_assertions)]
            let before = r.counters();
            s.edit(|w| {
                w.query::<(&Item, &mut Transform)>().for_each(|(i, mut p)| {
                    if i.id == 1 {
                        p.0.translation.y = -1.0;
                    }
                })
            });
            r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
            let last = r.report(&s, &v, 1.0).seen.pop().unwrap().owner;
            ensure!(last == first[1], "y ordered emitter did not change sides");
            #[cfg(debug_assertions)]
            ensure!(
                r.counters().records_written - before.records_written == 1,
                "more than one order write"
            );
        }
    }
    Ok(())
}
#[test]
fn particles_share_layer_key_owner_and_pose_order() {
    order(false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_particle_batch_after_sprites_is_refused() {
    refused(order(true), "not between ordinary spans");
}
