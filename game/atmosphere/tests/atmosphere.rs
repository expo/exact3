#![cfg(not(target_arch = "wasm32"))]

use exact_game_3d::{Environment, Material, MaterialId, Shape, ShapeId, Solid, Solids, Sun};
use exact_game_atmosphere::{
    agx_list, atmosphere_fog_list, list as atmosphere_list, radiance_cascades_list, AgxToneMap,
    AtmosphericFog, RadianceCascades,
};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_derive::Data;
use exact_game_post::{
    bloom_list, Bloom, Effect, ParameterKind, Parameters, Post, SnippetField, ViewPost,
};
use exact_game_render_core::{Place, Renderer, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, SampleCount,
    Size as Extent, SubmissionId, SurfaceId, TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;

fn submit(device: &mut WgpuDevice, frame: &Frame) -> Result<Option<Vec<u8>>, String> {
    let reads = frame
        .commands
        .iter()
        .any(|command| matches!(command, Command::ReadTexture { .. }));
    device.submit(SubmissionId(1), frame);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut committed = false;
    loop {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => return Ok(Some(bytes)),
                ReplyBody::Refused(refusal) => {
                    return Err(format!(
                        "command {}: {}",
                        refusal.command_index, refusal.reason
                    ));
                }
                ReplyBody::Fault { reason, .. } => return Err(reason),
                ReplyBody::Committed => committed = true,
                _ => {}
            }
        }
        if committed && !reads && !device.pending() {
            return Ok(None);
        }
        if std::time::Instant::now() > deadline {
            return Err("GPU watchdog expired".into());
        }
        std::thread::yield_now();
    }
}

fn open_device(test: &str, size: [u32; 2]) -> Option<WgpuDevice> {
    let mut device = match pollster::block_on(WgpuDevice::new(Capabilities::default())) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("NOT RUN: {test}: this machine has no usable adapter: {error}");
            return None;
        }
    };
    let extent = Extent {
        width: size[0],
        height: size[1],
    };
    device
        .attach(SurfaceId(0), Handle::new(0, 1), extent)
        .unwrap();
    let frame = Frame {
        commands: vec![Command::CreateTexture(
            Handle::new(0, 1),
            TextureDesc {
                size: extent,
                format: TARGET_FORMAT,
                usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        )],
        bytes: Vec::new(),
    };
    submit(&mut device, &frame).unwrap();
    Some(device)
}

fn read_frame(device: &mut WgpuDevice, mut frame: Frame) -> Vec<[u8; 4]> {
    frame.commands.insert(
        frame.commands.len() - 1,
        Command::ReadTexture {
            texture: Handle::new(0, 1),
            into: 1,
        },
    );
    submit(device, &frame)
        .unwrap()
        .unwrap()
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect()
}

fn target() -> PresentTarget {
    PresentTarget::Surface {
        surface: SurfaceId(0),
        texture: Handle::new(0, 1),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SceneKind {
    FullShowcase,
    SkyOnly(u8),
    SunShafts { shaft_intensity: f32, behind: bool },
    BounceRoom { gi_intensity: f32, occluder: bool },
    Lantern25k,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct TestConfig {
    kind: u8,
    flag: bool,
    value: f32,
}

impl TestConfig {
    fn from_kind(k: SceneKind) -> Self {
        match k {
            SceneKind::FullShowcase => Self {
                kind: 0,
                flag: false,
                value: 1.0,
            },
            SceneKind::SkyOnly(mode) => Self {
                kind: 1,
                flag: false,
                value: f32::from(mode),
            },
            SceneKind::SunShafts {
                shaft_intensity,
                behind,
            } => Self {
                kind: 2,
                flag: behind,
                value: shaft_intensity,
            },
            SceneKind::BounceRoom {
                gi_intensity,
                occluder,
            } => Self {
                kind: 3,
                flag: occluder,
                value: gi_intensity,
            },
            SceneKind::Lantern25k => Self {
                kind: 4,
                flag: false,
                value: 1.0,
            },
        }
    }
}

components! { resources: [TestConfig], }

struct TestGame;

impl Game for TestGame {
    type Args = TestConfig;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_3d::list())
            .list(atmosphere_list())
            .list(bloom_list())
    }

    fn setup(w: &mut World, cfg: &TestConfig) {
        w.insert_resource(*cfg);
    }

    fn tick(_: &mut World, _: &Input, _: &TestConfig) {}

    fn present(w: &Read, out: &mut Present, _: &Settings) {
        let cfg = *w.resource::<TestConfig>();
        out.global(|g| {
            let black_env = Environment {
                zenith: [0.0; 3],
                horizon: [0.0; 3],
                ground: [0.0; 3],
                sun_disc: 0.0,
                ambient: 0.0,
                fog: exact_game_3d::Fog::default(),
            };
            let sun = match cfg.kind {
                0 => Sun::new(Vec3::new(0.4, -0.25, 0.88), 3.0).colour([1.0, 0.72, 0.35]),
                _ => Sun::new(Vec3::new(0.0, -1.0, -0.3), 0.0),
            };
            g.instance("sun").look(sun);
            g.instance("sky").look(black_env);

            // Shapes: 0 = floor plane, 1 = wall/pillar cuboid, 2 = emitter box, 3 = occluder
            // Materials: 0 = neutral stone, 1 = dark shadow ground, 2 = red emitter, 3 = cyan emitter, 4 = 25k amber lantern, 5 = dark occluder
            match cfg.kind {
                0 => {
                    g.instance("floor")
                        .look(Place(Pose {
                            translation: Vec3::new(0.0, -1.0, -2.0),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(0), MaterialId(0)));
                    g.instance("pillar_l")
                        .look(Place(Pose {
                            translation: Vec3::new(-1.3, 0.4, -3.5),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(1), MaterialId(0)));
                    g.instance("lantern")
                        .look(Place(Pose {
                            translation: Vec3::new(0.8, 0.0, -2.8),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(2), MaterialId(2)));
                }
                1 => {}
                2 => {
                    // Ground slab spanning lower screen
                    g.instance("ground")
                        .look(Place(Pose {
                            translation: Vec3::new(0.0, -0.8, 0.0),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(0), MaterialId(1)));
                    // Wide right-side opaque wall blocking screen rays from right ground toward sun at (0, 0.30, -0.95)
                    g.instance("blocker")
                        .look(Place(Pose {
                            translation: Vec3::new(1.8, 1.4, -1.0),
                            scale: Vec3::new(4.2, 1.0, 1.0),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(3), MaterialId(5)));
                }
                3 => {
                    // Back neutral wall at z = -0.5 facing +Z
                    g.instance("wall")
                        .look(Place(Pose {
                            translation: Vec3::new(0.0, 0.0, -0.5),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(1), MaterialId(0)));
                    // Left red emitter protruding in front of wall
                    g.instance("emit_r")
                        .look(Place(Pose {
                            translation: Vec3::new(-1.6, 0.0, 0.15),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(2), MaterialId(2)));
                    // Right cyan emitter protruding in front of wall
                    g.instance("emit_c")
                        .look(Place(Pose {
                            translation: Vec3::new(1.6, 0.0, 0.15),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(2), MaterialId(3)));
                    if cfg.flag {
                        // Opaque dark blocker wall between red emitter (-1.6) and center-left wall (-0.4)
                        g.instance("occluder")
                            .look(Place(Pose {
                                translation: Vec3::new(-0.95, 0.0, 0.35),
                                ..Pose::IDENTITY
                            }))
                            .look(Solid::new(ShapeId(3), MaterialId(5)));
                    }
                }
                4 => {
                    // Shadowed neutral wall + 25,000 cd/m² amber lantern
                    g.instance("wall")
                        .look(Place(Pose {
                            translation: Vec3::new(0.0, 0.0, -0.5),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(1), MaterialId(0)));
                    g.instance("lantern25k")
                        .look(Place(Pose {
                            translation: Vec3::new(-1.4, 0.0, 0.15),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(2), MaterialId(4)));
                }
                _ => {}
            }
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let cfg = *w.resource::<TestConfig>();
        let lens = Lens::perspective(0.9, 0.1);
        match cfg.kind {
            0 => {
                v.camera(Camera::new(
                    Pose {
                        translation: Vec3::new(0.0, 0.8, 4.0),
                        ..Pose::IDENTITY
                    },
                    lens,
                ));
                v.post(AtmosphericFog::golden_dusk());
                v.post(RadianceCascades::vivid());
                v.post(Bloom::default());
                v.post(AgxToneMap::golden_hour());
            }
            1 => {
                v.camera(Camera::new(Pose::IDENTITY, lens));
                let mode = cfg.value as u8;
                let fog = match mode {
                    0 => AtmosphericFog::golden_dusk().with_sun_dir([0.0, 0.22, -0.97]),
                    1 => AtmosphericFog::starry_night(),
                    2 => AtmosphericFog::from_sun_elevation(-0.25, 0.0),
                    4 => AtmosphericFog::golden_dusk()
                        .with_sun_dir([0.0, 0.22, -0.97])
                        .with_clouds(0.52, 1.2, 0.0),
                    _ => AtmosphericFog::from_sun_elevation(0.70, 0.0),
                };
                v.post(fog);
                v.post(AgxToneMap::default());
            }
            2 => {
                v.camera(Camera::new(
                    Pose {
                        translation: Vec3::new(0.0, 1.0, 4.5),
                        ..Pose::IDENTITY
                    },
                    lens,
                ));
                let dir = if cfg.flag {
                    [0.0, 0.30, 0.95]
                } else {
                    [0.0, 0.30, -0.95]
                };
                let fog = AtmosphericFog::golden_dusk()
                    .with_sun_dir(dir)
                    .with_sun_intensity(3.0)
                    .with_shafts(cfg.value, 0.94);
                v.post(fog);
                v.post(AgxToneMap::default());
            }
            3 => {
                v.camera(Camera::new(
                    Pose {
                        translation: Vec3::new(0.0, 0.0, 4.8),
                        ..Pose::IDENTITY
                    },
                    lens,
                ));
                v.post(RadianceCascades {
                    intensity: cfg.value,
                    ..RadianceCascades::vivid()
                });
                v.post(AgxToneMap::default());
            }
            4 => {
                v.camera(Camera::new(
                    Pose {
                        translation: Vec3::new(0.0, 0.0, 4.8),
                        ..Pose::IDENTITY
                    },
                    lens,
                ));
                v.post(RadianceCascades::vivid());
                v.post(AgxToneMap {
                    exposure: -10.5,
                    ..AgxToneMap::default()
                });
            }
            _ => {}
        }
    }
}

fn build_solids() -> Solids {
    let mut solids = Solids::new();
    build_into(&mut solids);
    solids
}

/// The same solids, leaving the sky open for the fog to paint.
fn build_solids_open_sky() -> Solids {
    let mut solids = Solids::new();
    solids.leave_sky();
    build_into(&mut solids);
    solids
}

fn build_into(solids: &mut Solids) {
    // 0: floor plane
    solids.shape(Shape::plane(8.0, 8.0));
    // 1: neutral back wall
    solids.shape(Shape::cuboid(Vec3::new(4.0, 2.5, 0.25)));
    // 2: emitter box
    solids.shape(Shape::cuboid(Vec3::new(0.45, 1.2, 0.45)));
    // 3: blocker wall / pillar
    solids.shape(Shape::cuboid(Vec3::new(0.35, 1.4, 0.65)));

    // 0: neutral stone (slight ambient emission so shadowed surface is valid non-zero grey)
    solids.material(
        Material::new([0.65, 0.65, 0.65])
            .roughness(0.85)
            .emissive([0.04, 0.04, 0.04]),
    );
    // 1: dark shadow ground
    solids.material(
        Material::new([0.2, 0.2, 0.2])
            .roughness(0.9)
            .emissive([0.03, 0.03, 0.03]),
    );
    // 2: bright red emitter
    solids.material(
        Material::new([0.9, 0.05, 0.05])
            .roughness(0.5)
            .emissive([28.0, 0.2, 0.2]),
    );
    // 3: bright cyan emitter
    solids.material(
        Material::new([0.05, 0.85, 0.95])
            .roughness(0.5)
            .emissive([0.2, 24.0, 28.0]),
    );
    // 4: 25,000 cd/m² warm amber lantern
    solids.material(
        Material::new([1.0, 0.6, 0.2])
            .roughness(0.5)
            .emissive([25_000.0, 9_500.0, 1_500.0]),
    );
    // 5: dark opaque occluder
    solids.material(
        Material::new([0.05, 0.05, 0.05])
            .roughness(0.95)
            .emissive([0.01, 0.01, 0.01]),
    );
}

fn render_scene(kind: SceneKind, size: [u32; 2]) -> Option<Vec<[u8; 4]>> {
    let mut device = open_device("atmosphere render", size)?;
    let mut sim =
        Sim::new::<TestGame>(TestConfig::from_kind(kind), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: size[0] as f32,
            height: size[1] as f32,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(build_solids_open_sky());
    renderer.add(
        Post::new()
            .lit()
            .effect::<AtmosphericFog>()
            .effect::<RadianceCascades>()
            .effect::<Bloom>()
            .effect::<AgxToneMap>(),
    );
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let frame = renderer.frame(&sim, &view, 1.0, target());
    Some(read_frame(&mut device, frame))
}

#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct SolidHdr {
    r: f32,
    g: f32,
    b: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct HdrArgs {
    r: f32,
    g: f32,
    b: f32,
}

mod hdr_components {
    use super::*;
    components! { resources: [HdrArgs], looks: [SolidHdr], }
}

impl Effect for SolidHdr {
    const NAME: &'static str = "test-solid-hdr";
    const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
        return vec4f(p[0].x, p[1].x, p[2].x, 1.0);
    }"#;
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "r",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "g",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "b",
            blend: ParameterKind::Blend,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.r);
        out.f32(self.g);
        out.f32(self.b);
    }
}

struct HdrGame;
impl Game for HdrGame {
    type Args = HdrArgs;
    fn registration() -> Registration {
        Registration::new()
            .list(hdr_components::list())
            .list(agx_list())
    }
    fn setup(w: &mut World, args: &HdrArgs) {
        w.insert_resource(*args);
    }
    fn tick(_: &mut World, _: &Input, _: &HdrArgs) {}
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(w: &Read, v: &mut ViewTick) {
        let rgb = *w.resource::<HdrArgs>();
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(2.0)));
        v.post(SolidHdr {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
        });
        v.post(AgxToneMap::default());
    }
}

fn render_agx_patch(rgb: [f32; 3], mutate_double_gamma: bool) -> Option<[u8; 4]> {
    let size = [16, 16];
    let mut device = open_device("agx patch", size)?;
    let mut sim = Sim::new::<HdrGame>(
        HdrArgs {
            r: rgb[0],
            g: rgb[1],
            b: rgb[2],
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 16.0,
            height: 16.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(
        Post::new()
            .lit()
            .effect::<SolidHdr>()
            .effect::<AgxToneMap>(),
    );
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let mut frame = renderer.frame(&sim, &view, 1.0, target());
    if mutate_double_gamma {
        let mut mutated = false;
        for cmd in &mut frame.commands {
            let Command::CreateShaderModule(_, range, _) = cmd else {
                continue;
            };
            let at = range.offset as usize;
            let text = std::str::from_utf8(&frame.bytes[at..at + range.length as usize]).unwrap();
            if let Some(at) = text.find("agx_srgb_to_linear(graded)") {
                // Find the start of the `post_N_agx_srgb_to_linear` call.
                let prefix_start = text[..at].rfind('(').unwrap() + 1;
                let broken = format!(
                    "{}graded{}",
                    &text[..prefix_start],
                    &text[at + "agx_srgb_to_linear(graded)".len()..]
                );
                assert_ne!(text, broken, "shader mutation pattern did not match");
                range.offset = frame.bytes.len() as u32;
                range.length = broken.len() as u32;
                frame.bytes.extend_from_slice(broken.as_bytes());
                mutated = true;
                break;
            }
        }
        assert!(mutated, "did not find AgX shader module to mutate");
    }
    let pixels = read_frame(&mut device, frame);
    Some(pixels[8 * 16 + 8])
}

#[test]
fn registrations_and_presets_are_valid_and_distinct() {
    let _ = agx_list();
    let _ = atmosphere_fog_list();
    let _ = radiance_cascades_list();
    let combined = atmosphere_list();
    assert_eq!(combined.looks.len(), 3);

    for fog in [
        AtmosphericFog::golden_dusk(),
        AtmosphericFog::starry_night(),
        AtmosphericFog::crisp_dawn(),
        AtmosphericFog::harbor_afternoon(),
        AtmosphericFog::storm_overcast(),
        AtmosphericFog::from_sun_elevation(-0.22, 0.4),
        AtmosphericFog::from_sun_elevation(0.16, -0.5),
        AtmosphericFog::from_sun_elevation(0.72, 1.1),
    ] {
        let floats = [
            fog.sun[0],
            fog.sun[1],
            fog.sun[2],
            fog.sun[3],
            fog.sun_colour[0],
            fog.sun_colour[1],
            fog.sun_colour[2],
            fog.sun_colour[3],
            fog.zenith_fog[0],
            fog.zenith_fog[1],
            fog.zenith_fog[2],
            fog.zenith_fog[3],
            fog.horizon_fog[0],
            fog.horizon_fog[1],
            fog.horizon_fog[2],
            fog.horizon_fog[3],
            fog.ground_fog[0],
            fog.ground_fog[1],
            fog.ground_fog[2],
            fog.ground_fog[3],
            fog.shafts[0],
            fog.shafts[1],
            fog.shafts[2],
            fog.shafts[3],
            fog.scatter[0],
            fog.scatter[1],
            fog.scatter[2],
            fog.scatter[3],
            fog.clock[0],
            fog.clock[1],
            fog.clock[2],
            fog.clock[3],
        ];
        assert!(floats.iter().all(|v| v.is_finite()));
        let len =
            (fog.sun[0] * fog.sun[0] + fog.sun[1] * fog.sun[1] + fog.sun[2] * fog.sun[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-3, "sun_dir not normalized: {len}");
    }
}

#[test]
fn clouds_draw_a_layer_of_cells_only_when_asked() {
    let Some(clear) = render_scene(SceneKind::SkyOnly(0), [64, 64]) else {
        return;
    };
    let cloudy = render_scene(SceneKind::SkyOnly(4), [64, 64]).unwrap();
    let luma = |p: [u8; 4]| u32::from(p[0]) * 3 + u32::from(p[1]) * 6 + u32::from(p[2]);
    // The sky well above the horizon, where the layer is not faded into haze.
    let changed = (0..64 * 16)
        .filter(|&i| luma(cloudy[i]).abs_diff(luma(clear[i])) > 60)
        .count();
    assert!(
        changed > 64 * 16 / 8,
        "a cover of 0.52 left the sky almost unchanged ({changed} pixels)"
    );
    // Cells, not a wash: some of the sky stays open between them.
    let open = (0..64 * 16)
        .filter(|&i| luma(cloudy[i]).abs_diff(luma(clear[i])) < 20)
        .count();
    assert!(
        open > 64 * 16 * 3 / 10,
        "the cloud layer covers the sky as a wash: {open} pixels left open"
    );
}

#[test]
fn full_pipeline_renders_normal_odd_and_tiny_viewports_without_errors() {
    for size in [[96, 96], [65, 49], [8, 8], [1, 1]] {
        let Some(pixels) = render_scene(SceneKind::FullShowcase, size) else {
            return;
        };
        assert_eq!(pixels.len(), (size[0] * size[1]) as usize);
        assert!(pixels.iter().all(|p| p[3] == 255));
        if size == [96, 96] {
            let sky_top = pixels[4 * 96 + 48];
            let horizon = pixels[46 * 96 + 48];
            assert_ne!(sky_top, horizon, "sky gradient missing");
        }
    }
}

#[test]
fn atmospheric_fog_paints_sky_stars_and_volumetric_sun_shafts() {
    let Some(dusk) = render_scene(SceneKind::SkyOnly(0), [64, 64]) else {
        return;
    };
    let night = render_scene(SceneKind::SkyOnly(1), [64, 64]).unwrap();
    let elev_night = render_scene(SceneKind::SkyOnly(2), [64, 64]).unwrap();
    let elev_day = render_scene(SceneKind::SkyOnly(3), [64, 64]).unwrap();

    let dusk_zenith = dusk[2 * 64 + 8];
    let dusk_horizon = dusk[30 * 64 + 8];
    assert!(
        dusk_horizon[0] > dusk_zenith[0] + 20,
        "dusk horizon should be warmer/brighter than zenith: zenith={dusk_zenith:?}, horizon={dusk_horizon:?}"
    );

    let night_avg: u32 = night
        .iter()
        .take(64 * 24)
        .map(|p| u32::from(p[2]))
        .sum::<u32>()
        / (64 * 24);
    let star_pixels = night
        .iter()
        .take(64 * 28)
        .filter(|p| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) > night_avg * 3 + 45)
        .count();
    assert!(
        star_pixels >= 1,
        "starry night failed to render visible star specks (avg_b={night_avg})"
    );
    assert!(
        elev_day[8 * 64 + 32][2] > elev_night[8 * 64 + 32][2] + 40,
        "from_sun_elevation did not transition day vs night"
    );

    // Volumetric sun shafts: unoccluded left ground vs occluded right ground behind wall.
    let shafts_on = render_scene(
        SceneKind::SunShafts {
            shaft_intensity: 2.2,
            behind: false,
        },
        [96, 96],
    )
    .unwrap();
    let shafts_off = render_scene(
        SceneKind::SunShafts {
            shaft_intensity: 0.0,
            behind: false,
        },
        [96, 96],
    )
    .unwrap();
    let shafts_behind = render_scene(
        SceneKind::SunShafts {
            shaft_intensity: 2.2,
            behind: true,
        },
        [96, 96],
    )
    .unwrap();

    // Sample lower ground row y=76 at left (x=22, unoccluded path to sun) and right (x=72, occluded by wall)
    let luma = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    let open_on = shafts_on[76 * 96 + 22];
    let blocked_on = shafts_on[76 * 96 + 72];
    let open_off = shafts_off[76 * 96 + 22];
    let open_behind = shafts_behind[76 * 96 + 22];
    let blocked_behind = shafts_behind[76 * 96 + 72];

    assert!(
        luma(open_on) > luma(blocked_on) + 25,
        "sun shafts did not brighten unoccluded ground vs shadowed ground: open={open_on:?}, blocked={blocked_on:?}"
    );
    assert!(
        luma(open_on) > luma(open_off) + 25,
        "seeded shaft_intensity=0 must remove sun shaft brightening: on={open_on:?}, off={open_off:?}"
    );
    assert!(
        luma(open_behind).abs_diff(luma(blocked_behind)) <= 4,
        "behind-camera sun failed to fade shafts cleanly to zero: open={open_behind:?}, blocked={blocked_behind:?}"
    );
}

#[test]
fn radiance_cascades_transfers_colored_bounce_respects_occluders_and_refuses_zero_intensity() {
    let Some(gi_on) = render_scene(
        SceneKind::BounceRoom {
            gi_intensity: 1.5,
            occluder: false,
        },
        [96, 96],
    ) else {
        return;
    };
    let gi_off = render_scene(
        SceneKind::BounceRoom {
            gi_intensity: 0.0,
            occluder: false,
        },
        [96, 96],
    )
    .unwrap();
    let gi_occluded = render_scene(
        SceneKind::BounceRoom {
            gi_intensity: 1.5,
            occluder: true,
        },
        [96, 96],
    )
    .unwrap();

    // Neutral shadowed back wall samples: left near red emitter (x=34), right near cyan emitter (x=62)
    let left_on = gi_on[48 * 96 + 34];
    let right_on = gi_on[48 * 96 + 62];
    let left_off = gi_off[48 * 96 + 34];
    let right_off = gi_off[48 * 96 + 62];
    let left_occ = gi_occluded[48 * 96 + 42];
    let left_unocc = gi_on[48 * 96 + 42];

    assert!(
        left_on[0] > left_on[2] + 18,
        "red emitter failed to bounce red light onto shadowed wall: {left_on:?}"
    );
    assert!(
        right_on[2] > right_on[0] + 18,
        "cyan emitter failed to bounce cyan light onto shadowed wall: {right_on:?}"
    );
    // W1 Seeded Refusal: turning intensity to 0.0 removes colored bounce.
    assert!(
        left_off[0].abs_diff(left_off[2]) <= 2 && right_off[0].abs_diff(right_off[2]) <= 2,
        "intensity=0 left colored bounce behind: left={left_off:?}, right={right_off:?}"
    );
    // Depth occlusion check: opaque wall between emitter and receiver blocks bounce light.
    assert!(
        left_unocc[0] > left_occ[0] + 8,
        "opaque occluder failed to block red bounce: unoccluded={left_unocc:?}, occluded={left_occ:?}"
    );

    // 25,000 cd/m² lantern with self-attenuation & AgX exposure
    let lantern = render_scene(SceneKind::Lantern25k, [96, 96]).unwrap();
    let wall_near_25k = lantern[48 * 96 + 38];
    assert!(
        wall_near_25k[0] > wall_near_25k[2] + 12,
        "25,000 cd/m2 lantern failed to bounce warm light onto neutral wall: {wall_near_25k:?}"
    );
}

#[test]
fn agx_tone_map_avoids_double_gamma_and_handles_45000_hdr() {
    let Some(mid) = render_agx_patch([0.18, 0.18, 0.18], false) else {
        return;
    };
    let bright = render_agx_patch([45_000.0, 200.0, 200.0], false).unwrap();
    let double_gamma = render_agx_patch([0.18, 0.18, 0.18], true).unwrap();

    // agx_eval_display([0.18; 3]) is ~0.453 -> sRGB byte ~116
    assert!(
        (105..=130).contains(&mid[0]) && mid[0].abs_diff(mid[1]) <= 2,
        "midgrey AgX pixel looks wrong or double-gamma encoded: {mid:?}"
    );
    assert!(
        double_gamma[0] >= mid[0] + 45,
        "seeded missing agx_srgb_to_linear must wash out midgrey: clean={mid:?}, seeded={double_gamma:?}"
    );
    assert!(
        bright[0] >= 245 && bright[1] >= 180 && bright[2] >= 180 && bright[0] >= bright[1],
        "45,000 cd/m2 HDR primary failed smooth AgX highlight roll-off: {bright:?}"
    );
}

#[test]
fn radiance_cascades_binds_zero_samplers_and_uses_half_res_targets() {
    mod rc_only {
        use super::*;
        #[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
        pub struct Marker;
        components! { resources: [Marker], }
        pub struct RcOnlyGame;
        impl Game for RcOnlyGame {
            type Args = Marker;
            fn registration() -> Registration {
                Registration::new()
                    .list(list())
                    .list(exact_game_3d::list())
                    .list(radiance_cascades_list())
            }
            fn setup(w: &mut World, m: &Marker) {
                w.insert_resource(*m);
            }
            fn tick(_: &mut World, _: &Input, _: &Marker) {}
            fn present(_: &Read, _: &mut Present, _: &Settings) {}
            fn view(_: &Read, v: &mut ViewTick) {
                v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(0.9, 0.1)));
                v.post(RadianceCascades::default());
            }
        }
    }

    for (size, expect_half_targets) in [([64u32, 64], true), ([8, 8], false)] {
        let mut sim =
            Sim::new::<rc_only::RcOnlyGame>(Default::default(), 1, Identity::default()).unwrap();
        let mut view = View::new(
            ViewId(0),
            Size {
                width: size[0] as f32,
                height: size[1] as f32,
            },
            1.0,
        )
        .lit();
        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        renderer.add(build_solids());
        renderer.add(Post::new().lit().effect::<RadianceCascades>());
        renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
        let frame = renderer.frame(&sim, &view, 1.0, target());

        let samplers = frame
            .commands
            .iter()
            .filter(|c| matches!(c, Command::CreateSampler(..)))
            .count();
        assert_eq!(
            samplers, 0,
            "RadianceCascades must never bind Filter::Linear alongside Depth32Float"
        );

        let half_targets = frame
            .commands
            .iter()
            .filter(|c| match c {
                Command::CreateTexture(_, d) => {
                    d.format == exact_gpu_device::Format::Rgba16Float
                        && d.size.width == size[0] >> 1
                        && d.size.height == size[1] >> 1
                }
                _ => false,
            })
            .count();
        assert_eq!(
            half_targets,
            if expect_half_targets { 2 } else { 0 },
            "unexpected half-res target count for {size:?}: {half_targets}"
        );
    }
}

#[test]
fn individual_fog_registration_renders_and_blends_smoothly() {
    mod fog_only {
        use super::*;
        #[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
        pub struct FogDensity(pub f32);
        components! { resources: [FogDensity], }
        pub struct FogOnlyGame;
        impl Game for FogOnlyGame {
            type Args = FogDensity;
            fn registration() -> Registration {
                Registration::new()
                    .list(list())
                    .list(exact_game_3d::list())
                    .list(atmosphere_fog_list())
            }
            fn setup(w: &mut World, d: &FogDensity) {
                w.insert_resource(*d);
            }
            fn tick(_: &mut World, _: &Input, _: &FogDensity) {}
            fn present(w: &Read, out: &mut Present, _: &Settings) {
                let _ = w.resource::<FogDensity>();
                out.global(|g| {
                    g.instance("sun")
                        .look(Sun::new(Vec3::new(0.0, -1.0, -0.3), 0.0));
                    g.instance("sky").look(Environment {
                        zenith: [0.0; 3],
                        horizon: [0.0; 3],
                        ground: [0.0; 3],
                        sun_disc: 0.0,
                        ambient: 0.0,
                        fog: exact_game_3d::Fog::default(),
                    });
                    g.instance("far_wall")
                        .look(Place(Pose {
                            translation: Vec3::new(0.0, 0.0, -35.0),
                            scale: Vec3::new(4.0, 4.0, 1.0),
                            ..Pose::IDENTITY
                        }))
                        .look(Solid::new(ShapeId(1), MaterialId(5)));
                });
            }
            fn view(w: &Read, v: &mut ViewTick) {
                let d = w.resource::<FogDensity>().0;
                v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(0.9, 0.1)));
                v.post(
                    AtmosphericFog::golden_dusk()
                        .with_fog(d, 0.0, 0.02)
                        .with_shafts(0.0, 0.93),
                );
            }
        }
    }

    let Some(mut device) = open_device("fog only", [48, 48]) else {
        return;
    };
    let mut sim =
        Sim::new::<fog_only::FogOnlyGame>(fog_only::FogDensity(0.0), 1, Identity::default())
            .unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 48.0,
            height: 48.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(build_solids_open_sky());
    renderer.add(Post::new().lit().effect::<AtmosphericFog>());
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let clear = read_frame(&mut device, renderer.frame(&sim, &view, 1.0, target()))[24 * 48 + 24];

    sim.edit(|w| w.resource_mut::<fog_only::FogDensity>().0 = 0.025);
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let mid = read_frame(&mut device, renderer.frame(&sim, &view, 0.5, target()))[24 * 48 + 24];
    let foggy = read_frame(&mut device, renderer.frame(&sim, &view, 1.0, target()))[24 * 48 + 24];

    assert!(
        foggy[0] > mid[0] + 15 && mid[0] > clear[0] + 30 && foggy[1] > mid[1] + 10,
        "height fog did not blend smoothly over distance/phase: clear={clear:?}, mid={mid:?}, foggy={foggy:?}"
    );
}

#[test]
fn a_pane_against_the_sky_survives_the_fog_painting_the_sky() {
    mod pane_sky {
        use super::*;
        #[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
        pub struct Pane(pub u32);
        components! { resources: [Pane], }
        pub struct PaneGame;
        impl Game for PaneGame {
            type Args = Pane;
            fn registration() -> Registration {
                Registration::new()
                    .list(list())
                    .list(exact_game_3d::list())
                    .list(atmosphere_fog_list())
            }
            fn setup(w: &mut World, pane: &Pane) {
                w.insert_resource(*pane);
            }
            fn tick(_: &mut World, _: &Input, _: &Pane) {}
            fn present(w: &Read, out: &mut Present, _: &Settings) {
                out.global(|g| {
                    let pane = *g.resource::<Pane>(w);
                    g.instance("sun")
                        .look(Sun::new(Vec3::new(0.0, -0.4, -0.9), 2.0));
                    g.instance("sky").look(Environment {
                        zenith: [0.1, 0.2, 0.4],
                        horizon: [0.5, 0.5, 0.5],
                        ground: [0.1, 0.1, 0.1],
                        sun_disc: 0.0,
                        ambient: 1.0,
                        fog: exact_game_3d::Fog::default(),
                    });
                    if pane.0 > 0 {
                        g.instance("pane")
                            .look(Place(Pose {
                                translation: Vec3::new(0.0, 1.2, -4.0),
                                ..Pose::IDENTITY
                            }))
                            .look(Solid::new(ShapeId(0), MaterialId(pane.0 - 1)));
                    }
                });
            }
            fn view(_: &Read, v: &mut ViewTick) {
                v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(0.9, 0.1)));
                v.post(AtmosphericFog::golden_dusk().with_shafts(0.0, 0.93));
            }
        }
    }

    // Pane 0 is none, 1 is translucent and 2 opaque.
    let render = |pane: u32| {
        let mut device = open_device("pane against the sky", [48, 48])?;
        let mut sim =
            Sim::new::<pane_sky::PaneGame>(pane_sky::Pane(pane), 1, Identity::default()).unwrap();
        let mut view = View::new(
            ViewId(0),
            Size {
                width: 48.0,
                height: 48.0,
            },
            1.0,
        )
        .lit();
        let mut solids = Solids::new();
        solids.panes();
        solids.leave_sky();
        solids.shape(Shape::cuboid(Vec3::new(1.2, 1.2, 0.02)));
        let mut red = Material::new([0.9, 0.05, 0.02])
            .emissive([3.0, 0.1, 0.05])
            .alpha(exact_game_3d::AlphaMode::Blended);
        let mut opaque = red;
        red.base[3] = 0.6;
        solids.material(red);
        opaque.base[3] = 1.0;
        solids.material(opaque);
        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        renderer.add(solids);
        renderer.add(Post::new().lit().effect::<AtmosphericFog>());
        renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
        Some(read_frame(
            &mut device,
            renderer.frame(&sim, &view, 1.0, target()),
        ))
    };
    let Some(open) = render(0) else {
        return;
    };
    // The pane stands in the upper middle of the view, against the sky.
    let at = 12 * 48 + 24;
    let sky = open[at];
    let redness = |p: [u8; 4]| i32::from(p[0]) - i32::from(p[2]);
    for (pane, kind) in [(1, "translucent"), (2, "opaque")] {
        let seen = render(pane).unwrap()[at];
        assert!(
            redness(seen) > redness(sky) + 40,
            "the {kind} red pane against the sky was painted over: sky {sky:?}, with it {seen:?}"
        );
        assert_eq!(seen[3], 255, "the composited sky is opaque");
    }
}
