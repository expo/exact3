//! Declarations, idle frames, restores, admission, ordering and deadlines.
mod common;
use common::*;
use exact_game_2d::{ParticleOptions, Sprites};
use exact_game_core::{math::Pose, *};
use exact_game_fx::{Effect, Emit, Id, Named};
use exact_game_render_core::*;
use exact_gpu_device::Command;

const PART: u32 = 65_532;
const EFFECTS: &[Named] = &[
    Named::new("small", Effect::burst(64).life(5).jitter(3.0).definition()),
    Named::new("large", Effect::burst(16_384).life(5).definition()),
    Named::new("stream small", Effect::rate(1_000.0).life(60).definition()),
    Named::new("stream large", Effect::rate(8_000.0).life(60).definition()),
];
#[derive(Clone, Copy, Data)]
struct Cause {
    effect: u32,
    active: bool,
    tint: u8,
}
components! { saved: [Cause], }
struct Scene;
impl Game for Scene {
    type Args = [u32; 2];
    fn registration() -> Registration {
        Registration::new().list(list()).list(exact_game_fx::list())
    }
    fn setup(w: &mut World, &[count, effect]: &Self::Args) {
        for _ in 0..count {
            w.spawn((
                Cause {
                    effect,
                    active: true,
                    tint: 255,
                },
                Transform(Pose::IDENTITY),
            ));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &Self::Args) {}
    fn present(w: &Read, p: &mut Present, s: &Settings) {
        p.each::<Cause>(w, |_, c, out| {
            if c.active && !s.reduced_motion {
                let look = if c.effect < 2 {
                    Emit::burst(Id(c.effect))
                } else {
                    Emit::stream(Id(c.effect))
                };
                out.look(look.tint([c.tint, 255, 255, 255]));
            }
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}
struct Boundary {
    sprites: Sprites,
    seed: u8,
    arrivals: Vec<Owner>,
    budget: usize,
}
impl Producer for Boundary {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.sprites.register(r);
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        self.sprites.sync(c, out);
        if self.seed == 7 {
            let mut template = None;
            for (owner, look) in c.of::<Emit>() {
                if look.is_none() {
                    self.arrivals.retain(|o| o != owner);
                } else if !self.arrivals.contains(owner) {
                    self.arrivals.push(owner.clone());
                }
                template = out.record(owner, PART).or(template);
            }
            if let Some(r) = template {
                for owner in &self.arrivals {
                    out.remove(owner, PART);
                }
                for owner in self.arrivals.iter().take(self.budget / 64) {
                    out.set(
                        owner,
                        PART,
                        Draw::new(r.sort)
                            .words(r.words)
                            .payload(r.payload.unwrap())
                            .count(64),
                    );
                }
            }
        }
        for (owner, look) in c.of::<Emit>() {
            if let Some(r) = out.record(owner, PART) {
                let draw = || {
                    Draw::new(r.sort)
                        .words(r.words)
                        .payload(r.payload.unwrap())
                        .count(if look.unwrap().now.effect.0 == 1 {
                            16_384
                        } else {
                            64
                        })
                };
                if self.seed == 1 {
                    for part in 0..64 {
                        out.set(owner, part, draw());
                    }
                }
            }
        }
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.sprites.draw(role, pass);
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        self.sprites.report(view, out);
        out.each(|p| p.record.count.map(|_| Placed::new([0.0; 4], 0.5)));
    }
    fn until(&self, view: ViewId) -> Option<Tick> {
        let end = self.sprites.until(view);
        match self.seed {
            3 => end.map(|t| Tick(t.0.saturating_sub(1))),
            4 => end.map(|t| Tick(t.0.saturating_sub(3))),
            5 => end.or(Some(Tick(u64::MAX))),
            6 => end.filter(|t| t.0 != u64::MAX),
            _ => end,
        }
    }
}
fn start(count: u32, effect: u32, budget: u32, seed: u8) -> (Sim, Renderer, View) {
    let mut s = Sim::new::<Scene>([count, effect], 1, Identity::default()).unwrap();
    s.hold_confirmation();
    let sprites = Sprites::without_atlas().particles_with(
        EFFECTS,
        ParticleOptions {
            hz: 60,
            slots: budget,
            ..ParticleOptions::default()
        },
    );
    let mut r = new_renderer(
        Boundary {
            sprites,
            seed,
            arrivals: Vec::new(),
            budget: budget as usize,
        },
        1,
    );
    let mut v = view(32, 32, 1.0);
    r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
    (s, r, v)
}
fn vertices(r: &mut Renderer, s: &Sim, v: &View) -> Vec<u32> {
    r.frame(s, v, 1.0, target(0, 1))
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::Draw(v, _) => Some(v.end - v.start),
            _ => None,
        })
        .collect()
}
#[cfg(debug_assertions)]
fn declaration(seed: u8) -> Check {
    let mut cost = None;
    for (effect, slots) in [(0, 64), (1, 16_384)] {
        let (mut s, mut r, mut v) = start(1, effect, 16_384, seed);
        let first = r.counters();
        let work = (
            first.record_key_comparisons,
            first.record_uses_counted,
            first.order_entries_written,
            first.bytes_uploaded,
        );
        ensure!(
            cost.is_none_or(|old| old == work),
            "declaration work grows with slots: {work:?}"
        );
        cost = Some(work);
        eprintln!(
            "slots={slots}: key comparisons, uses counted, order entries, upload bytes = {work:?}"
        );
        ensure!(
            first.records_written == 1,
            "one record at {slots} slots: {}",
            first.records_written
        );
        ensure!(vertices(&mut r, &s, &v) == [slots * 6], "one counted draw");
        let cp = s.checkpoint();
        r.advance(&mut s, &mut [&mut v], 3, &Settings::default());
        r.frame(&s, &v, 1.0, target(0, 1));
        let before = r.counters();
        s.restore(&cp).unwrap();
        if seed == 2 {
            r.sync(&s, &[&v]);
        }
        r.advance_around(
            &mut s,
            &mut [&mut v],
            0,
            &Settings::default(),
            &mut |_, _| true,
        );
        let after = r.counters();
        ensure!(
            after.records_written == before.records_written
                && after.payloads_written == before.payloads_written,
            "restore rewrote a declaration: before={before:?}, after={after:?}"
        );
        s.edit(|w| w.query::<&mut Cause>().for_each(|mut c| c.active = false));
        r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
        let end = r.counters();
        ensure!(
            end.records_removed == 1
                && end.payloads_live == 1
                && vertices(&mut r, &s, &v).is_empty(),
            "removal retained a generation"
        );
        eprintln!(
            "slots={slots}: records={} payload records={} removed={} held runs={}",
            first.records_written, first.payloads_written, end.records_removed, end.payloads_live
        );
    }
    Ok(())
}
#[cfg(debug_assertions)]
#[test]
fn declaration_and_restore_cost_no_more_at_16384_slots() {
    declaration(0).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_record_per_slot_is_refused() {
    refused(declaration(1), "one record");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_rewriting_a_restore_is_refused() {
    refused(declaration(2), "restore rewrote");
}

#[cfg(debug_assertions)]
fn idle(seed: bool) -> Check {
    for (effect, slots) in [(2, 1_000), (3, 8_000)] {
        let (mut s, mut r, mut v) = start(1, effect, 16_384, 0);
        r.advance(&mut s, &mut [&mut v], 60, &Settings::default());
        r.frame(&s, &v, 1.0, target(0, 1));
        let before = r.counters();
        r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
        let after = r.counters();
        let mut frame = r.frame(&s, &v, 0.5, target(0, 1));
        if seed {
            let write = frame
                .commands
                .iter()
                .find(|c| matches!(c, Command::WriteBuffer { .. }))
                .unwrap()
                .clone();
            frame.commands.push(write);
        }
        ensure!(
            written(&frame) == 352,
            "an idle frame rewrote bytes at {slots} slots"
        );
        ensure!(
            after.bytes_uploaded == before.bytes_uploaded
                && after.records_written == before.records_written
                && after.payloads_written == before.payloads_written
                && after.poses_written == before.poses_written
                && after.order_entries_written == before.order_entries_written,
            "an idle sync wrote data"
        );
        ensure!(
            s.present(&Settings::default()).scopes_rerun == 0,
            "idle presentation reran a scope"
        );
        eprintln!("live={slots}: sync bytes=0, frame data bytes=0, pass uniform=352, scopes=0");
    }
    Ok(())
}
#[cfg(debug_assertions)]
#[test]
fn running_streams_write_nothing_at_1000_and_8000_particles() {
    idle(false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_upload_each_frame_is_refused() {
    refused(idle(true), "idle frame rewrote");
}

fn deadlines(seed: u8) -> Check {
    let (mut s, mut r, mut v) = start(1, 0, 16_384, seed);
    for tick in 0..=10 {
        r.frame(&s, &v, 1.0, target(0, 1));
        ensure!(
            r.wants_frame(&s, &v) == (tick <= 9),
            "burst deadline at {tick}"
        );
        r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
    }
    let (mut s, mut r, mut v) = start(1, 2, 16_384, seed);
    for _ in 0..1_000 {
        r.frame(&s, &v, 1.0, target(0, 1));
        ensure!(r.wants_frame(&s, &v), "endless stream deadline");
        r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
    }
    s.edit(|w| w.query::<&mut Cause>().for_each(|mut c| c.active = false));
    r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
    r.frame(&s, &v, 1.0, target(0, 1));
    ensure!(
        !r.wants_frame(&s, &v),
        "removed stream retained its deadline"
    );
    Ok(())
}
#[test]
fn deadlines_include_jitter_lag_and_endless_streams_in_every_build() {
    deadlines(0).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_early_deadline_is_refused() {
    refused(deadlines(3), "burst deadline");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_omitted_jitter_is_refused() {
    refused(deadlines(4), "burst deadline");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_retained_deadline_is_refused() {
    refused(deadlines(5), "removed stream retained");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_endless_stream_without_deadline_is_refused() {
    refused(deadlines(6), "endless stream deadline");
}

fn admission(seed: u8) -> Check {
    for budget in [256, 4096] {
        let (mut s, mut r, mut v) = start(budget / 64 + 1, 0, budget, seed);
        let owners: Vec<_> = s.world().query::<&Cause>().iter().map(|(e, _)| e).collect();
        s.edit(|w| w.query::<&mut Cause>().for_each(|mut c| c.active = false));
        r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
        for &owner in owners.iter().rev() {
            s.edit(|w| w.require_mut::<Cause>(owner).active = true);
            r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
        }
        let expected: Vec<_> = owners
            .iter()
            .take((budget / 64) as usize)
            .copied()
            .map(Owner::Entity)
            .collect();
        let seen = |r: &Renderer, s: &Sim, v: &View| {
            r.report(s, v, 1.0)
                .seen
                .into_iter()
                .map(|s| s.owner)
                .collect::<Vec<_>>()
        };
        ensure!(
            seen(&r, &s, &v) == expected,
            "admission follows arrival instead of owner order"
        );
        ensure!(
            vertices(&mut r, &s, &v) == vec![64 * 6; (budget / 64) as usize],
            "partial generation"
        );
        let cp = s.checkpoint();
        r.advance(&mut s, &mut [&mut v], 2, &Settings::default());
        s.restore(&cp).unwrap();
        r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
        ensure!(seen(&r, &s, &v) == expected, "restore changed admission");
    }
    Ok(())
}
#[test]
fn admission_keeps_whole_generations_at_256_and_4096_slots_after_restore() {
    admission(0).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_arrival_order_admission_is_refused() {
    refused(admission(7), "arrival instead of owner");
}
// Presentation has only Read and Present; neither exposes World, Sim or input delivery.
// A producer receives Changes and Records. There is no feedback door to seed here.
#[test]
fn particle_looks_change_neither_hash_save_nor_capsule() {
    let mut recordings = Vec::new();
    for enabled in [true, false] {
        let mut s = Sim::new::<Scene>([2, 0], 1, Identity::default()).unwrap();
        let mut recorder = exact_game_replay::Recorder::start(&s, 1).unwrap();
        let sprites = Sprites::without_atlas();
        let mut r = new_renderer(
            if enabled {
                sprites.particles(EFFECTS)
            } else {
                sprites
            },
            1,
        );
        let mut v = view(32, 32, 1.0);
        let settings = Settings {
            reduced_motion: !enabled,
            ..Settings::default()
        };
        let mut states = Vec::new();
        for _ in 0..16 {
            r.advance(&mut s, &mut [&mut v], 1, &settings);
            r.frame(&s, &v, 0.5, target(0, 1));
            recorder.observe(&s).unwrap();
            states.push((s.hash(), s.save()));
        }
        recordings.push((states, recorder.finish().unwrap().encode()));
    }
    assert_eq!(recordings[0], recordings[1]);
}
