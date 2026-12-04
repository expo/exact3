//! Tests for extra 3D primitives (cone, ring, torus), opt-in GPU effects
//! (`Solids::effects()`), 3D GPU-evaluated particles (`Particles3D`), and the
//! combined 4x MSAA + SSAO + Bloom + 3D + Particles3D pipeline.
#![cfg(not(target_arch = "wasm32"))]

use crate::device;
use exact_game_3d::{
    effects_list, lamp_list, particles_list, Atmosphere, Emitter3D, Environment, Fill, Lamp,
    Material, ParticleBlend, ParticleShape, Particles3D, Shadows, Shape, Solid, Solids, SpawnShape,
    Sun, SurfaceEffect,
};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{
    ao_list, bloom_list, grade_list, tone_map_list, AmbientOcclusion, Bloom, Grade, Post,
    ToneCurve, ToneMap, ViewPost,
};
use exact_game_render_core::{Place, Renderer, SampleCount, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Frame, Handle, PresentTarget, TextureDesc, TextureUsage,
};

const SIZE: [u32; 2] = [64, 64];

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct FxArgs {
    rainbow: bool,
    particles: bool,
    msaa_and_ao: bool,
    cascade: bool,
    masonry: bool,
    /// Two stops darker, so a pale surface's detail is not lost to white.
    dim: bool,
}

components! { resources: [FxArgs], }

fn at(x: f32, y: f32, z: f32) -> Place {
    Place(Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    })
}

struct Scene;

impl Game for Scene {
    type Args = FxArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_render_core::list())
            .list(exact_game_3d::list())
            .list(effects_list())
            .list(lamp_list())
            .list(particles_list())
            .list(exact_game_post::list())
            .list(ao_list())
            .list(bloom_list())
            .list(grade_list())
            .list(tone_map_list())
    }

    fn setup(w: &mut World, args: &FxArgs) {
        w.insert_resource(*args);
    }

    fn tick(_: &mut World, _: &Input, _: &FxArgs) {}

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let args = *out.resource::<FxArgs>(w);
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.4, -0.8, -0.4), 60_000.0).shadows(true))
                .look(Fill::new(Vec3::new(0.5, -0.5, 0.4), 10_000.0))
                .look(Environment::day())
                .look(Atmosphere {
                    wind: [0.8, 0.6, 0.08, 2.5],
                    dusk_strength: 0.6,
                    linear_fog: [18.0, 48.0, 0.35],
                    rim_strength: 0.25,
                    ..Atmosphere::default()
                });
            out.instance("lamp").look(at(1.2, 1.4, 1.2)).look(Lamp::new(
                [1.0, 0.75, 0.35],
                12_000.0,
                8.0,
            ));

            out.instance("floor")
                .look(Place(Pose::IDENTITY))
                .look(Solid::new(
                    exact_game_3d::ShapeId(0),
                    exact_game_3d::MaterialId(if args.masonry { 5 } else { 0 }),
                ));

            out.instance("cone")
                .look(at(-1.1, 0.6, 0.0))
                .look(Solid::new(
                    exact_game_3d::ShapeId(1),
                    exact_game_3d::MaterialId(if args.cascade {
                        4
                    } else if args.rainbow {
                        2
                    } else {
                        1
                    }),
                ));

            out.instance("ring")
                .look(at(0.0, 0.05, 0.0))
                .look(Solid::new(
                    exact_game_3d::ShapeId(2),
                    exact_game_3d::MaterialId(1),
                ));

            out.instance("torus")
                .look(at(1.1, 0.5, 0.0))
                .look(Solid::new(
                    exact_game_3d::ShapeId(3),
                    exact_game_3d::MaterialId(3),
                ));

            if args.particles {
                out.instance("sparkles").look(at(0.0, 1.0, 0.0)).look(
                    Emitter3D::burst(48, 0, 777)
                        .spawn(SpawnShape::Sphere(0.35))
                        .velocity(Vec3::new(0.0, 0.8, 0.0), 0.9)
                        .accel(Vec3::new(0.0, -1.2, 0.0))
                        .colour(
                            [35_000.0, 26_000.0, 4_000.0, 1.0],
                            [18_000.0, 8_000.0, 0.0, 0.0],
                        )
                        .size(0.28, 0.14)
                        .shape(ParticleShape::Sparkle)
                        .blend(ParticleBlend::Additive),
                );
                out.instance("rain").look(at(0.0, 3.0, 0.0)).look(
                    Emitter3D::stream(64, 999)
                        .spawn(SpawnShape::Box(Vec3::new(2.0, 0.5, 2.0)))
                        .velocity(Vec3::new(0.4, -6.0, 0.0), 0.4)
                        .accel(Vec3::ZERO)
                        .life(0.6, 1.0)
                        .colour(
                            [12_000.0, 16_000.0, 22_000.0, 0.8],
                            [12_000.0, 16_000.0, 22_000.0, 0.0],
                        )
                        .size(0.04, 0.04)
                        .stretch(7.0)
                        .shape(ParticleShape::Streak)
                        .blend(ParticleBlend::Alpha),
                );
            }
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let args = *w.resource::<FxArgs>();
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 2.2, 4.4),
                rotation: Quat::from_axis_angle(Vec3::X, -0.42),
                ..Pose::IDENTITY
            },
            Lens::perspective(0.85, 0.1),
        ));
        if args.msaa_and_ao {
            v.post(AmbientOcclusion::medium());
        }
        v.post(Bloom::default());
        v.post(Grade {
            exposure: if args.dim { -15.0 } else { -13.0 },
            ..Grade::default()
        });
        v.post(ToneMap {
            curve: ToneCurve::Filmic,
        });
    }
}

fn render(args: FxArgs, ticks: u64) -> Option<Vec<[u8; 4]>> {
    let mut gpu = device::device()?;
    let mut sim = Sim::new::<Scene>(args, 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: SIZE[0] as f32,
            height: SIZE[1] as f32,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    if args.msaa_and_ao {
        renderer.msaa(SampleCount::Four);
    }
    let mut solids = Solids::new();
    solids.shadows(Shadows::new().cascades(2).size(256).distance(20.0));
    solids.lamps();
    solids.effects();
    solids.shape(Shape::plane(6.0, 6.0));
    solids.shape(Shape::cone(0.55, 0.65, 16));
    solids.shape(Shape::ring(0.35, 0.75, 24));
    solids.shape(Shape::torus(0.55, 0.18, 24, 12));
    solids.material(
        Material::new([0.28, 0.22, 0.16])
            .roughness(0.85)
            .grid(2.0, 0.08, 0.35),
    );
    solids.material(Material::new([0.75, 0.35, 0.2]).clearcoat(0.5).rim(0.3));
    solids.material(
        Material::new([0.9, 0.9, 0.9])
            .sway(0.4)
            .surface_fx(SurfaceEffect::Rainbow),
    );
    solids.material(
        Material::new([0.85, 0.7, 0.2])
            .metallic(0.8)
            .roughness(0.25)
            .surface_fx(SurfaceEffect::Gold),
    );
    solids.material(Material::new([0.6, 0.7, 0.75]).surface_fx(SurfaceEffect::Cascade));
    solids.material(
        Material::new([0.28, 0.22, 0.16])
            .roughness(0.85)
            .grid(2.0, 0.08, 0.35)
            .surface_fx(SurfaceEffect::Masonry),
    );
    renderer.add(solids);
    renderer.add(Particles3D::new());
    renderer.add(
        Post::new()
            .lit()
            .effect::<AmbientOcclusion>()
            .effect::<Bloom>()
            .effect::<Grade>(),
    );
    renderer.light(ViewId(0));
    renderer.advance(&mut sim, &mut [&mut view], ticks, &Settings::default());

    let tex = Handle::new(0, 1);
    let init = Frame {
        commands: vec![Command::CreateTexture(
            tex,
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: SIZE[0],
                    height: SIZE[1],
                },
                format: TARGET_FORMAT,
                usage: TextureUsage::RENDER_ATTACHMENT
                    | TextureUsage::TEXTURE_BINDING
                    | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        )],
        bytes: Vec::new(),
    };
    let target = PresentTarget::SharedTexture(tex);
    let mut frame = renderer.frame(&sim, &view, 0.5, target);
    frame.commands.insert(
        frame.commands.len() - 1,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    );
    let raw = device::draw(&mut gpu, &[init, frame]).pop().unwrap();
    Some(
        raw.chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect(),
    )
}

#[test]
fn cone_ring_torus_have_unit_normals_and_valid_indices() {
    for shape in [
        Shape::cone(0.5, 1.0, 16),
        Shape::ring(0.25, 0.75, 24),
        Shape::torus(1.0, 0.25, 24, 12),
    ] {
        assert!(!shape.vertices.is_empty());
        assert_eq!(shape.indices.len() % 3, 0);
        for &idx in &shape.indices {
            assert!((idx as usize) < shape.vertices.len());
        }
        for v in &shape.vertices {
            let len = v.normal.length();
            assert!((len - 1.0).abs() < 1e-3, "non-unit normal: {:?}", v.normal);
        }
    }
}

#[test]
fn full_pipeline_msaa_ssao_bloom_effects_and_particles_renders() {
    let Some(base) = render(
        FxArgs {
            rainbow: false,
            particles: false,
            msaa_and_ao: true,
            cascade: false,
            masonry: false,
            dim: false,
        },
        10,
    ) else {
        return;
    };
    let with_fx = render(
        FxArgs {
            rainbow: true,
            particles: true,
            msaa_and_ao: true,
            cascade: false,
            masonry: false,
            dim: false,
        },
        15,
    )
    .unwrap();
    let diff = base.iter().zip(&with_fx).filter(|(a, b)| a != b).count();
    assert!(
        diff >= 100,
        "expected rainbow FX and 3D particles to visibly change pixels, diff={diff}"
    );
}

#[test]
fn cascade_surface_falls_over_time() {
    let args = |cascade| FxArgs {
        rainbow: false,
        particles: false,
        msaa_and_ao: false,
        cascade,
        masonry: false,
        dim: true,
    };
    let Some(still_a) = render(args(false), 10) else {
        return;
    };
    let still_b = render(args(false), 31).unwrap();
    let fall_a = render(args(true), 10).unwrap();
    let fall_b = render(args(true), 31).unwrap();
    let moved = |a: &[[u8; 4]], b: &[[u8; 4]]| {
        a.iter()
            .zip(b)
            .filter(|(p, q)| (0..3).any(|c| p[c].abs_diff(q[c]) > 6))
            .count()
    };
    let still = moved(&still_a, &still_b);
    let fall = moved(&fall_a, &fall_b);
    assert!(
        fall > still + 40,
        "a cascade surface should change as time passes: {fall} pixels moved, {still} without it"
    );
}

#[test]
fn masonry_lays_courses_on_a_surface() {
    let args = |masonry| FxArgs {
        rainbow: false,
        particles: false,
        msaa_and_ao: false,
        cascade: false,
        masonry,
        dim: false,
    };
    let Some(plain) = render(args(false), 10) else {
        return;
    };
    let laid = render(args(true), 10).unwrap();
    let changed = plain
        .iter()
        .zip(&laid)
        .filter(|(p, q)| (0..3).any(|c| p[c].abs_diff(q[c]) > 6))
        .count();
    assert!(
        changed > 300,
        "a masonry floor should differ from the same floor bare: {changed} pixels changed"
    );
}
