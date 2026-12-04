//! Unit, W1 seeded, and headless `exact-gpu-wgpu` tests for `exact-game-water`.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_3d::{Environment, Fill, Material, Shadows, Shape, Solid, Solids, Sun};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_post::{
    grade_list, tone_map_list, Bloom, Effect, Grade, Parameters, Post, SnippetField, ToneCurve,
    ToneMap, ViewPost,
};
use exact_game_render_core::{Renderer, SampleCount, TARGET_FORMAT};
use exact_game_water::{
    forward_sample, forward_with_steepnesses, list as water_list, map_radial_point,
    normalized_steepnesses, sample, GerstnerWave, WaterRenderer, WaterSurface, MAX_STEEPNESS_SUM,
};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, SubmissionId,
    TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;

const SIZE: [u32; 2] = [128, 96];

#[test]
fn gerstner_wave_evaluation_is_deterministic_and_locks_within_one_mm() {
    let presets = [
        WaterSurface::calm_cove(),
        WaterSurface::harbor_swell(),
        WaterSurface::storm_sea(),
        WaterSurface::blend(&WaterSurface::calm_cove(), &WaterSurface::storm_sea(), 0.5),
    ];

    for (idx, surface) in presets.iter().enumerate() {
        for &time_s in &[0.0f32, 1.37, 12.45] {
            for ix in -8..=8 {
                for iz in -8..=8 {
                    let x0 = ix as f32 * 2.1;
                    let z0 = iz as f32 * 2.1;
                    let f = forward_sample(surface, x0, z0, time_s);
                    let s = sample(surface, f.world.x, f.world.z, time_s);
                    let err = (s.height - f.world.y).abs();
                    assert!(
                        err < 0.001,
                        "preset {idx} at ({x0}, {z0}) t={time_s}: height err {err:.6}m >= 1mm"
                    );
                    assert!(s.normal.y > 0.0, "expected upward normal: {:?}", s.normal);
                }
            }
        }
    }

    // Bit-pinned repeatability across calls.
    let storm = WaterSurface::storm_sea();
    let a = sample(&storm, 3.25, -4.5, 2.75);
    let b = sample(&storm, 3.25, -4.5, 2.75);
    assert_eq!(a.height.to_bits(), b.height.to_bits());
    assert_eq!(a.displacement.x.to_bits(), b.displacement.x.to_bits());
    assert_eq!(a.displacement.y.to_bits(), b.displacement.y.to_bits());
    assert_eq!(a.displacement.z.to_bits(), b.displacement.z.to_bits());
    assert_eq!(a.normal.x.to_bits(), b.normal.x.to_bits());
    assert_eq!(a.velocity.y.to_bits(), b.velocity.y.to_bits());
}

#[test]
fn steepness_normalization_clamps_sum_and_seeded_unclamped_loops_are_refused() {
    let extreme = WaterSurface {
        sea_state: 1.0,
        waves: [
            GerstnerWave {
                dir: [1.0, 0.0],
                amplitude: 1.0,
                wavelength: std::f32::consts::TAU,
                steepness: 0.5,
                speed: 2.5,
            },
            GerstnerWave {
                dir: [0.98, 0.19],
                amplitude: 0.9,
                wavelength: std::f32::consts::TAU,
                steepness: 0.5,
                speed: 2.5,
            },
            GerstnerWave {
                dir: [0.95, -0.31],
                amplitude: 0.8,
                wavelength: std::f32::consts::TAU,
                steepness: 0.4,
                speed: 2.5,
            },
            GerstnerWave {
                dir: [1.0, 0.0],
                amplitude: 0.7,
                wavelength: std::f32::consts::TAU,
                steepness: 0.4,
                speed: 2.5,
            },
        ],
        ..WaterSurface::storm_sea()
    };

    let norm = normalized_steepnesses(&extreme);
    let norm_sum: f32 = norm.iter().sum();
    assert!(
        norm_sum <= MAX_STEEPNESS_SUM && norm_sum > 0.84,
        "normalized sum={norm_sum}"
    );

    // Normalized surface never folds (positive Jacobian everywhere).
    let mut min_det = f32::INFINITY;
    for ix in -12..=12 {
        for iz in -12..=12 {
            let x0 = ix as f32 * 0.25;
            let z0 = iz as f32 * 0.25;
            let f = forward_sample(&extreme, x0, z0, 0.0);
            min_det = min_det.min(f.jacobian_det);
            let s = sample(&extreme, f.world.x, f.world.z, 0.0);
            assert!(s.height.is_finite() && s.normal.y > 0.0);
        }
    }
    assert!(
        min_det > 0.14,
        "normalized Gerstner Jacobian should stay > 0.14, got {min_det}"
    );

    // Seeded W1 fault: bypassing steepness normalization produces negative Jacobian (crest loops!).
    let raw = extreme.waves.map(|w| w.steepness);
    assert!(raw.iter().sum::<f32>() > 1.0);
    let mut seeded_min_det = f32::INFINITY;
    for ix in -12..=12 {
        for iz in -12..=12 {
            let f =
                forward_with_steepnesses(&extreme, raw, ix as f32 * 0.25, iz as f32 * 0.25, 0.0);
            seeded_min_det = seeded_min_det.min(f.jacobian_det);
        }
    }
    assert!(
        seeded_min_det < 0.0,
        "seeded un-clamped steepness must loop (negative Jacobian), got {seeded_min_det}"
    );
}

#[test]
fn radial_grid_covers_dense_harbor_and_300m_horizon() {
    let center = map_radial_point(0.0, 0.0);
    assert_eq!(center, [0.0, 0.0]);
    let step = map_radial_point(1.0 / 64.0, 0.0);
    assert!(
        step[0] > 0.16 && step[0] < 0.21,
        "center spacing should be ~0.18m, got {}",
        step[0]
    );
    let edge = map_radial_point(1.0, 0.0);
    assert!((edge[0] - 300.0).abs() < 1e-3);
    let corner = map_radial_point(1.0, 1.0);
    let r_corner = (corner[0] * corner[0] + corner[1] * corner[1]).sqrt();
    assert!((r_corner - 300.0).abs() < 1e-3);
}

#[test]
fn water_renderer_registers_valid_shader_selections_and_deadline() {
    #[derive(Clone, Copy, Default, PartialEq, Data)]
    struct Active(bool);
    components! { resources: [Active], }

    struct CheckGame;
    impl Game for CheckGame {
        type Args = ();
        fn registration() -> Registration {
            Registration::new()
                .list(list())
                .list(exact_game_render_core::list())
                .list(exact_game_3d::list())
                .list(exact_game_post::tone_map_list())
                .list(water_list())
        }
        fn setup(w: &mut World, _: &()) {
            w.insert_resource(Active(true));
        }
        fn tick(_: &mut World, _: &Input, _: &()) {}
        fn present(w: &Read, p: &mut Present, _: &Settings) {
            p.global(|out| {
                out.instance("sun")
                    .look(Sun::new(Vec3::new(-0.4, -0.8, -0.4), 60_000.0))
                    .look(Environment::day());
                if out.resource::<Active>(w).0 {
                    out.instance("ocean").look(WaterSurface::harbor_swell());
                }
            });
        }
        fn view(_: &Read, v: &mut ViewTick) {
            v.camera(Camera::new(
                Pose {
                    translation: Vec3::new(0.0, 3.0, 8.0),
                    rotation: Quat::from_axis_angle(Vec3::X, -0.35),
                    ..Pose::IDENTITY
                },
                Lens::perspective(0.85, 0.1),
            ));
        }
    }

    let mut sim = Sim::new::<CheckGame>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 64.0,
            height: 64.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.record_selections().unwrap();
    let mut solids = Solids::new();
    solids.shape(Shape::plane(1.0, 1.0));
    renderer.add(solids);
    renderer.add(WaterRenderer::new());
    renderer.add(Post::new().lit());
    renderer.light(ViewId(0));

    let shaders = renderer.shaders();
    let water_shader = shaders.iter().find(|s| s.name == "water").unwrap();
    // Validate the full assembled WGSL shader text (with patched ExactGlobals.time) via naga.
    let module = naga::front::wgsl::parse_str(&water_shader.text).unwrap_or_else(|err| {
        panic!(
            "water WGSL parse diagnostic: {}",
            err.emit_to_string(&water_shader.text)
        )
    });
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("water WGSL validation");
    let selections = renderer.selections();
    assert!(selections.iter().all(Option::is_some));

    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let _ = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    assert!(
        renderer.wants_frame(&sim, &view),
        "active water surface must request continuous frames via Tick(u64::MAX) deadline"
    );

    sim.edit(|w| w.insert_resource(Active(false)));
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let _ = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    assert!(
        !renderer.wants_frame(&sim, &view),
        "removing WaterSurface must release deadline"
    );
}

/// Depth-reading post effect used to assert `WaterRenderer` writes `"post.depth"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct DepthProbe;

impl Effect for DepthProbe {
    const NAME: &'static str = "depth-probe";
    const DEPTH: bool = true;
    const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let v = clamp(depth.x * 100.0, 0.0, 1.0);
    return vec4f(v, v, v, 1.0);
}"#;
    const FIELDS: &'static [SnippetField] = &[];
    fn parameters(&self, _: &mut Parameters) {}
}

#[derive(Clone, Copy, Default, PartialEq, Data)]
struct SceneArgs {
    with_water: bool,
    depth_probe: bool,
}
components! {
    looks: [DepthProbe],
    resources: [SceneArgs],
}

struct HarborTestScene;

impl Game for HarborTestScene {
    type Args = SceneArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_render_core::list())
            .list(exact_game_3d::list())
            .list(exact_game_post::list())
            .list(exact_game_post::bloom_list())
            .list(grade_list())
            .list(tone_map_list())
            .list(water_list())
    }

    fn setup(w: &mut World, args: &SceneArgs) {
        w.insert_resource(*args);
    }

    fn tick(_: &mut World, _: &Input, _: &SceneArgs) {}

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let args = *out.resource::<SceneArgs>(w);
            out.instance("sun")
                .look(Sun::new(Vec3::new(-0.42, -0.46, 0.78), 60_000.0).shadows(true))
                .look(Fill::new(Vec3::new(0.4, -0.7, -0.3), 8_000.0))
                .look(Environment::day());

            // Left shallow sandy shoal at y = -0.35 m.
            out.instance("shoal")
                .look(exact_game_render_core::Place(Pose {
                    translation: Vec3::new(-4.5, -0.85, 0.0),
                    ..Pose::IDENTITY
                }))
                .look(Solid::new(
                    exact_game_3d::ShapeId(0),
                    exact_game_3d::MaterialId(0),
                ));

            // Very shallow sand shelf at y = -0.05 m (triggers bright shoreline foam).
            out.instance("beach")
                .look(exact_game_render_core::Place(Pose {
                    translation: Vec3::new(-4.5, -0.55, 2.2),
                    ..Pose::IDENTITY
                }))
                .look(Solid::new(
                    exact_game_3d::ShapeId(2),
                    exact_game_3d::MaterialId(0),
                ));

            // Right deep trench at y = -7.0 m.
            out.instance("trench")
                .look(exact_game_render_core::Place(Pose {
                    translation: Vec3::new(4.5, -7.5, 0.0),
                    ..Pose::IDENTITY
                }))
                .look(Solid::new(
                    exact_game_3d::ShapeId(0),
                    exact_game_3d::MaterialId(1),
                ));

            // Pier piling piercing the water surface at center-foreground.
            out.instance("piling")
                .look(exact_game_render_core::Place(Pose {
                    translation: Vec3::new(0.0, 0.1, 2.0),
                    ..Pose::IDENTITY
                }))
                .look(Solid::new(
                    exact_game_3d::ShapeId(1),
                    exact_game_3d::MaterialId(2),
                ));

            if args.with_water {
                let water = WaterSurface {
                    sea_state: 0.12,
                    foam_depth: 0.75,
                    ..WaterSurface::harbor_swell()
                };
                out.instance("water").look(water);
            }
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let args = *w.resource::<SceneArgs>();
        v.camera(Camera::new(
            Pose {
                translation: Vec3::new(0.0, 3.2, 8.5),
                rotation: Quat::from_axis_angle(Vec3::X, -0.34),
                ..Pose::IDENTITY
            },
            Lens::perspective(0.85, 0.1),
        ));
        if args.depth_probe {
            v.post(DepthProbe);
        } else {
            v.post(Bloom::default());
            v.post(Grade {
                exposure: -13.0,
                ..Grade::default()
            });
            v.post(ToneMap {
                curve: ToneCurve::Filmic,
            });
        }
    }
}

fn draw_gpu(gpu: &mut WgpuDevice, frames: &[Frame]) -> Vec<Vec<u8>> {
    let mut read = Vec::new();
    for (n, frame) in frames.iter().enumerate() {
        gpu.submit(SubmissionId(n as u64 + 1), frame);
        let watchdog = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut got = Vec::new();
        let wanted = frame
            .commands
            .iter()
            .filter(|c| matches!(c, Command::ReadTexture { .. }))
            .count();
        while got.len() < wanted {
            for reply in gpu.poll() {
                match reply.body {
                    ReplyBody::Readback { id, bytes, .. } => got.push((id, bytes)),
                    ReplyBody::Fault { reason, .. } => panic!("GPU fault: {reason}"),
                    ReplyBody::Refused(r) => panic!("GPU refused: {r:?}"),
                    _ => {}
                }
            }
            assert!(std::time::Instant::now() < watchdog, "GPU watchdog");
            std::thread::yield_now();
        }
        got.sort_by_key(|(id, _)| *id);
        read.extend(got.into_iter().map(|(_, bytes)| bytes));
    }
    read
}

fn render_harbor(args: SceneArgs, msaa: bool) -> Option<Vec<[u8; 4]>> {
    let mut gpu = pollster::block_on(WgpuDevice::new(Capabilities::default())).ok()?;
    let mut sim = Sim::new::<HarborTestScene>(args, 1, Identity::default()).unwrap();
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
    if msaa {
        renderer.msaa(SampleCount::Four);
    }
    let mut solids = Solids::new();
    solids.shadows(Shadows::new().cascades(2).size(256).distance(24.0));
    solids.shape(Shape::cuboid(Vec3::new(4.2, 0.5, 4.5)));
    solids.shape(Shape::cuboid(Vec3::new(0.45, 1.3, 0.45)));
    solids.shape(Shape::cuboid(Vec3::new(2.2, 0.5, 1.4)));
    solids.material(Material::new([0.78, 0.66, 0.44]).roughness(0.85));
    solids.material(Material::new([0.12, 0.16, 0.22]).roughness(0.9));
    solids.material(Material::new([0.45, 0.28, 0.16]).roughness(0.8));
    renderer.add(solids);
    renderer.add(WaterRenderer::new());
    renderer.add(
        Post::new()
            .lit()
            .effect::<Bloom>()
            .effect::<Grade>()
            .effect::<DepthProbe>(),
    );
    renderer.light(ViewId(0));
    renderer.advance(&mut sim, &mut [&mut view], 12, &Settings::default());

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
    let mut frame = renderer.frame(&sim, &view, 0.5, PresentTarget::SharedTexture(tex));
    frame.commands.insert(
        frame.commands.len() - 1,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    );
    let raw = draw_gpu(&mut gpu, &[init, frame]).pop().unwrap();
    Some(
        raw.chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect(),
    )
}

fn avg_region(
    pixels: &[[u8; 4]],
    x_range: std::ops::Range<u32>,
    y_range: std::ops::Range<u32>,
) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    let mut count = 0.0f32;
    for y in y_range {
        for x in x_range.clone() {
            let p = pixels[(y * SIZE[0] + x) as usize];
            sum[0] += p[0] as f32;
            sum[1] += p[1] as f32;
            sum[2] += p[2] as f32;
            count += 1.0;
        }
    }
    [sum[0] / count, sum[1] / count, sum[2] / count]
}

#[test]
fn headless_gpu_water_renders_depth_absorption_foam_and_writes_post_depth() {
    let Some(lit_pixels) = render_harbor(
        SceneArgs {
            with_water: true,
            depth_probe: false,
        },
        true,
    ) else {
        eprintln!("not run: no GPU adapter");
        return;
    };

    // Sample shallow turquoise shoal (left lower-mid), deep cobalt trench (right lower-mid),
    // and bright shallow beach foam shelf (left lower-front).
    let shallow = avg_region(&lit_pixels, 20..42, 48..62);
    let deep = avg_region(&lit_pixels, 88..110, 48..62);
    let foam_edge = avg_region(&lit_pixels, 22..40, 74..86);

    // Shallow shoal must be visibly brighter and greener/turquoise than deep navy trench.
    let shallow_luma = shallow[0] + shallow[1] + shallow[2];
    let deep_luma = deep[0] + deep[1] + deep[2];
    assert!(
        shallow[1] > deep[1] + 15.0 && shallow_luma > deep_luma + 30.0,
        "expected shallow turquoise ({shallow:?}) to differ cleanly from deep cobalt ({deep:?})"
    );
    assert!(
        deep[2] > deep[0],
        "expected deep ocean to retain cobalt blue dominance over red: {deep:?}"
    );

    // Shoreline foam over shallow ledge must brighten significantly across all channels.
    let foam_luma = foam_edge[0] + foam_edge[1] + foam_edge[2];
    assert!(
        foam_luma > deep_luma + 80.0 && foam_edge[0] > deep[0] + 25.0,
        "expected shoreline foam brightening at shallow edge ({foam_edge:?}) vs deep ({deep:?})"
    );

    // Verify WaterRenderer writes updated depth into `"post.depth"` over open ocean where no solid floor exists.
    let depth_no_water = render_harbor(
        SceneArgs {
            with_water: false,
            depth_probe: true,
        },
        false,
    )
    .unwrap();
    let depth_with_water = render_harbor(
        SceneArgs {
            with_water: true,
            depth_probe: true,
        },
        false,
    )
    .unwrap();

    // Horizon-below open ocean strip (y in 26..36, x in 50..78): no opaque floor mesh exists here.
    let open_without = avg_region(&depth_no_water, 50..78, 26..36);
    let open_with = avg_region(&depth_with_water, 50..78, 26..36);
    assert!(
        open_without[0] < 1.0,
        "expected empty opaque depth over open ocean without water, got {open_without:?}"
    );
    assert!(
        open_with[0] > 10.0,
        "expected WaterRenderer to write water surface depth into post.depth, got {open_with:?}"
    );
}
