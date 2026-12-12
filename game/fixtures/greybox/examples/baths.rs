//! Glass Hall. Walk the decks, ride the slide and inspect a held view.
#[path = "baths/edit.rs"]
mod edit;
#[path = "baths/finish.rs"]
mod finish;
#[path = "baths/hall.rs"]
mod hall;
#[path = "baths/live.rs"]
mod live;
#[path = "baths/pick.rs"]
mod pick;
#[path = "baths/trip.rs"]
mod trip;
use trip::Trip;

use exact_game_3d::{Lighting, Shadows, Solids, Sun};
use exact_game_core::math::{self, Pose, Vec3 as V};
use exact_game_core::*;
use exact_game_post::{
    AmbientOcclusion, Bloom, Effect, Grade, ParameterKind, Parameters, SnippetField, ToneCurve,
    ToneMap, ViewPost, Vignette,
};
use exact_game_render_core::{Place, Renderer};

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Shot {
    eye: V,
    focus: V,
    travel: V,
    sun: V,
    lens: f32,
    exposure: f32,
    sun_lux: f32,
    sky_fill: f32,
    bounce: f32,
    balcony_cd: f32,
    smoothing: f32,
    ripples: f32,
    reflections: bool,
    visitors: bool,
    guide: bool,
    slide_x: f32,
    walker_x: f32,
    materials: finish::Materials,
}

impl Default for Shot {
    fn default() -> Self {
        parse(include_str!("baths/shot.json")).unwrap()
    }
}

fn parse(text: &str) -> Result<Shot, String> {
    let doc = serde_json::from_str(include_str!("baths/shot.json")).map_err(|e| e.to_string())?;
    let edits = serde_json::from_str(text).map_err(|e| e.to_string())?;
    patch(doc, edits)
}

fn patch(
    mut doc: serde_json::Value,
    mut edits: serde_json::Map<String, serde_json::Value>,
) -> Result<Shot, String> {
    let mut materials = Default::default();
    finish::patch(&mut materials, &doc["materials"])?;
    if let Some(changes) = edits.remove("materials") {
        finish::patch(&mut materials, &changes)?;
    }
    for (key, value) in edits {
        let Some(slot) = doc.get_mut(&key) else {
            return Err(format!(
                "unknown field {key}, use a field from baths/shot.json"
            ));
        };
        *slot = value;
    }
    let vector = |k: &str| {
        let [x, y, z]: [f32; 3] = serde_json::from_value(doc[k].clone())
            .map_err(|_| format!("expected a vector for {k}"))?;
        if [x, y, z].iter().any(|n| !n.is_finite() || n.abs() > 500.) {
            return Err(format!("{k} is outside the hall's coordinate range"));
        }
        Ok::<V, String>(V::new(x, y, z))
    };
    let scalar = |k: &str, lo, hi| {
        doc[k]
            .as_f64()
            .map(|v| v as f32)
            .filter(|v| (lo..=hi).contains(v))
            .ok_or_else(|| format!("{k} must be in {lo}..={hi}"))
    };
    // A written shot already has a unit sun. Renormalizing can change its last bit.
    let sun = vector("sun")?;
    let shot = Shot {
        materials,
        guide: doc["guide"].as_bool().ok_or("expected guide switch")?,
        slide_x: scalar("slide_x", -2.5, 2.5)?,
        walker_x: scalar("walker_x", 5.16, 6.)?,
        eye: vector("eye")?,
        focus: vector("focus")?,
        travel: vector("travel")?,
        sun: if (sun.length() - 1.).abs() <= 2. * f32::EPSILON {
            sun
        } else {
            sun.normalize_or_zero()
        },
        lens: scalar("lens", 0.25, 1.6)?,
        exposure: scalar("exposure", -24., 0.)?,
        sun_lux: scalar("sun_lux", 0., 100000.)?,
        sky_fill: scalar("sky_fill", 0., 2.)?,
        bounce: scalar("bounce", 0., 2.)?,
        balcony_cd: scalar("balcony_cd", 0., 30000.)?,
        smoothing: scalar("smoothing", 0., 1.)?,
        ripples: scalar("ripples", 0., 3.)?,
        visitors: doc["visitors"]
            .as_bool()
            .ok_or("expected visitors switch")?,
        reflections: doc["reflections"]
            .as_bool()
            .ok_or("expected reflections switch")?,
    };
    if shot.eye.y.min(shot.eye.y + shot.travel.y) < 0.5 || shot.sun.y <= 0.0 || shot.sun.z >= 0.0 {
        return Err("keep the camera above the pool and the sun above the ocean horizon".into());
    }
    if shot.eye.z + shot.travel.z.min(0.) <= shot.focus.z + 0.1 {
        return Err("keep the focus seaward of the camera throughout its travel".into());
    }
    Ok(shot)
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Pool {
    eye: [f32; 3],
    sun: [f32; 3],
    ripples: f32,
    reflections: f32,
    slide_x: f32,
    splash: f32,
    sunlight: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Edges {
    strength: f32,
}

components! { resources: [Shot, Trip], looks: [Pool, Edges], }

impl Effect for Edges {
    const NAME: &'static str = "hall-edges";
    const GLOBALS: bool = true;
    const WGSL: &'static str = include_str!("baths/edges.wgsl");
    const FIELDS: &'static [SnippetField] = &[SnippetField {
        name: "strength",
        blend: ParameterKind::Blend,
    }];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.strength);
    }
}

impl Effect for Pool {
    const NAME: &'static str = "glass-hall";
    const DEPTH: bool = true;
    const SCENE_COVERAGE: bool = true;
    const GLOBALS: bool = true;
    const TIME: bool = true;
    const WGSL: &'static str = include_str!("baths/pool.wgsl");
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "eye",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "sun",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "ripples",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "reflections",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "slide_x",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "splash",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "sunlight",
            blend: ParameterKind::Blend,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        out.vec3(self.eye);
        out.vec3(self.sun);
        out.f32(self.ripples);
        out.f32(self.reflections);
        out.f32(self.slide_x);
        out.f32(self.splash);
        out.f32(self.sunlight);
    }
}

fn mirror() -> Pose {
    Pose {
        scale: V::new(1., -1., 1.),
        ..Pose::IDENTITY
    }
}

struct Baths;

impl Game for Baths {
    type Args = Shot;
    fn registration() -> Registration {
        let registration = Registration::new()
            .hz(60)
            .list(list())
            .list(exact_game_audio::list())
            .list(exact_game_render_core::list())
            .list(exact_game_3d::list())
            .list(exact_game_3d::effects_list())
            .list(exact_game_3d::lamp_list())
            .list(exact_game_3d::bounce_list())
            .list(exact_game_post::list())
            .list(exact_game_post::bloom_list())
            .list(exact_game_post::ao_list());
        #[cfg(feature = "screen-hud")]
        let registration = registration.list(exact_game_2d::hud_list());
        registration
    }
    fn setup(w: &mut World, args: &Shot) {
        w.insert_resource(*args);
        w.insert_resource(Trip::default());
    }
    fn tick(w: &mut World, input: &Input, _: &Shot) {
        live::receive(w, input);
        let keys = input.player(Player(0));
        let slide = w.resource::<Shot>().slide_x;
        let before = *w.resource::<Trip>();
        let mut next = before;
        next.step(
            slide,
            keys.axis("move"),
            keys.axis("look"),
            keys.pressed("act"),
            keys.pressed("jump"),
        );
        if let Some(cue) = next.cue(before) {
            use exact_game_audio::{play, Gain, SoundId};
            play(w, SoundId::named(cue)).gain(Gain::new(if cue == "baths.splash" {
                0.62
            } else {
                0.31
            }));
        }
        if next != before {
            *w.resource_mut::<Trip>() = next;
        }
    }
    fn present(read: &Read, out: &mut Present, _: &Settings) {
        out.global(|out| {
            let shot = *out.resource::<Shot>(read);
            let mut light = Lighting::twilight();
            light.sun = Sun::new(-shot.sun, shot.sun_lux)
                .colour([1., 0.69, 0.41])
                .shadows(true);
            light.fill.illuminance = 3850. * shot.sky_fill;
            light.fill.colour = [0.49, 0.74, 1.0];
            light.environment.ambient = 0.77 * shot.sky_fill;
            light.environment.ground = [480., 970., 910.];
            light.environment.horizon = [1680., 2020., 2560.];
            light.environment.zenith = [815., 1390., 2420.];
            light.environment.fog.density = 0.;
            light.present_with_atmosphere(out);
            out.instance("bounce").look(hall::bounce(&light, &shot));
            hall::place(out, shot, read.tick().0);
        });
    }
    fn view(read: &Read, v: &mut ViewTick) {
        let shot = read.resource::<Shot>();
        let trip = *read.resource::<Trip>();
        let (eye, focus, lens) = trip.camera(*shot, read.tick().0);
        let rotation = exact_game_camera::look_rotation(focus - eye, V::Y);
        v.camera(Camera::new(
            Pose {
                translation: eye,
                rotation,
                ..Pose::IDENTITY
            },
            Lens::perspective(lens, 0.1),
        ));
        #[cfg(feature = "screen-hud")]
        if shot.guide || trip.mode != trip::Mode::Gallery {
            trip.guide(v, shot.slide_x);
        }
        v.post(AmbientOcclusion::medium());
        v.post(Pool {
            eye: [eye.x, eye.y, eye.z],
            sun: [shot.sun.x, shot.sun.y, shot.sun.z],
            ripples: shot.ripples,
            slide_x: shot.slide_x,
            splash: trip.splash(),
            sunlight: shot.sun_lux / 48000.,
            reflections: if shot.reflections { 1. } else { 0. },
        });
        v.post(Grade {
            exposure: shot.exposure,
            saturation: 1.02,
            ..Grade::default()
        });
        v.post(Bloom {
            threshold: 0.98,
            intensity: 0.135,
            radius: 3.5,
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
        v.post(Vignette {
            strength: 0.36,
            ..Vignette::default()
        });
        v.post(Edges {
            strength: shot.smoothing,
        });
    }
}

fn producers(r: &mut Renderer) {
    r.msaa(exact_gpu_device::SampleCount::Four);
    let mut solids = Solids::new();
    solids.effects();
    solids.translucency();
    solids.diffuse_bounce();
    solids.no_sky();
    solids.lamps();
    solids.shadows(
        Shadows::new()
            .cascades(2)
            .size(2048)
            .distance(47.)
            .quality(exact_game_3d::ShadowQuality::High),
    );
    hall::register(&mut solids);
    r.add(solids);
    r.add(exact_game_post::post!(lit;builtins,AmbientOcclusion,Pool,Bloom,Edges));
    #[cfg(feature = "screen-hud")]
    r.add(exact_game_2d::Sprites::screen_hud());
    r.light(ViewId(0));
}

fn main() -> std::process::ExitCode {
    let path = live::path();
    let initial = live::read(&path);
    let shot = match live::decode(&initial) {
        Ok(shot) => shot,
        Err(_) if std::env::args_os().len() == 1 && std::env::var_os("BATHS_SHOT").is_none() => {
            Shot::default()
        }
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            return std::process::ExitCode::FAILURE;
        }
    };
    let options = options(shot);
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("--pick") => pick::run(&options, args).map(|value| println!("{value}")),
        Some("--edit") => edit::run(&options, args),
        _ if std::env::args()
            .skip(1)
            .any(|s| matches!(s.as_str(), "--offscreen" | "--held" | "--reload-stdio")) =>
        {
            return exact_game_native::run(options)
        }
        _ => return live::run(options, path, initial),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn sounds() -> exact_game_audio::Audio {
    use exact_game_audio::{Envelope, Filter, Noise, Source};
    let mut bank = exact_game_greybox::host::sounds();
    for (name, seconds, attack, decay, sustain, release, hz) in [
        ("baths.rush", 1.48, 1.17, 0.04, 0.82, 0.18, 1640.),
        ("baths.splash", 1.25, 0.014, 0.41, 0.20, 0.65, 3200.),
        ("baths.stroke", 0.62, 0.07, 0.24, 0.12, 0.24, 1100.),
    ] {
        let envelope = Envelope {
            attack,
            decay,
            sustain,
            release,
        };
        bank = bank
            .sound(name, Source::Noise(Noise { seconds, envelope }))
            .filter(name, Filter::low_pass(hz));
    }
    bank
}

fn options(shot: Shot) -> exact_game_native::Options<Baths> {
    let start = exact_game_native::Start::<Baths>::new(
        Identity {
            logic: 1232007,
            content: 5,
        },
        shot,
    )
    .producers(producers)
    .consumer(|run, reader| exact_game_native_sound::consumer(&sounds(), run, reader));
    exact_game_native::Options {
        title: "Glass Hall",
        start,
        bindings: Some(exact_game_greybox::bindings()),
        size: [1280., 720.],
    }
}

#[test]
fn reflection_fixes_the_waterline_and_inverts_height() {
    use exact_game_core::math::Vec3;
    let water = Vec3::new(2.0, 0.0, -3.0);
    let visitor = water + Vec3::Y;
    let valid = |m: exact_game_core::math::Pose| {
        m.transform(water) == water && m.transform(visitor) == water - Vec3::Y
    };
    assert!(!valid(exact_game_core::math::Pose::IDENTITY));
    assert!(valid(mirror()));
}

#[test]
fn bad_shot_is_rejected_before_the_first_frame() {
    let template = include_str!("baths/shot.json");
    let doc: serde_json::Value = serde_json::from_str(template).unwrap();
    let variant = parse(r#"{"slide_x":-1.25}"#).unwrap();
    assert_eq!(
        variant,
        Shot {
            slide_x: -1.25,
            ..Shot::default()
        }
    );
    assert!(parse(template).is_ok());
    for (key, value) in [
        ("lens", serde_json::json!(0)),
        ("sun_lux", serde_json::json!(-1)),
        ("sky_fill", serde_json::json!(2.01)),
        ("bounce", serde_json::json!(-0.01)),
        ("balcony_cd", serde_json::json!(30001)),
        ("smoothing", serde_json::json!(1.1)),
        ("ripples", serde_json::json!(-0.1)),
        ("sun", serde_json::json!([0, 0, 0])),
        ("travel", serde_json::json!([0, -15, 0])),
        ("focus", doc["eye"].clone()),
        ("visitors", serde_json::json!("yes")),
        ("slide_x", serde_json::json!(5.58)),
        ("slide_z", serde_json::json!(1)),
        ("walker_x", serde_json::json!(4.5)),
    ] {
        let mut doc = doc.clone();
        doc[key] = value;
        assert!(parse(&doc.to_string()).is_err(), "accepted invalid {key}");
    }
}

#[test]
fn seeded_route_needs_the_ladder() {
    use exact_game_native::{held, Command};
    let finish = |slide_x| {
        let command = Command {
            held: true,
            ticks: 680,
            input: Some(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/baths/ride.input"),
            ),
            ..Command::default()
        };
        let (world, drawn) = held::run(
            &options(Shot {
                slide_x,
                ..Shot::default()
            }),
            &command,
        )
        .unwrap();
        let trip = *world.sim().world().resource::<Trip>();
        (trip.phase(), drawn.hash, drawn.sound.unwrap())
    };
    let completed = finish(0.65);
    assert_eq!(completed.0, "swim");
    assert_eq!(completed, finish(0.65));
    let missed = finish(-2.);
    assert_eq!(missed.0, "walk");
    assert_ne!(completed.2, missed.2);
}

#[test]
fn seeded_live_edit_preserves_the_ride() {
    use exact_game_native::{held, Command, Event};
    let command = Command {
        held: true,
        ticks: 526,
        input: Some(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/baths/ride.input"),
        ),
        ..Command::default()
    };
    let (mut world, _) = held::run(&options(Shot::default()), &command).unwrap();
    let mut expected = *world.sim().world().resource::<Trip>();
    assert_eq!(expected.phase(), "slide");
    let dim = parse(r#"{"exposure":-13,"walker_x":5.25}"#).unwrap();
    let moved = Shot {
        slide_x: -2.,
        ..Shot::default()
    };
    for (i, edit) in [dim, moved].iter().enumerate() {
        world
            .apply(Event::Message(live::TOPIC.into(), data::encode(edit)))
            .unwrap();
        world.session.advance(1).unwrap();
        expected.step(dim.slide_x, [0.; 2], [0.; 2], false, false);
        let read = world.sim().world();
        assert_eq!(read.tick().0, 527 + i as u64);
        assert_eq!(*read.resource::<Trip>(), expected);
        assert_eq!(*read.resource::<Shot>(), dim);
    }
    world.session.advance(152).unwrap();
    assert_eq!(world.sim().world().resource::<Trip>().phase(), "swim");
}
