//! One warm frame with a stated number of live particles.
#![allow(unexpected_cfgs)]
use exact_game_2d::Sprites;
use exact_game_core::{math::Pose, *};
#[allow(unused_imports)]
use exact_game_fx::{Effect, Emit, Id, Named};
use exact_game_render_core::{Renderer, TARGET_FORMAT};
use exact_gpu_device::*;

#[derive(Clone, Copy, Data)]
struct Cause;
components! { saved: [Cause], }
const HZ: u32 = 60;
struct Scene;
impl Game for Scene {
    type Args = bool;
    fn registration() -> Registration {
        Registration::new()
            .hz(HZ)
            .list(list())
            .list(exact_game_fx::list())
    }
    fn setup(w: &mut World, active: &bool) {
        if *active {
            w.spawn((Cause, Transform(Pose::IDENTITY)));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &bool) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Cause>(w, |_, _, out| {
            #[cfg(exact_particles_sparse)]
            let look = Emit::burst(Id(0)).seed(0).density(407.0 / 65536.0);
            #[cfg(not(exact_particles_sparse))]
            let look = Emit::burst(Id(0));
            out.look(look);
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(12.0)));
    }
}
pub fn prepared(slots: u32) -> (Renderer, Sim, View) {
    #[cfg(not(exact_particles_small))]
    exact_game_fx::effects! { hz: HZ; pub READING = Effect::burst(16_384).life(60).sphere(4.0).size(0.03, 0.03); }
    let mut r = Renderer::new(Capabilities::default(), 1, 1);
    #[cfg(all(not(exact_particles_unused), not(exact_particles_small)))]
    {
        let _ = READING;
        assert!(matches!(slots, 0 | 16_384));
        r.add(Sprites::without_atlas().particles(EFFECTS));
    }
    #[cfg(all(not(exact_particles_unused), exact_particles_small))]
    {
        exact_game_fx::effects! { hz: HZ; pub SPARKS = Effect::burst(24).life(36).speed(2.0, 5.0).size(0.08, 0.0).additive(); }
        r.add(Sprites::without_atlas().particles_with(
            {
                #[cfg(exact_particles_runtime)]
                let content: &[Named] = EFFECTS;
                #[cfg(not(exact_particles_runtime))]
                let content = EFFECTS;
                let _ = SPARKS;
                content
            },
            exact_game_2d::ParticleOptions {
                hz: HZ,
                slots: 24,
                ring_entries: if cfg!(exact_particles_ring) { 64 } else { 0 },
            },
        ));
    }
    #[cfg(exact_particles_unused)]
    {
        #[cfg(not(exact_particles_small))]
        let _ = READING;
        r.add(Sprites::without_atlas());
    }
    let mut s = Sim::new::<Scene>(slots != 0, 1, Identity::default()).unwrap();
    let mut v = View::new(
        ViewId(0),
        exact_game_core::Size {
            width: 256.0,
            height: 256.0,
        },
        1.0,
    );
    r.advance(&mut s, &mut [&mut v], 30, &Settings::default());
    (r, s, v)
}
pub fn frame(r: &mut Renderer, s: &Sim, v: &View) -> Frame {
    r.frame(s, v, 0.5, PresentTarget::SharedTexture(Handle::new(0, 1)))
}
pub fn encoded(slots: u32, repeats: u32) -> Vec<u8> {
    let (mut r, s, v) = prepared(slots);
    let first = frame(&mut r, &s, &v);
    let mut last = frame(&mut r, &s, &v);
    for _ in 0..repeats {
        last = frame(&mut r, &s, &v);
    }
    let target = Frame {
        commands: vec![Command::CreateTexture(
            Handle::new(0, 1),
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: 256,
                    height: 256,
                },
                format: TARGET_FORMAT,
                usage: TextureUsage::RENDER_ATTACHMENT
                    | TextureUsage::COPY_SRC
                    | TextureUsage::TEXTURE_BINDING,
                samples: SampleCount::One,
                layers: 0,
            },
        )],
        bytes: Vec::new(),
    };
    let mut bytes = Vec::new();
    for f in [target, first, last] {
        let f = exact_gpu_device::encode(&f);
        bytes.extend((f.len() as u32).to_le_bytes());
        bytes.extend(f);
    }
    bytes
}
