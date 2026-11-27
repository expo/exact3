//! A look's generations enter together, and an omitted look remains observable.
mod common;
use common::*;
use exact_game_2d::{ParticleOptions, Sprites};
use exact_game_core::{math::Pose, *};
use exact_game_fx::{Effect, Emit, Id, Named};
use exact_game_render_core::*;
use exact_gpu_device::Command;

#[derive(Clone, Copy, Data)]
struct Cause(bool);
components! { saved: [Cause], }
struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list()).list(exact_game_fx::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((Cause(true), Transform(Pose::IDENTITY)));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Cause>(w, |_, _, out| {
            out.look(Emit::burst(Id(0)).at(Tick(1)).earlier(Emit::burst(Id(0))));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}
struct Boundary {
    sprites: Sprites,
    partial: bool,
    omit_report: bool,
}
impl Producer for Boundary {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.sprites.register(r);
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        self.sprites.sync(c, out);
        if self.partial {
            for (owner, _) in c.of::<Emit>() {
                out.remove(owner, 65_533);
            }
        }
    }
    fn draw(&self, role: Role, p: &mut Pass<'_>) {
        self.sprites.draw(role, p);
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        if !self.omit_report {
            self.sprites.report(view, out);
        }
    }
}
fn whole(seed: u8) -> Check {
    for budget in [128, 255, 256] {
        let effects = [Named::new("pair", Effect::burst(128).life(12).definition())];
        let mut r = new_renderer(
            Boundary {
                sprites: Sprites::without_atlas().particles_with(
                    &effects,
                    ParticleOptions {
                        slots: if seed == 1 { 256 } else { budget },
                        ..ParticleOptions::default()
                    },
                ),
                partial: seed == 1,
                omit_report: seed == 2,
            },
            1,
        );
        let mut s = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
        s.hold_confirmation();
        let mut v = view(32, 32, 1.0);
        r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
        let checkpoint = s.checkpoint();
        for restore in [false, true] {
            if restore {
                r.advance(&mut s, &mut [&mut v], 2, &Settings::default());
                s.restore(&checkpoint).unwrap();
                r.advance(&mut s, &mut [&mut v], 0, &Settings::default());
            }
            let frame = r.frame(&s, &v, 1.0, target(0, 1));
            let draws = frame
                .commands
                .iter()
                .filter(|c| matches!(c, Command::Draw(..)))
                .count();
            ensure!(
                draws == if budget == 256 { 2 } else { 0 },
                "partial look: budget={budget}, restore={restore}, draws={draws}"
            );
            let report = r.report(&s, &v, 1.0);
            let owner = Owner::Entity(s.world().query::<&Cause>().iter().next().unwrap().0);
            ensure!(
                report
                    .rejected
                    .iter()
                    .all(|r| r.owner == owner && !r.overlay),
                "wrong omitted owner"
            );
            let report = format!("{report:?}");
            ensure!(
                report.contains("particle budget") == (budget != 256),
                "omitted owner has no reason: {report}"
            );
        }
    }
    Ok(())
}
#[test]
fn a_look_enters_whole_and_names_its_refusal_after_restore() {
    whole(0).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_partial_look_is_refused() {
    refused(whole(1), "partial look");
}
#[cfg(debug_assertions)]
#[test]
fn seeded_missing_refusal_is_refused() {
    refused(whole(2), "omitted owner");
}

struct Overlay;
impl Game for Overlay {
    type Args = ();
    fn registration() -> Registration {
        Scene::registration()
    }
    fn setup(w: &mut World, args: &()) {
        Scene::setup(w, args);
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, settings: &Settings) {
        Scene::present(w, p, settings);
    }
    fn view(w: &Read, v: &mut ViewTick) {
        Scene::view(w, v);
        w.query::<&Cause>().for_each_entity(|e, cause| {
            if cause.0 || v.size_points().width == 32.0 {
                v.look(
                    e,
                    Emit::burst(Id(0)).at(Tick(1)).earlier(Emit::burst(Id(0))),
                );
            }
        });
    }
}
#[test]
fn removing_an_overlay_keeps_the_world_refusal() {
    let effects = [Named::new("pair", Effect::burst(128).life(12).definition())];
    let mut r = new_renderer(
        Sprites::without_atlas().particles_with(
            &effects,
            ParticleOptions {
                slots: 128,
                ..ParticleOptions::default()
            },
        ),
        1,
    );
    let mut s = Sim::new::<Overlay>((), 1, Identity::default()).unwrap();
    let mut v = view(32, 32, 1.0);
    let mut other = View::new(
        ViewId(1),
        Size {
            width: 64.0,
            height: 32.0,
        },
        1.0,
    );
    for step in 0..3 {
        if step == 1 {
            s.edit(|w| {
                w.query::<&mut Cause>()
                    .for_each(|mut cause| cause.0 = false)
            });
        }
        r.advance(&mut s, &mut [&mut v, &mut other], 0, &Settings::default());
        let report = r.report(&s, &v, 1.0);
        assert_eq!(
            report.rejected.len(),
            2,
            "retained refusal lost with overlay"
        );
        assert_eq!(
            r.report(&s, &other, 1.0).rejected.len(),
            if step == 0 { 2 } else { 1 }
        );
    }
}
