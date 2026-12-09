//! Verification for LLP 1228.000: depth-aware multi-step effects, Effect::TIME,
//! opt-in AgX, and opt-in AerialPerspective.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_core::data::fnv1a;
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_mesh::{Mesh, Meshes, Model, ModelId, Part, Vertex};
use exact_game_post::{
    aerial_list, agx_list, bloom_list, post, AerialPerspective, AgX, Bloom, Effect, EffectStep,
    EffectSteps, Grade, ParameterKind, Parameters, Post, PostSeed, SnippetField, ToneCurve,
    ToneMap, ViewPost,
};
use exact_game_render_core::{Blend, Renderer, Shader, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Device, Frame, Handle, PresentTarget, ReplyBody, SampleCount,
    SubmissionId, TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;
use naga::valid::{Capabilities as NagaCaps, ValidationFlags, Validator};

/// Minimal depth-reading multi-step + TIME effect verifying coexistence with Bloom,
/// depth scheduling, `d.single` depth binding, and `exact_globals.time` + `until` liveness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct ProbeDepthTime {
    pub params: [f32; 4],
}

const PROBE_STEPS: EffectSteps = EffectSteps {
    vertex: "probe_vertex",
    single: "probe_single",
    steps: &[
        EffectStep {
            fragment: "probe_half",
            reads: [&["post.depth"], &["post.depth"], &["post.depth"]],
            target: Some(("probe.half", 1)),
            level: 1,
            filtered: false,
            blend: Blend::Opaque,
        },
        EffectStep {
            fragment: "probe_compose",
            reads: [
                &["post.scene", "post.depth", "probe.half"],
                &["post.a", "post.depth", "probe.half"],
                &["post.b", "post.depth", "probe.half"],
            ],
            target: None,
            level: 1,
            filtered: false,
            blend: Blend::Opaque,
        },
    ],
};

const PROBE_WGSL: &str = r#"
@group(2) @binding(2) var probe_half_tex: texture_2d<f32>;

struct ProbeVertex {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) payload: u32,
}

@vertex fn probe_vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) instance: u32) -> ProbeVertex {
    let p = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    var out: ProbeVertex;
    out.position = vec4f(p[i], 1.0, 1.0);
    out.payload = exact_record(instance).payload;
    return out;
}

@fragment fn probe_half(in: ProbeVertex) -> @location(0) vec4f {
    let px = clamp(vec2i(in.position.xy) * 2, vec2i(0), vec2i(textureDimensions(post_depth)) - vec2i(1));
    let d = textureLoad(post_depth, px, 0);
    let t = f32(exact_globals.time.x & 255u) / 255.0;
    return vec4f(d, t, 0.0, 1.0);
}

@fragment fn probe_compose(in: ProbeVertex) -> @location(0) vec4f {
    let px = vec2i(in.position.xy);
    let c = textureLoad(post_colour, px, 0);
    let d = textureLoad(post_depth, px, 0);
    let h = textureLoad(probe_half_tex, clamp(px / 2, vec2i(0), vec2i(textureDimensions(probe_half_tex)) - vec2i(1)), 0);
    let raw = post_payloads[in.payload];
    let lin = select(c.rgb, post_srgb_to_linear(c.rgb), raw.stepped.y != 0u);
    let out_rgb = lin + vec3f(0.01 * (h.x + d * 0.0 + h.y * 0.0));
    return vec4f(select(out_rgb, post_linear_to_srgb(out_rgb), raw.stepped.z != 0u), c.a);
}

@fragment fn probe_single(in: ProbeVertex) -> @location(0) vec4f {
    let px = vec2i(in.position.xy);
    let c = textureLoad(post_colour, px, 0);
    let d = textureLoad(post_depth, px, 0);
    let raw = post_payloads[in.payload];
    let lin = select(c.rgb, post_srgb_to_linear(c.rgb), raw.stepped.y != 0u);
    let out_rgb = lin + vec3f(d * 0.0);
    return vec4f(select(out_rgb, post_linear_to_srgb(out_rgb), raw.stepped.z != 0u), c.a);
}
"#;

impl Effect for ProbeDepthTime {
    const NAME: &'static str = "probe-depth-time";
    const DEPTH: bool = true;
    const GLOBALS: bool = true;
    const TIME: bool = true;
    const STEPS: Option<&'static EffectSteps> = Some(&PROBE_STEPS);
    const WGSL: &'static str = PROBE_WGSL;
    const FIELDS: &'static [SnippetField] = &[SnippetField {
        name: "params",
        blend: ParameterKind::Blend,
    }];
    fn parameters(&self, out: &mut Parameters) {
        out.vec4(self.params);
    }
}

components! { looks: [ProbeDepthTime], }

fn validate_wgsl(name: &str, text: &str) {
    let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|err| {
        panic!(
            "WGSL parse failure for {name}: {}",
            err.emit_to_string(text)
        )
    });
    Validator::new(ValidationFlags::all(), NagaCaps::all())
        .validate(&module)
        .unwrap_or_else(|err| panic!("WGSL validation failure for {name}: {err}"));
}

fn readback_frame(renderer: &mut Renderer, sim: &Sim, view: &View, size: [u32; 2]) -> Frame {
    let mut frame = renderer.frame(
        sim,
        view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(0, 1)),
    );
    frame.commands.insert(
        0,
        Command::CreateTexture(
            Handle::new(0, 1),
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: size[0],
                    height: size[1],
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
    frame.commands.push(Command::ReadTexture {
        texture: Handle::new(0, 1),
        into: 1,
    });
    frame
}

fn submit_readback(device: &mut WgpuDevice, id: u64, frame: &Frame) -> Vec<u8> {
    device.submit(SubmissionId(id), frame);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => return bytes,
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                ReplyBody::Refused(e) => panic!("{e:?}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline, "GPU watchdog");
        std::thread::yield_now();
    }
}

fn try_render_pixels(frame: &Frame) -> Option<Vec<u8>> {
    let Ok(mut device) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        return None;
    };
    Some(submit_readback(&mut device, 1, frame))
}

fn quad_meshes(colour: [u8; 4]) -> Meshes {
    let mut mesh = Meshes::new().linear();
    mesh.model(Model {
        vertices: [(-2.0, -2.0), (2.0, -2.0), (2.0, 2.0), (-2.0, 2.0)]
            .map(|(x, y)| Vertex {
                position: Vec3::new(x, y, 0.0),
                colour,
            })
            .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
        parts: vec![Part {
            indices: 0..6,
            pose: Pose::IDENTITY,
            tint: [255; 4],
        }],
    });
    mesh
}

struct TimeScene<const ACTIVE: bool>;
impl<const ACTIVE: bool> Game for TimeScene<ACTIVE> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_mesh::list())
            .list(exact_game_post::list())
            .list(bloom_list())
            .list(agx_list())
            .list(aerial_list())
            .list(self::list())
    }
    fn setup(w: &mut World, _: &()) {
        w.spawn(Transform(Pose {
            translation: Vec3::new(0.0, 0.0, -2.0),
            ..Pose::IDENTITY
        }));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Transform>(w, |_, _, out| {
            out.look(Mesh {
                model: ModelId(0),
                tint: [255; 4],
            });
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(1.0, 0.1)));
        if ACTIVE {
            v.post(ProbeDepthTime::default());
            v.post(Bloom::default());
            v.post(AgX::default());
        } else {
            v.post(Grade::default());
        }
    }
}

#[test]
fn depth_steps_and_bloom_coexist_with_time_and_validate_in_naga() {
    let mut sim = Sim::new::<TimeScene<true>>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 32.0,
            height: 32.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(quad_meshes([128, 128, 128, 255]));
    renderer.add(post!(
        lit;
        builtins,
        AerialPerspective,
        ProbeDepthTime,
        Bloom,
        AgX
    ));

    // Combined shader (Bloom + ProbeDepthTime + AgX + AerialPerspective + exact_globals.time)
    // must pass strict naga validation without modifying bloom.wgsl.
    for shader in renderer.shaders() {
        validate_wgsl(shader.name, &shader.text);
    }

    renderer.advance(&mut sim, &mut [&mut view], 3, &Settings::default());
    let frame = readback_frame(&mut renderer, &sim, &view, [32, 32]);
    // Active TIME effect keeps requesting frames even after initial uploads flush.
    assert!(renderer.wants_frame(&sim, &view));

    // Tiny 1x1 viewport falls back to `probe_single` with `post.depth` bound cleanly.
    let mut tiny_view = View::new(
        ViewId(1),
        Size {
            width: 1.0,
            height: 1.0,
        },
        1.0,
    )
    .lit();
    renderer.advance(
        &mut sim,
        &mut [&mut view, &mut tiny_view],
        1,
        &Settings::default(),
    );
    let mut tiny = renderer.frame(
        &sim,
        &tiny_view,
        1.0,
        PresentTarget::SharedTexture(Handle::new(1, 1)),
    );
    tiny.commands.insert(
        0,
        Command::CreateTexture(
            Handle::new(1, 1),
            TextureDesc {
                size: exact_gpu_device::Size {
                    width: 1,
                    height: 1,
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
    tiny.commands.push(Command::ReadTexture {
        texture: Handle::new(1, 1),
        into: 2,
    });

    if let Ok(mut device) = pollster::block_on(WgpuDevice::new(Capabilities::default())) {
        let px = submit_readback(&mut device, 1, &frame);
        assert_eq!(px.len(), 32 * 32 * 4);
        let tiny_px = submit_readback(&mut device, 2, &tiny);
        assert_eq!(tiny_px.len(), 4);
    }

    // When no TIME effect is active in a settled view, `wants_frame` is false after initial frame.
    let mut idle_sim = Sim::new::<TimeScene<false>>((), 1, Identity::default()).unwrap();
    let mut idle_view = View::new(
        ViewId(0),
        Size {
            width: 32.0,
            height: 32.0,
        },
        1.0,
    )
    .lit();
    let mut idle_renderer = Renderer::new(Capabilities::default(), 1, 1);
    idle_renderer.add(quad_meshes([128, 128, 128, 255]));
    idle_renderer.add(post!(lit; builtins, ProbeDepthTime));
    idle_renderer.advance(
        &mut idle_sim,
        &mut [&mut idle_view],
        3,
        &Settings::default(),
    );
    let _ = readback_frame(&mut idle_renderer, &idle_sim, &idle_view, [32, 32]);
    assert!(!idle_renderer.wants_frame(&idle_sim, &idle_view));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_dropped_time_deadline_is_refused() {
    let mut sim = Sim::new::<TimeScene<true>>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 32.0,
            height: 32.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(quad_meshes([128, 128, 128, 255]));
    renderer.add(
        Post::builtins()
            .lit()
            .effect::<ProbeDepthTime>()
            .effect::<Bloom>()
            .effect::<AgX>()
            .seeded(PostSeed::TimeDeadlineDropped),
    );
    renderer.advance(&mut sim, &mut [&mut view], 3, &Settings::default());
    let _ = readback_frame(&mut renderer, &sim, &view, [32, 32]);
    assert!(
        !renderer.wants_frame(&sim, &view),
        "W1 seed omitting deadline must drop wants_frame while a TIME effect is active"
    );
}

#[test]
fn agx_is_monotonic_linearizes_eotf_and_desaturates_hdr_gold() {
    let agx = AgX::default();

    // Neutral middle gray (0.18 linear) lands in 0.15..=0.24 linear (no double-gamma washout).
    let mid = agx.map_rgb([0.18, 0.18, 0.18]);
    assert!(
        (0.15..=0.24).contains(&mid[0]),
        "AgX EOTF middle gray out of range: {mid:?}"
    );
    assert!((mid[0] - mid[1]).abs() < 1e-3 && (mid[1] - mid[2]).abs() < 1e-3);

    // Strictly monotonic neutral response across 0.001..=16.0.
    let mut prev = -1.0f32;
    for i in 0..256 {
        let x = 0.001 * (16_000.0f32).powf(i as f32 / 255.0);
        let y = agx.map_rgb([x, x, x])[0];
        assert!(
            y > prev && (0.0..=1.0).contains(&y),
            "AgX non-monotonic at x={x}: {y} <= {prev}"
        );
        prev = y;
    }

    // Intense saturated orange/gold rolls smoothly toward warm white.
    let dim_gold = agx.map_rgb([1.0, 0.4, 0.03]);
    let blazing_gold = agx.map_rgb([30.0, 12.0, 1.0]);
    assert!(
        blazing_gold[2] > dim_gold[2] + 0.5 && blazing_gold[2] > 0.70,
        "AgX should desaturate intense gold highlights toward white: dim={dim_gold:?} blazing={blazing_gold:?}"
    );
    assert!(
        blazing_gold[0] >= blazing_gold[1] && blazing_gold[1] >= blazing_gold[2],
        "AgX should preserve warm highlight hue order: {blazing_gold:?}"
    );

    // P9 invariance: ToneMap stays distinct and byte-identical.
    assert_eq!(ToneCurve::Reinhard.map(1.0), 0.5);
    assert_ne!(fnv1a(ToneMap::WGSL.as_bytes()), fnv1a(AgX::WGSL.as_bytes()));
}

#[test]
fn shader_assemble_with_time_exposes_exact_globals_time() {
    let body = r#"
@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let t = f32(exact_globals.time.x);
    return vec4f(t * 0.0, 0.0, 0.0, 1.0);
}
@fragment fn f() -> @location(0) vec4f { return vec4f(1.0); }
"#;
    let shader = Shader::assemble_with_time("time_test", body);
    validate_wgsl("time_test", &shader.text);
}

struct AerialScene<const MODE: u8>;
impl<const MODE: u8> Game for AerialScene<MODE> {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_mesh::list())
            .list(exact_game_post::list())
            .list(aerial_list())
            .list(agx_list())
    }
    fn setup(w: &mut World, _: &()) {
        // Wide wall 80 m ahead spanning left (sunward) and right (anti-sunward).
        w.spawn(Transform(Pose {
            translation: Vec3::new(0.0, 0.0, -80.0),
            scale: Vec3::new(80.0, 40.0, 1.0),
            ..Pose::IDENTITY
        }));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Transform>(w, |_, _, out| {
            out.look(Mesh {
                model: ModelId(0),
                tint: [255; 4],
            });
        });
    }
    fn view(_: &Read, v: &mut ViewTick) {
        v.camera(Camera::new(Pose::IDENTITY, Lens::perspective(1.1, 0.1)));
        match MODE {
            0 => v.post(Grade::default()),
            1 => v.post(AerialPerspective::default()),
            2 => v.post(AerialPerspective {
                sun_dir_mie_g: [-0.85, 0.25, -0.45, 0.72],
                sun_colour_strength: [2.0, 1.2, 0.3, 0.8],
                haze_colour_density: [0.95, 0.65, 0.30, 0.025],
                shadow_haze_falloff: [0.18, 0.22, 0.30, 0.01],
                height_range: [-10.0, 0.0, 0.95, 1.0],
                shafts: [0.0, 0.85, 0.92, 0.45],
                shaft_samples: 0,
            }),
            _ => {
                // Sun directly behind camera (`sun_clip.w < 0`) with shafts enabled: must stay finite & clean.
                v.post(AerialPerspective {
                    sun_dir_mie_g: [0.0, 0.1, 0.995, 0.72],
                    sun_colour_strength: [3.0, 2.0, 1.0, 0.5],
                    haze_colour_density: [0.4, 0.35, 0.3, 0.0],
                    shadow_haze_falloff: [0.2, 0.25, 0.3, 0.01],
                    height_range: [0.0, 0.0, 0.9, 1.0],
                    shafts: [1.0, 0.9, 0.92, 0.5],
                    shaft_samples: 12,
                });
            }
        }
    }
}

fn render_aerial<const MODE: u8>() -> Option<Vec<u8>> {
    let mut sim = Sim::new::<AerialScene<MODE>>((), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 32.0,
            height: 32.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.add(quad_meshes([40, 40, 40, 255]));
    renderer.add(post!(lit; builtins, AerialPerspective, AgX));
    for shader in renderer.shaders() {
        validate_wgsl(shader.name, &shader.text);
    }
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let frame = readback_frame(&mut renderer, &sim, &view, [32, 32]);
    try_render_pixels(&frame)
}

#[test]
fn aerial_perspective_passthrough_azimuth_and_behind_sun_guard() {
    let Some(plain) = render_aerial::<0>() else {
        let _ = render_aerial::<1>();
        let _ = render_aerial::<2>();
        let _ = render_aerial::<3>();
        return;
    };
    let passthrough = render_aerial::<1>().unwrap();
    assert_eq!(
        plain, passthrough,
        "disabled AerialPerspective must be a bit-preserving pass-through"
    );

    let hazy = render_aerial::<2>().unwrap();
    let px = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
        let i = (y * 32 + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    let sunward = px(&hazy, 3, 16);
    let anti_sun = px(&hazy, 28, 16);
    assert!(
        sunward[0] > anti_sun[0] + 40 && sunward[0] > sunward[2] + 30,
        "sunward haze must be warmer and brighter than anti-sunward haze: sunward={sunward:?} anti_sun={anti_sun:?}"
    );

    let behind = render_aerial::<3>().unwrap();
    assert_eq!(
        plain, behind,
        "behind-camera sun shafts (`sun_clip.w <= 0`) must guard cleanly with zero leakage"
    );
}
