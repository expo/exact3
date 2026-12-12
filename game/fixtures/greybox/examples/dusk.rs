//! Dusk, a native presentation of the Grey Box drive (LLP 1232.007 D3).
#[path = "dusk/art.rs"]
mod art;

use art::{Part::*, UNLIT};
use exact_game_3d::{
    Emitter3D, Glow, Lamp, Lighting, ParticleBlend, ParticleShape, Particles3D, Shadows, Solids,
    Sun,
};
use exact_game_audio::{Listener, Voice};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_greybox::{
    bindings, host, look, Args, Beacon, Crate, Greybox, Lit, Walker, IDENTITY, SEED,
};
use exact_game_post::{Bloom, Grade, ToneCurve, ToneMap, ViewPost, Vignette};
use exact_game_render_core::{Place, Renderer};

struct Dusk;

impl Game for Dusk {
    type Args = Args;

    fn registration() -> Registration {
        Greybox::registration()
            .list(exact_game_3d::effects_list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_3d::particles_list())
            .list(exact_game_post::list())
            .list(exact_game_post::bloom_list())
    }

    fn setup(world: &mut World, args: &Args) {
        Greybox::setup(world, args);
    }

    fn tick(world: &mut World, input: &Input, args: &Args) {
        Greybox::tick(world, input, args);
    }

    fn present(read: &Read, out: &mut Present, _: &Settings) {
        out.global(|out| {
            let mut light = Lighting::twilight();
            light.fill.illuminance = 6100.0;
            light.sun = Sun::new(Vec3::new(0.51, -0.16, 1.0), 21000.0)
                .colour([1.0, 0.64, 0.36])
                .shadows(true);
            light.environment.sun_disc = 0.048;
            light.environment.fog.density = 0.015;
            light.environment.horizon = [710.0, 1000.0, 1820.0];
            light.environment.zenith = [110.0, 170.0, 720.0];
            light.atmosphere.dusk_colour = [11500.0, 3500.0, 220.0];
            light.atmosphere.dusk_strength = 0.88;
            light.atmosphere.clouds = [0.59, 0.30, 0.007, 1.9];
            light.present_with_atmosphere(out);
            for (name, part) in [
                ("moor", Moor),
                ("road", Road),
                ("meadow", Grass),
                ("skyline", Skyline),
            ] {
                out.instance(name)
                    .look(Place(Pose::IDENTITY))
                    .look(part.solid());
            }
            out.instance("wind")
                .look(Voice::new(host::WIND).gain(0.036));
            let lit = *out.resource::<Lit>(read);
            out.look(Publish::new(look::BEACONS, &lit));
        });
        out.each::<Walker>(read, |id, walker, out| {
            out.look(Listener);
            let mut pose = read.get::<Transform>(id).unwrap().0;
            let v = walker.velocity;
            let speed = Vec3::new(v.x, 0.0, v.z).length();
            let forward = if speed > 0.001 {
                v
            } else {
                pose.rotation.rotate(-Vec3::Z)
            };
            pose.rotation = Quat::from_axis_angle(Vec3::Y, math::atan2(-forward.x, -forward.z));
            // At a steady speed the planted foot moves back as far as the walker
            // advances. Only the returning foot lifts off the paving.
            let phase = if speed > 0.001 && !walker.airborne {
                (read.tick().0 % 16) as f32 / 16.0
            } else {
                0.0
            };
            let mut bob: f32 = 0.0;
            for (foot, side) in [("left", -1.0), ("right", 1.0)] {
                let t = if side > 0.0 {
                    phase
                } else {
                    (phase + 0.5).fract()
                };
                let (stride, height) = boot_step(t, speed, walker.airborne);
                bob = bob.max(height * 0.28);
                let local = Vec3::new(0.14 * side, -0.89 + height, stride);
                let boot = Pose {
                    translation: pose.transform(local),
                    ..pose
                };
                out.instance(foot).look(Place(boot)).look(Boot.solid());
            }
            let body = Pose {
                translation: pose.translation + Vec3::Y * bob,
                ..pose
            };
            out.instance("cloak")
                .look(Place(body))
                .look(Traveller.solid());
        });
        out.each::<Crate>(read, |_, _, out| {
            out.look(Cargo.solid());
        });
        out.each::<Beacon>(read, |id, beacon, out| {
            let pose = read.get::<Transform>(id).unwrap().0;
            out.instance("base").look(Place(pose)).look(Shrine.solid());
            out.look(Crystal.solid());
            if let Some(lit) = beacon.lit {
                let mut glow = look::glow(lit);
                glow.value = UNLIT;
                glow.target = [54000.0, 21000.0, 1700.0];
                out.look(Glow::new(glow));
                out.look(Lamp::new([1.0, 0.43, 0.075], 18000.0, 4.5));
                out.look(
                    Emitter3D::burst(72, lit.0, 17)
                        .life(0.60, 1.34)
                        .velocity(Vec3::Y * 1.3, 1.95)
                        .accel(Vec3::Y * -1.8)
                        .colour(
                            [35000.0, 13800.0, 1800.0, 1.0],
                            [23500.0, 5100.0, 900.0, 0.0],
                        )
                        .shape(ParticleShape::Sparkle)
                        .blend(ParticleBlend::Additive)
                        .size(0.12, 0.03),
                );
                let ring = Pose {
                    rotation: Quat::from_axis_angle(Vec3::X, 1.46),
                    ..pose
                };
                out.instance("halo").look(Place(ring)).look(Halo.solid());
            } else {
                out.look(Lamp::new([0.08, 0.48, 1.0], 3400.0, 2.8));
            }
        });
    }

    fn view(read: &Read, view: &mut ViewTick) {
        read.query::<(&Walker, &Transform)>()
            .for_each(|(_, transform)| {
                let player = transform.0;
                let offset = Vec3::new(3.6, 1.32, 1.65);
                let aim = Vec3::new(-0.21, 0.41, -1.91);
                let mut relative = player.rotation.rotate(offset);
                relative.y = relative.y.max(-0.62);
                let eye = Pose {
                    translation: player.translation + relative,
                    rotation: exact_game_camera::look_rotation(
                        player.rotation.rotate(aim) - relative,
                        Vec3::Y,
                    ),
                    ..Pose::IDENTITY
                };
                view.camera(Camera::new(eye, Lens::perspective(0.91, 0.1)));
            });
        view.post(Grade {
            exposure: -12.55,
            saturation: 1.16,
            ..Grade::default()
        });
        view.post(Bloom {
            threshold: 0.94,
            intensity: 0.20,
            radius: 3.5,
        });
        view.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
        view.post(Vignette {
            strength: 0.46,
            ..Vignette::default()
        });
    }
}

fn boot_step(phase: f32, speed: f32, airborne: bool) -> (f32, f32) {
    let reach = 4.0 * speed / exact_game_greybox::HZ as f32;
    if airborne {
        return (0.0, 0.09);
    }
    if phase <= 0.5 {
        return ((phase * 4.0 - 1.0) * reach, 0.0);
    }
    let (lift, swing) = math::sin_cos((phase - 0.5) * std::f32::consts::TAU);
    (swing * reach, lift * reach * 0.56)
}

fn producers(renderer: &mut Renderer) {
    let mut solids = Solids::new();
    solids.glows();
    solids.effects();
    solids.translucency();
    solids.lamps();
    solids.shadows(Shadows::new().size(1024).distance(38.0));
    art::register(&mut solids);
    renderer.add(solids);
    renderer.add(Particles3D::new());
    renderer.add(exact_game_post::post!(lit; builtins, Bloom));
    renderer.light(ViewId(0));
}

fn main() -> std::process::ExitCode {
    let start = exact_game_native::Start::<Dusk>::new(IDENTITY, Args::default())
        .seed(SEED)
        .producers(producers)
        .consumer(|run, reader| exact_game_native_sound::consumer(&host::sounds(), run, reader));
    exact_game_native::run(exact_game_native::Options {
        title: "Dusk",
        start,
        bindings: Some(bindings()),
        size: [1280.0, 720.0],
    })
}

#[test]
fn original_walk_has_the_same_world_and_outputs() {
    use exact_game_greybox::drive;
    let results = exact_game_scenario::drive::<Dusk>(&drive::architecture_drive()).unwrap();
    assert_eq!(results, drive::architecture_hashes());
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

#[test]
fn dusk_answers_only_a_successful_press() {
    let mut sim = Sim::new::<Dusk>(Args::default(), SEED, IDENTITY).unwrap();
    let mut beacon = None;
    sim.world()
        .query::<&Beacon>()
        .for_each_entity(|id, _| beacon = Some(id));
    let beacon = beacon.unwrap();
    support::tap(&mut sim, "act");
    sim.present(&Settings::default());
    assert!(sim.looks().get::<Glow>(beacon).is_none());
    assert!(sim.looks().get::<Emitter3D>(beacon).is_none());
    support::axis(&mut sim, [0.0, 1.0]);
    sim.step(90);
    let press = sim.tick();
    support::tap(&mut sim, "act");
    sim.present(&Settings::default());
    let glow = sim.looks().get::<Glow>(beacon).unwrap();
    assert_eq!(glow.emissive.value, UNLIT);
    assert!(glow.emissive.target[0] > glow.emissive.target[2]);
    assert_eq!(
        sim.looks().get::<Emitter3D>(beacon).unwrap().start_tick,
        press.0
    );
}
