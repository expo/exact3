//! Counted declarations and the first particle drawn through the sprite producer.
mod common;
use common::*;
use exact_game_2d::Sprites;
use exact_game_core::{math::Pose, *};
use exact_game_fx::{effects, Effect, Emit, Named};
use exact_gpu_device::Command;

effects! { pub SPARKS = Effect::burst(64).life(36).size(2.0, 2.0).colour([255, 0, 0, 255], [255, 0, 0, 255]); }

// This boundary double leaves Emit unregistered.
trait MissingKind {
    fn particles(self, _: &[Named]) -> Self;
}
impl MissingKind for Sprites {
    fn particles(self, _: &[Named]) -> Self {
        self
    }
}

#[derive(Clone, Copy, Data)]
struct Cause;
components! { saved: [Cause], }
struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_fx::list())
            .list(exact_game_2d::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn((Cause, Transform(Pose::IDENTITY)));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Cause>(w, |_, _, out| {
            out.look(Emit::burst(SPARKS));
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(8.0)));
    }
}

fn counted(seed: bool) -> Check {
    let sprites = Sprites::without_atlas();
    let sprites = if seed {
        MissingKind::particles(sprites, EFFECTS)
    } else {
        sprites.particles(EFFECTS)
    };
    let mut r = new_renderer(sprites, 1);
    let mut s = Sim::new::<Scene>((), 1, Identity::default()).unwrap();
    let mut v = view(64, 64, 1.0);
    r.advance(&mut s, &mut [&mut v], 1, &Settings::default());
    let frame = r.frame(&s, &v, 0.0, target(0, 1));
    let draws: Vec<_> = frame
        .commands
        .iter()
        .filter_map(|c| match c {
            Command::Draw(vertices, instances) => Some((
                vertices.end - vertices.start,
                instances.end - instances.start,
            )),
            _ => None,
        })
        .collect();
    ensure!(
        draws == [(64 * 6, 1)],
        "one counted particle declaration: {draws:?}"
    );
    let mut device =
        gpu::open("counted particle burst").ok_or("no device for the particle check")?;
    gpu::attach(&mut device, 0, [64, 64])?;
    let pixels = gpu::draw(&mut device, frame, 0)?;
    ensure!(
        pixels[32 * 64 + 32] == [255, 0, 0, 255],
        "particle centre was not red"
    );
    Ok(())
}

#[test]
fn burst_is_one_counted_record_on_device() {
    counted(false).unwrap();
}
#[cfg(debug_assertions)]
#[test]
fn seeded_missing_kind_is_refused() {
    refused(counted(true), "one counted particle declaration");
}

#[test]
#[should_panic(expected = "next particle lane draws it")]
fn world_space_is_refused_when_the_kind_is_built() {
    Sprites::without_atlas().particles(&[Named::new(
        "world",
        Effect::burst(1).life(10).world().definition(),
    )]);
}

#[test]
#[should_panic(expected = "FX02")]
fn invalid_effect_is_refused_when_the_kind_is_built() {
    Sprites::without_atlas()
        .particles(&[Named::new("invalid", Effect::burst(1).life(0).definition())]);
}

#[test]
fn local_shader_carries_no_track_clock() {
    let r = new_renderer(Sprites::without_atlas().particles(EFFECTS), 1);
    let text = &r.shaders()[0].text;
    assert!(
        !text.contains("fn exact_track_fraction"),
        "local particles retain track clock text"
    );
}

#[test]
fn rate_unspecified_content_installs_at_the_supplied_rate() {
    use exact_game_2d::ParticleOptions;
    use exact_game_fx::Content;
    mod fast {
        use super::*;
        effects! { pub STREAM = Effect::rate(40000.0).life(1); }
    }
    for hz in [30, 60, 120, 144] {
        let options = ParticleOptions {
            hz,
            ..ParticleOptions::default()
        };
        let burst = new_renderer(Sprites::without_atlas().particles_with(EFFECTS, options), 1);
        assert!(!burst.shaders().is_empty());
        let installed = std::panic::catch_unwind(|| {
            new_renderer(
                Sprites::without_atlas().particles_with(fast::EFFECTS, options),
                1,
            )
        });
        if hz < 120 {
            assert!(installed.is_err(), "sub-step stream rate must be refused");
        } else {
            assert!(!installed.unwrap().shaders().is_empty());
            let (table, _) = fast::EFFECTS.compile(hz, 1).unwrap().into_parts();
            assert_eq!(table.effect(fast::STREAM).unwrap().hz, hz);
        }
    }
}
