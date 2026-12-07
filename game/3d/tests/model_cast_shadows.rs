//! Per-instance directional shadow opt-out (`ModelLook::cast_shadows`) across
//! static models, unready stand-ins, socketed stand-ins, and animated models (LLP 1183.007 L3).
#![cfg(not(target_arch = "wasm32"))]

use crate::device;
use crate::model_scene;

use exact_game_3d::{
    Material, MaterialId, ModelAssets, ModelLook, Shadows, Shape, ShapeId, Solid, Solids,
    SolidsFault, Sun, Vertex,
};
use exact_game_asset::{Model, Shelf};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_post::{Grade, Post, ToneCurve, ToneMap, ViewPost};
use exact_game_render_core::{PassTarget, Renderer, ScheduledPass, TARGET_FORMAT};
use exact_gpu_device::{
    Command, Frame, Handle, PresentTarget, SampleCount, TextureDesc, TextureUsage,
};

const SIDE: u32 = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct SceneCfg {
    cast: bool,
    with_stand_in: bool,
    mirrored: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Caster;

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Ground;

components! { saved: [Caster, Ground], resources: [SceneCfg] }

struct ShadowScene;

fn unit_quad() -> Shape {
    Shape {
        vertices: [
            (0.0, 0.0, 0.0),
            (1.0, 0.0, 0.0),
            (1.0, 1.0, 0.0),
            (0.0, 1.0, 0.0),
        ]
        .map(|(x, y, z)| Vertex::new(Vec3::new(x, y, z), Vec3::Z))
        .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
    }
}

impl Game for ShadowScene {
    type Args = SceneCfg;
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_3d::list())
            .list(exact_game_render_core::list())
            .list(list())
    }
    fn setup(w: &mut World, args: &SceneCfg) {
        w.insert_resource(*args);
        w.spawn((
            Ground,
            Transform(Pose {
                translation: Vec3::new(-10.0, -10.0, 0.0),
                scale: Vec3::new(20.0, 20.0, 1.0),
                ..Pose::IDENTITY
            }),
        ));
        w.spawn((
            Caster,
            Transform(Pose {
                translation: Vec3::new(if args.mirrored { -0.9 } else { -2.4 }, -0.5, 2.0),
                scale: Vec3::new(if args.mirrored { -2.0 } else { 2.0 }, 2.0, 2.0),
                ..Pose::IDENTITY
            }),
        ));
    }
    fn tick(_: &mut World, _: &Input, _: &SceneCfg) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        let cfg = *w.resource::<SceneCfg>();
        p.global(|out| {
            out.instance("sun")
                .look(Sun::new(Vec3::new(0.8, 0.0, -1.0), 1000.0).shadows(true));
        });
        p.each::<Ground>(w, |_, _, out| {
            out.look(Solid::new(ShapeId(0), MaterialId(0)));
        });
        p.each::<Caster>(w, |_, _, out| {
            let mut look = ModelLook::of(Model::named("model-0.glb")).cast_shadows(cfg.cast);
            if cfg.with_stand_in {
                look = look.stand_in(Solid::new(ShapeId(0), MaterialId(1)));
            }
            out.look(look);
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 0.0, 8.0),
                ..Pose::IDENTITY
            },
            Lens::orthographic(8.0),
        ));
        v.post(Grade {
            exposure: -8.0,
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    StaticReady,
    StandInUnready,
    AnimatedReady,
    SocketStandInUnready,
}

fn load_animated(
    assets: &ModelAssets<exact_game_3d::Animated>,
    baked: &model_scene::Baked,
    renderer: &mut Renderer,
) {
    let mut arrival = assets.group("start", 65536).unwrap();
    loop {
        let waiting: Vec<_> = arrival.wanted().collect();
        if waiting.is_empty() {
            break;
        }
        for digest in waiting {
            let bytes = baked
                .records
                .iter()
                .find(|r| r.0 == digest)
                .unwrap()
                .1
                .to_vec();
            arrival.record(digest, bytes).unwrap();
        }
    }
    while !arrival.step(renderer).unwrap() {}
}

fn make_frame(sim: &Sim, view: &View, renderer: &mut Renderer, create: bool) -> Frame {
    let target = Handle::new(0, 1);
    let mut f = renderer.frame(sim, view, 1.0, PresentTarget::SharedTexture(target));
    if create {
        f.commands.insert(
            0,
            Command::CreateTexture(
                target,
                TextureDesc {
                    size: exact_gpu_device::Size {
                        width: SIDE,
                        height: SIDE,
                    },
                    format: TARGET_FORMAT,
                    usage: TextureUsage::RENDER_ATTACHMENT
                        | TextureUsage::COPY_SRC
                        | TextureUsage::TEXTURE_BINDING,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
        );
    }
    f.commands.push(Command::ReadTexture {
        texture: target,
        into: 1,
    });
    f
}

struct CaseReading {
    center_luma: u8,
    lit_luma: u8,
    caster_pixel: [u8; 3],
    lit_pixel: [u8; 3],
    caster_reported: usize,
    draw_count: usize,
}

fn render_case(mode: Mode, cfg: SceneCfg, fault: Option<SolidsFault>) -> Option<CaseReading> {
    let mut gpu = device::device()?;
    let baked = model_scene::baked(1);
    let assets = ModelAssets::new(Shelf::default(), &baked.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.shape(unit_quad());
    // Material 0: white ground (receives shadows); Material 1: dark blue caster stand-in (casts: true).
    solids.material(Material::new([1.0; 3]).casts(false));
    solids.material(Material::new([0.1, 0.15, 0.6]).casts(true));
    solids.shadows(Shadows::new().size(256).cascades(1).distance(20.0));
    if let Some(f) = fault {
        solids.inject(f);
    }
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    match mode {
        Mode::StaticReady | Mode::StandInUnready => {
            solids.models(assets.clone());
            renderer.add(solids);
            renderer.add(Post::builtins().lit());
            if matches!(mode, Mode::StaticReady) {
                model_scene::load(&assets, &baked, &mut renderer);
            }
        }
        Mode::AnimatedReady => {
            let (solids, state) = solids.animated_models(assets, 4, 4).unwrap();
            renderer.add(solids);
            renderer.add(Post::builtins().lit());
            load_animated(state.assets(), &baked, &mut renderer);
        }
        Mode::SocketStandInUnready => {
            let (solids, _state) = solids.socket_models(assets, 4, 4).unwrap();
            renderer.add(solids);
            renderer.add(Post::builtins().lit());
        }
    }

    let mut sim = Sim::new::<ShadowScene>(cfg, 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: SIDE as f32,
            height: SIDE as f32,
        },
        1.0,
    )
    .lit();
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());

    let frame = make_frame(&sim, &view, &mut renderer, true);
    let draw_count = frame
        .commands
        .iter()
        .filter(|c| matches!(c, Command::Draw(_, _) | Command::DrawIndexed(_, _, _)))
        .count();
    let report = renderer.report(&sim, &view, 1.0);
    // Ground is entity 0; caster is entity 1.
    let caster_reported = report
        .seen
        .iter()
        .filter(|it| {
            matches!(
                it.owner,
                Owner::Entity(Entity {
                    index: 1,
                    generation: 0
                })
            )
        })
        .count();

    let images = device::draw(&mut gpu, &[frame]);
    let img = &images[0];
    let rgb = |x: u32, y: u32| {
        let o = ((y * SIDE + x) * 4) as usize;
        [img[o], img[o + 1], img[o + 2]]
    };
    // Center (32, 32) is world (0, 0) where the caster at [-2.4..-0.9] casts its shadow.
    let center_luma = rgb(SIDE / 2, SIDE / 2)[0];
    // Far right (56, 32) is unshadowed white ground at world (+3, 0).
    let lit_pixel = rgb(56, SIDE / 2);
    // Left (19, 32) is world (-1.625, 0), directly on the caster surface.
    let caster_pixel = rgb(19, SIDE / 2);
    Some(CaseReading {
        center_luma,
        lit_luma: lit_pixel[0],
        caster_pixel,
        lit_pixel,
        caster_reported,
        draw_count,
    })
}

fn check_mode(mode: Mode, fault: Option<SolidsFault>) -> Result<(), String> {
    let with_stand_in = matches!(mode, Mode::StandInUnready | Mode::SocketStandInUnready);
    let Some(cast_reading) = render_case(
        mode,
        SceneCfg {
            cast: true,
            with_stand_in,
            mirrored: false,
        },
        fault,
    ) else {
        return Err("no adapter".to_string());
    };
    if cast_reading.lit_luma < 100 {
        return Err(format!("lit ground too dark: {}", cast_reading.lit_luma));
    }
    if cast_reading.center_luma >= cast_reading.lit_luma / 2 {
        return Err(format!(
            "{mode:?} cast_shadows(true) did not cast shadow: center={}, lit={}",
            cast_reading.center_luma, cast_reading.lit_luma
        ));
    }

    for mirrored in [false, true] {
        let reading = render_case(
            mode,
            SceneCfg {
                cast: false,
                with_stand_in,
                mirrored,
            },
            fault,
        )
        .ok_or_else(|| "adapter disappeared".to_string())?;
        if reading.caster_reported == 0 {
            return Err(format!(
                "{mode:?} cast_shadows(false) missing from look report (mirrored={mirrored})"
            ));
        }
        // Verify the caster itself is still visibly drawn in the colour pass (not skipped).
        let caster_diff = reading
            .caster_pixel
            .iter()
            .zip(reading.lit_pixel)
            .map(|(&a, b)| a.abs_diff(b))
            .max()
            .unwrap_or(0);
        if caster_diff < 12 {
            return Err(format!(
                "{mode:?} cast_shadows(false) disappeared from colour pass (mirrored={mirrored}): caster={:?}, lit={:?}",
                reading.caster_pixel, reading.lit_pixel
            ));
        }
        if reading.center_luma + 4 < reading.lit_luma {
            return Err(format!(
                "{mode:?} cast_shadows(false) cast a shadow (mirrored={mirrored}): center={}, lit={}",
                reading.center_luma, reading.lit_luma
            ));
        }
        // Exactly one shadow cascade draw is omitted; colour pass draw remains.
        if reading.draw_count != cast_reading.draw_count - 1 {
            return Err(format!(
                "{mode:?} cast_shadows(false) expected {} draws (one fewer shadow draw), got {} (mirrored={mirrored})",
                cast_reading.draw_count - 1,
                reading.draw_count
            ));
        }
    }
    Ok(())
}

#[test]
fn model_look_cast_shadows_false_skips_shadow_pass_for_static_standin_and_animated() {
    if device::device().is_none() {
        eprintln!(
            "NOT RUN: model_look_cast_shadows_false_skips_shadow_pass_for_static_standin_and_animated: no adapter"
        );
        return;
    }
    for mode in [
        Mode::StaticReady,
        Mode::StandInUnready,
        Mode::AnimatedReady,
        Mode::SocketStandInUnready,
    ] {
        check_mode(mode, None).expect("cast_shadows(false) acceptance check");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_declined_casts_is_refused_for_model_look_cast_shadows() {
    if device::device().is_none() {
        eprintln!(
            "NOT RUN: seeded_declined_casts_is_refused_for_model_look_cast_shadows: no adapter"
        );
        return;
    }
    for mode in [
        Mode::StaticReady,
        Mode::StandInUnready,
        Mode::AnimatedReady,
        Mode::SocketStandInUnready,
    ] {
        let err = check_mode(mode, Some(SolidsFault::DeclinedCasts))
            .expect_err("SolidsFault::DeclinedCasts must fail the cast_shadows check");
        assert!(
            err.contains("cast a shadow") || err.contains("expected"),
            "unexpected error for seeded DeclinedCasts ({mode:?}): {err}"
        );
    }
}

#[test]
fn stand_in_arrival_depth_prepass_and_animated_toggle_preserve_no_cast_behaviour() {
    let Some(mut gpu) = device::device() else {
        eprintln!("NOT RUN: stand_in_arrival_depth_prepass_and_animated_toggle: no adapter");
        return;
    };
    let baked = model_scene::baked(1);

    // 1. Spawn unready with stand_in + cast_shadows(false), then load model -> exercises
    //    CLASS | STOOD | MODEL_NO_CAST (drawn[3]) after arrival, plus view depth prepass (sun == 0).
    let assets = ModelAssets::new(Shelf::default(), &baked.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.shape(unit_quad());
    solids.material(Material::new([1.0; 3]).casts(false));
    solids.material(Material::new([0.1, 0.15, 0.6]).casts(true));
    solids.shadows(Shadows::new().size(256).cascades(1).distance(20.0));
    solids.models(assets.clone());
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    renderer.add(solids);
    renderer.add(Post::builtins().lit());

    let mut sim = Sim::new::<ShadowScene>(
        SceneCfg {
            cast: false,
            with_stand_in: true,
            mirrored: false,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: SIDE as f32,
            height: SIDE as f32,
        },
        1.0,
    )
    .lit();
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let before_arrival = make_frame(&sim, &view, &mut renderer, true);

    // Arrive the model while the entity still carries STOOD | MODEL_NO_CAST.
    model_scene::load(&assets, &baked, &mut renderer);
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let after_arrival = make_frame(&sim, &view, &mut renderer, false);
    let report = renderer.report(&sim, &view, 1.0);
    assert!(
        report.seen.iter().any(|it| matches!(
            it.owner,
            Owner::Entity(Entity {
                index: 1,
                generation: 0
            })
        )),
        "CLASS | STOOD | MODEL_NO_CAST model must remain in look report after arrival"
    );

    // Verify depth prepass (sun == 0) still draws the cast_shadows(false) model while shadow pass (sun == 1) skips it.
    let passes = [
        ScheduledPass::depth_only()
            .named("prepass.depth")
            .target(PassTarget::Depth("prepass.depth", [SIDE, SIDE])),
        ScheduledPass::color()
            .named("prepass.color")
            .target(PassTarget::Linear("prepass.color", [SIDE, SIDE])),
    ];
    let target = Handle::new(0, 1);
    let scheduled = renderer.frame_scheduled(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(target),
        &passes,
    );
    let mut pass_draws = Vec::new();
    let mut in_pass = false;
    let mut count = 0usize;
    for cmd in &scheduled.commands {
        match cmd {
            Command::BeginRenderPass(_) => {
                in_pass = true;
                count = 0;
            }
            Command::Draw(_, _) | Command::DrawIndexed(_, _, _) if in_pass => count += 1,
            Command::EndRenderPass => {
                pass_draws.push(count);
                in_pass = false;
            }
            _ => {}
        }
    }
    // frame_scheduled runs [prepass.depth (sun == 0), prepass.color]: both must draw
    // both the ground and the arrived CLASS | STOOD | MODEL_NO_CAST model.
    assert_eq!(
        pass_draws,
        vec![2, 2],
        "expected depth_prepass=2 and color=2 draws, got {pass_draws:?}"
    );

    let images = device::draw(&mut gpu, &[before_arrival, after_arrival]);
    let luma = |img: &[u8], x: u32| img[((SIDE / 2 * SIDE + x) * 4) as usize];
    for (idx, img) in images.iter().enumerate() {
        assert!(
            luma(img, SIDE / 2) + 4 >= luma(img, 56),
            "frame {idx} cast a shadow across stand-in arrival"
        );
    }

    // 2. Animated toggling, mirroring, and despawn leave zero stale shadow batches.
    let anim_assets = ModelAssets::new(Shelf::default(), &baked.catalogue).unwrap();
    let mut solids = Solids::new();
    solids.shape(unit_quad());
    solids.material(Material::new([1.0; 3]).casts(false));
    solids.material(Material::new([0.1, 0.15, 0.6]).casts(true));
    solids.shadows(Shadows::new().size(256).cascades(1).distance(20.0));
    let (solids, state) = solids.animated_models(anim_assets, 4, 4).unwrap();
    let mut anim_renderer = Renderer::new(Default::default(), 1, 1);
    anim_renderer.add(solids);
    anim_renderer.add(Post::builtins().lit());
    load_animated(state.assets(), &baked, &mut anim_renderer);

    let mut anim_sim = Sim::new::<ShadowScene>(
        SceneCfg {
            cast: true,
            with_stand_in: false,
            mirrored: false,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let mut anim_view = View::new(
        ViewId(0),
        Size {
            width: SIDE as f32,
            height: SIDE as f32,
        },
        1.0,
    )
    .lit();

    let mut gpu2 = device::device().unwrap();
    let mut frames = Vec::new();
    for (idx, (cast, mirrored)) in [(true, false), (false, false), (false, true), (true, true)]
        .into_iter()
        .enumerate()
    {
        anim_sim.edit(|w| {
            *w.resource_mut::<SceneCfg>() = SceneCfg {
                cast,
                with_stand_in: false,
                mirrored,
            };
            w.query::<(&Caster, &mut Transform)>()
                .for_each(|(_, mut t)| {
                    t.0.translation.x = if mirrored { -0.9 } else { -2.4 };
                    t.0.scale.x = if mirrored { -2.0 } else { 2.0 };
                });
        });
        anim_renderer.advance(
            &mut anim_sim,
            &mut [&mut anim_view],
            1,
            &Settings::default(),
        );
        frames.push(make_frame(
            &anim_sim,
            &anim_view,
            &mut anim_renderer,
            idx == 0,
        ));
    }
    // Despawn caster and verify shadow clears cleanly.
    anim_sim.edit(|w| {
        let mut doomed = Vec::new();
        w.query::<&Caster>().for_each_entity(|e, _| doomed.push(e));
        for e in doomed {
            w.despawn(e);
        }
    });
    anim_renderer.advance(
        &mut anim_sim,
        &mut [&mut anim_view],
        1,
        &Settings::default(),
    );
    frames.push(make_frame(&anim_sim, &anim_view, &mut anim_renderer, false));

    let images = device::draw(&mut gpu2, &frames);
    assert_eq!(images.len(), 5);
    assert!(luma(&images[0], SIDE / 2) < luma(&images[0], 56) / 2);
    assert!(luma(&images[1], SIDE / 2) + 4 >= luma(&images[1], 56));
    assert!(luma(&images[2], SIDE / 2) + 4 >= luma(&images[2], 56));
    assert!(luma(&images[3], SIDE / 2) < luma(&images[3], 56) / 2);
    assert!(luma(&images[4], SIDE / 2) + 4 >= luma(&images[4], 56));
}
