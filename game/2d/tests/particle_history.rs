//! A generation keeps its allocation and density history when it becomes earlier.
mod common;
use common::*;
use exact_game_2d::Sprites;
use exact_game_core::{math::Pose, *};
use exact_game_fx::{Effect, Emit, Id, Named};
use exact_game_render_core::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Data)]
struct Cause {
    density: f32,
    switched: bool,
}
components! { saved: [Cause], }
struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list()).list(exact_game_fx::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((
            Cause {
                density: 1.0,
                switched: false,
            },
            Transform(Pose::IDENTITY),
        ));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Cause>(w, |_, c, out| {
            let original = Emit::stream(Id(0)).density(c.density);
            out.look(if c.switched {
                Emit::stream(Id(0))
                    .since(Tick(5))
                    .earlier(original.until(Tick(5)))
            } else {
                original
            });
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}
struct Observe {
    sprites: Sprites,
    ids: Rc<RefCell<[Option<PayloadId>; 2]>>,
    seed: u8,
    template: Option<Record>,
}
impl Producer for Observe {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.sprites.register(r);
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        if self.seed == 1 && c.of::<Emit>().any(|(_, e)| e.is_none()) {
            return;
        }
        for (owner, _) in c.of::<Emit>() {
            self.template = out.record(owner, 65_532).or(self.template);
        }
        self.sprites.sync(c, out);
        if self.seed == 1
            && c.of::<Emit>()
                .any(|(_, e)| e.is_some_and(|e| e.now.density < 1.0))
        {
            let run = out.payloads(1);
            out.free_payload(run);
        }
        for (owner, emit) in c.of::<Emit>() {
            if self.seed == 2 && emit.is_some_and(|e| e.now.density == 0.25) {
                let id = out.payloads(2);
                let bytes = emit.unwrap().now.payload(owner, None).unwrap();
                for (at, part) in bytes.chunks_exact(48).enumerate() {
                    out.payload_at(id, at as u32, part);
                }
                let record = self.template.unwrap();
                out.set(
                    owner,
                    65_532,
                    Draw::new(record.sort)
                        .words(record.words)
                        .payload(id)
                        .count(12),
                );
            }
            for part in 0..2 {
                if self.seed == 1 && part == 1 {
                    out.remove(owner, 65_532 + part);
                }
                let record = out.record(owner, 65_532 + part);
                self.ids.borrow_mut()[part as usize] = record.and_then(|r| r.payload);
            }
        }
    }
    fn forget_view(&mut self, view: ViewId) {
        self.sprites.forget_view(view);
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.sprites.draw(role, pass);
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        self.sprites.report(view, out);
    }
}
fn retained(seed: bool) -> Check {
    let ids = Rc::new(RefCell::new([None; 2]));
    let effects = [Named::new(
        "stream",
        Effect::rate(60.0).life(12).definition(),
    )];
    let mut r = new_renderer(
        Observe {
            template: None,
            sprites: Sprites::without_atlas().particles(&effects),
            ids: ids.clone(),
            seed: u8::from(seed),
        },
        1,
    );
    let mut s = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
    let mut v = view(32, 32, 1.0);
    r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
    let original = ids.borrow()[0];
    for step in 1..=4 {
        s.edit(|w| {
            w.query::<&mut Cause>()
                .for_each(|mut c| c.density = 1.0 - step as f32 / 8.0)
        });
        r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
        ensure!(
            ids.borrow()[0] == original,
            "density replaced the generation"
        );
    }
    s.edit(|w| w.query::<&mut Cause>().for_each(|mut c| c.switched = true));
    r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
    ensure!(
        ids.borrow()[1] == original,
        "earlier generation lost its allocation and history"
    );
    ensure!(
        ids.borrow()[0] != original,
        "new generation reused retained history"
    );
    Ok(())
}
#[test]
fn earlier_generation_keeps_its_density_history() {
    retained(false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_discarded_generation_is_refused() {
    refused(retained(true), "earlier generation lost");
}

#[cfg(debug_assertions)]
struct Overlay;
#[cfg(debug_assertions)]
impl Game for Overlay {
    type Args = ();
    fn registration() -> Registration {
        Scene::registration()
    }
    fn setup(w: &mut World, args: &()) {
        Scene::setup(w, args);
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(w: &Read, v: &mut ViewTick) {
        Scene::view(w, v);
        w.query::<&Cause>()
            .for_each_entity(|e, _| v.look(e, Emit::stream(Id(0))));
    }
}
#[cfg(debug_assertions)]
fn forgotten(seed: bool) -> Check {
    let effects = [Named::new(
        "stream",
        Effect::rate(60.0).life(12).definition(),
    )];
    let mut r = new_renderer(
        Observe {
            template: None,
            sprites: Sprites::without_atlas().particles(&effects),
            ids: Rc::new(RefCell::new([None; 2])),
            seed: u8::from(seed),
        },
        1,
    );
    let mut s = Sim::new::<Overlay>((), 1, Identity::default()).unwrap();
    let mut v = view(32, 32, 1.0);
    r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
    assert_eq!(r.counters().payloads_live, 2);
    r.forget(v.id());
    ensure!(
        r.counters().payloads_live == 1,
        "forgotten generation run remains allocated"
    );
    Ok(())
}

#[cfg(debug_assertions)]
#[test]
fn forgetting_a_view_releases_its_generation_run() {
    forgotten(false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_forgotten_removal_is_refused() {
    refused(forgotten(true), "forgotten generation run remains");
}

#[cfg(debug_assertions)]
fn ring_budget(seed: u8) -> Check {
    for count in [2, 64] {
        let effects = [Named::new(
            "stream",
            Effect::rate(60.0).life(12).definition(),
        )];
        let sprites = Sprites::without_atlas().particles_with(
            &effects,
            exact_game_2d::ParticleOptions {
                ring_entries: 0,
                ..exact_game_2d::ParticleOptions::default()
            },
        );
        let mut r = new_renderer(
            Observe {
                template: None,
                sprites,
                ids: Rc::new(RefCell::new([None; 2])),
                seed,
            },
            1,
        );
        let mut s = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
        s.edit(|w| {
            for _ in 1..count {
                w.spawn((
                    Cause {
                        density: 1.0,
                        switched: false,
                    },
                    Transform(Pose::IDENTITY),
                ));
            }
        });
        let mut v = view(32, 32, 1.0);
        r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
        let before = r.counters();
        s.edit(|w| w.query::<&mut Cause>().for_each(|mut c| c.density = 0.5));
        r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
        let frame = r.frame(&s, &v, 1.0, target(0, 1));
        ensure!(
            !frame
                .commands
                .iter()
                .any(|c| matches!(c, exact_gpu_device::Command::Draw(..))),
            "ring budget ignored"
        );
        ensure!(
            r.counters().payloads_written == before.payloads_written,
            "rejected history wrote payloads at {count} emitters"
        );
        ensure!(
            r.counters().payloads_live == 1,
            "rejected history retained runs"
        );
        let checkpoint = s.checkpoint();
        for restore in [false, true] {
            if restore {
                s.restore(&checkpoint).unwrap();
            } else {
                s.edit(|w| w.query::<&mut Cause>().for_each(|mut c| c.density = 0.25));
            }
            r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
            let frame = r.frame(&s, &v, 1.0, target(0, 1));
            ensure!(
                !frame
                    .commands
                    .iter()
                    .any(|c| matches!(c, exact_gpu_device::Command::Draw(..))),
                "rejected ring admitted after restore={restore}"
            );
        }
    }
    Ok(())
}
#[cfg(debug_assertions)]
#[test]
fn a_rejected_ring_writes_no_payload_at_two_and_64_emitters() {
    ring_budget(0).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_allocation_before_ring_admission_is_refused() {
    refused(ring_budget(1), "rejected history wrote payloads");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_forgotten_ring_requirement_is_refused() {
    refused(ring_budget(2), "rejected ring admitted");
}
