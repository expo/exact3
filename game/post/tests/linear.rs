#![cfg(not(target_arch = "wasm32"))]
//! Effects in linear light, read back from the GPU over a scene of all 256 greys:
//! a parameter change keeps the chain's colour transfers, the targets between
//! effects keep linear values beyond one and below one level, and an effect's own
//! names are namespaced without rewriting members, fields, locals or comments.

use exact_game_2d::{Atlas, Sprite, Sprites};
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::*;
use exact_game_derive::Data;
use exact_game_post::*;
use exact_game_render_core::{Renderer, ShaderSnippet, TARGET_FORMAT};
use exact_gpu_device::{
    Capabilities, Command, Device, Format, Frame, Handle, PresentTarget, ReplyBody, Size as Extent,
    SubmissionId, SurfaceId, TextureDesc, TextureUsage,
};
use exact_gpu_wgpu::WgpuDevice;

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct Chain {
    kind: u32,
    first: f32,
    last: f32,
    curve: u32,
}

/// Multiplies red by `gain` through a local named like a swizzle.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Gain {
    gain: f32,
}

/// Halves red through a helper `curve` and a local `x`.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct CurveA;

/// Adds a quarter to red through its own helper `curve` and local `x`.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct CurveB;

/// Halves the colour through a helper `curve` and a struct field `curve`; a
/// comment names `rgb` after `fn`.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Fielded;

/// Declares a local with its helper's name.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
struct Shadow;

const SIGNATURE: &str =
    "fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f";

impl Effect for Gain {
    const NAME: &'static str = "test-gain";
    const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    var x = colour.x * p[0].x;
    return vec4f(x, colour.yzw);
}"#;
    const FIELDS: &'static [SnippetField] = &[SnippetField {
        name: "gain",
        blend: ParameterKind::Blend,
    }];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.gain);
    }
}

impl Effect for CurveA {
    const NAME: &'static str = "test-curve-a";
    const WGSL: &'static str = r#"fn curve(v: f32) -> f32 { return v * 0.5; }
fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let x = curve(colour.x);
    return vec4f(x, colour.yzw);
}"#;
    const FIELDS: &'static [SnippetField] = &[];
    fn parameters(&self, _: &mut Parameters) {}
}

impl Effect for CurveB {
    const NAME: &'static str = "test-curve-b";
    const WGSL: &'static str = r#"fn curve(v: f32) -> f32 { return v + 0.25; }
fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let x = curve(colour.x);
    return vec4f(x, colour.yzw);
}"#;
    const FIELDS: &'static [SnippetField] = &[];
    fn parameters(&self, _: &mut Parameters) {}
}

impl Effect for Fielded {
    const NAME: &'static str = "test-fielded";
    const WGSL: &'static str = r#"/* A comment is not a declaration: fn rgb() { var x; } */
struct Weights { curve: f32 }
// curve() scales by the weight's field `curve`.
fn curve(v: vec3f, w: Weights) -> vec3f { return v * w.curve; }
fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    return vec4f(curve(colour.rgb, Weights(0.5)), colour.a);
}"#;
    const FIELDS: &'static [SnippetField] = &[];
    fn parameters(&self, _: &mut Parameters) {}
}

impl Effect for Shadow {
    const NAME: &'static str = "test-shadow";
    const WGSL: &'static str = r#"fn curve(v: f32) -> f32 { return v * 0.5; }
fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let curve = 0.5;
    return vec4f(colour.rgb * curve, colour.a);
}"#;
    const FIELDS: &'static [SnippetField] = &[];
    fn parameters(&self, _: &mut Parameters) {}
}

components! { resources: [Chain], looks: [Gain, CurveA, CurveB, Fielded, Shadow], }

struct Greys;

impl Game for Greys {
    type Args = Chain;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_2d::list())
            .list(exact_game_post::list())
            .list(exact_game_post::bloom_list())
            .list(exact_game_post::grade_list())
            .list(exact_game_post::tone_map_list())
            .list(exact_game_render_core::list())
    }

    /// One sprite of each grey, sixteen across, four pixels square, grey 0 at the
    /// top left.
    fn setup(w: &mut World, chain: &Chain) {
        w.insert_resource(*chain);
        for grey in 0..256u32 {
            let (column, row) = ((grey % 16) as f32, (grey / 16) as f32);
            w.spawn(Transform(Pose {
                translation: Vec3::new(-1.0 + (column + 0.5) / 8.0, 1.0 - (row + 0.5) / 8.0, 0.0),
                ..Pose::IDENTITY
            }));
        }
    }

    fn tick(_: &mut World, _: &Input, _: &Chain) {}

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Transform>(w, |_, transform, out| {
            let column = ((transform.0.translation.x + 1.0) * 8.0) as u16;
            let row = ((1.0 - transform.0.translation.y) * 8.0) as u16;
            out.look(Sprite::cell(row * 16 + column, Vec2::splat(0.125)));
        });
    }

    fn view(w: &Read, v: &mut ViewTick) {
        let chain = w.resource::<Chain>();
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(2.0)));
        let exposure = |exposure| Grade {
            exposure,
            ..Grade::default()
        };
        let curve = match chain.curve {
            1 => ToneCurve::Reinhard,
            2 => ToneCurve::Filmic,
            _ => ToneCurve::None,
        };
        match chain.kind {
            1 => v.post(exposure(chain.first)),
            2 => {
                v.post(exposure(chain.first));
                v.post(Grade::default());
                v.post(exposure(chain.last));
            }
            3 => {
                v.post(exposure(chain.first));
                v.post(ToneMap {
                    curve: ToneCurve::Reinhard,
                });
            }
            4 => {
                v.post(Grade::default());
                v.post(Grade::default());
            }
            5 => {
                v.post(Grade::default());
                v.post(Grade::default());
                v.post(Grade::default());
            }
            6 => {
                v.post(exposure(2.0));
                v.post(ToneMap { curve });
            }
            7 => v.post(Gain { gain: 0.5 }),
            8 => {
                v.post(CurveA);
                v.post(CurveB);
            }
            9 => {
                v.post(CurveA);
                v.post(Fielded);
            }
            10 => v.post(Shadow),
            11 | 12 => {
                if chain.kind == 12 {
                    v.post(Grade::default());
                }
                v.post(Bloom {
                    threshold: 0.5,
                    intensity: 0.5,
                    radius: 0.0,
                });
            }
            _ => {}
        }
    }
}

fn decode(byte: u8) -> f64 {
    let x = byte as f64 / 255.0;
    if x > 0.04045 {
        ((x + 0.055) / 1.055).powf(2.4)
    } else {
        x / 12.92
    }
}

fn encode(x: f64) -> u8 {
    let y = if x > 0.0031308 {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    } else {
        x * 12.92
    };
    (y.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A grey, the colour drawn for it and the colour its arithmetic gives.
type Miss = (u8, [u8; 4], [u8; 3]);

/// A grey, its colour through a chain and its colour with no effect.
type Difference = (u8, [u8; 4], [u8; 4]);

/// The pixel at the centre of grey `grey`'s sprite.
fn at(pixels: &[[u8; 4]], grey: u8) -> [u8; 4] {
    let (column, row) = (grey as usize % 16, grey as usize / 16);
    pixels[(row * 4 + 2) * 64 + column * 4 + 2]
}

/// Every grey whose drawn colour is more than one level from `want`'s.
fn misses(pixels: &[[u8; 4]], want: impl Fn(u8) -> [u8; 3]) -> Vec<Miss> {
    (0..=255u8)
        .map(|grey| (grey, at(pixels, grey), want(grey)))
        .filter(|(_, got, want)| (0..3).any(|c| got[c].abs_diff(want[c]) > 1))
        .collect()
}

fn grey(value: u8) -> [u8; 3] {
    [value; 3]
}

fn target() -> PresentTarget {
    PresentTarget::Surface {
        surface: SurfaceId(0),
        texture: Handle::new(0, 1),
    }
}

fn submit(device: &mut WgpuDevice, frame: &Frame) -> Option<Vec<u8>> {
    let reads = frame
        .commands
        .iter()
        .any(|command| matches!(command, Command::ReadTexture { .. }));
    device.submit(SubmissionId(1), frame);
    let watchdog = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut committed = false;
    loop {
        for reply in device.poll() {
            match reply.body {
                ReplyBody::Readback { bytes, .. } => return Some(bytes),
                ReplyBody::Refused(refusal) => {
                    panic!("command {}: {}", refusal.command_index, refusal.reason)
                }
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                ReplyBody::Committed => committed = true,
                _ => {}
            }
        }
        if committed && !reads && !device.pending() {
            return None;
        }
        assert!(std::time::Instant::now() < watchdog, "GPU watchdog expired");
        std::thread::yield_now();
    }
}

fn open_device(test: &str) -> Option<WgpuDevice> {
    let mut device = match pollster::block_on(WgpuDevice::new(Capabilities::default())) {
        Ok(device) => device,
        Err(error) => {
            eprintln!("NOT RUN: {test}: this machine has no usable adapter: {error}");
            return None;
        }
    };
    let size = Extent {
        width: 64,
        height: 64,
    };
    device
        .attach(SurfaceId(0), Handle::new(0, 1), size)
        .unwrap();
    let texture = TextureDesc {
        size,
        format: TARGET_FORMAT,
        usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
        samples: exact_gpu_device::SampleCount::One,
        layers: 0,
    };
    submit(
        &mut device,
        &Frame {
            commands: vec![Command::CreateTexture(Handle::new(0, 1), texture)],
            bytes: Vec::new(),
        },
    );
    Some(device)
}

/// A scene of all greys whose one view declares `chain`, drawn by `post`.
struct Scene {
    sim: Sim,
    view: View,
    renderer: Renderer,
}

impl Scene {
    fn new(chain: Chain, post: Post, size: [f32; 2]) -> Scene {
        let mut sim = Sim::new::<Greys>(chain, 1, Identity::default()).unwrap();
        let mut view = View::new(
            ViewId(0),
            Size {
                width: size[0],
                height: size[1],
            },
            1.0,
        );
        let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
        let greys: Vec<[u8; 4]> = (0..=255u8).map(|g| [g, g, g, 255]).collect();
        renderer.add(Sprites::new(Atlas::flat(4, 16, &greys)));
        renderer.add(post);
        renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
        Scene {
            sim,
            view,
            renderer,
        }
    }

    /// Edits the chain and advances one tick.
    fn change(&mut self, edit: impl FnOnce(&mut Chain)) {
        self.sim.edit(|w| edit(&mut w.resource_mut::<Chain>()));
        self.renderer.advance(
            &mut self.sim,
            &mut [&mut self.view],
            1,
            &Settings::default(),
        );
    }

    fn frame(&mut self, phase: f32) -> Frame {
        self.renderer.frame(&self.sim, &self.view, phase, target())
    }

    fn picture(&mut self, device: &mut WgpuDevice, phase: f32) -> Vec<[u8; 4]> {
        let mut frame = self.frame(phase);
        frame.commands.insert(
            frame.commands.len() - 1,
            Command::ReadTexture {
                texture: Handle::new(0, 1),
                into: 1,
            },
        );
        submit(device, &frame)
            .unwrap()
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect()
    }
}

fn scene(kind: u32, post: Post) -> Scene {
    Scene::new(
        Chain {
            kind,
            ..Chain::default()
        },
        post,
        [64.0, 64.0],
    )
}

/// Exposure 0 to 1 over a single Grade at phases 0, 0.5 and 1: the misses at each.
fn single_grade_misses(post: Post) -> Option<Vec<Vec<Miss>>> {
    let mut device = open_device("a single grade's parameter change")?;
    let mut scene = scene(1, post);
    scene.change(|chain| chain.first = 1.0);
    let misses = [0.0f32, 0.5, 1.0].map(|phase| {
        let pixels = scene.picture(&mut device, phase);
        let scale = 2f64.powf(phase as f64);
        misses(&pixels, |g| grey(encode(decode(g) * scale)))
    });
    Some(misses.into())
}

#[test]
fn a_parameter_change_keeps_the_colour_transfers() {
    let Some(misses) = single_grade_misses(Post::builtins()) else {
        return;
    };
    for (phase, misses) in [0.0, 0.5, 1.0].iter().zip(&misses) {
        assert!(misses.is_empty(), "phase {phase}: {misses:?}");
    }
}

#[test]
fn the_first_and_last_of_three_keep_their_transfers_beside_a_retained_middle() {
    let Some(mut device) = open_device("the ends of a chain of three") else {
        return;
    };
    let mut scene = scene(2, Post::builtins());
    scene.change(|chain| chain.first = 1.0);
    for phase in [0.0f32, 0.5, 1.0] {
        let scale = 2f64.powf(phase as f64);
        let pixels = scene.picture(&mut device, phase);
        let misses = misses(&pixels, |g| grey(encode(decode(g) * scale)));
        assert!(misses.is_empty(), "first, phase {phase}: {misses:?}");
    }
    scene.change(|chain| chain.last = -1.0);
    for phase in [0.0f32, 0.5, 1.0] {
        let scale = 2f64 * 2f64.powf(-phase as f64);
        let pixels = scene.picture(&mut device, phase);
        let misses = misses(&pixels, |g| grey(encode(decode(g) * scale)));
        assert!(misses.is_empty(), "last, phase {phase}: {misses:?}");
    }
}

#[test]
fn a_parameter_change_and_a_structural_change_in_one_tick() {
    let Some(mut device) = open_device("a parameter and a structural change") else {
        return;
    };
    let mut scene = scene(1, Post::builtins());
    scene.change(|chain| {
        chain.kind = 3;
        chain.first = 1.0;
    });
    for phase in [0.0f32, 0.5, 1.0] {
        let scale = 2f64.powf(phase as f64);
        let pixels = scene.picture(&mut device, phase);
        let reinhard = |x: f64| x / (1.0 + x);
        let misses = misses(&pixels, |g| grey(encode(reinhard(decode(g) * scale))));
        assert!(misses.is_empty(), "phase {phase}: {misses:?}");
    }
}

/// Grey `g` through an identity chain of `kind` against the effect-free picture.
fn identity_differences(kind: u32, post: Post) -> Option<Vec<Difference>> {
    let plain = scene(0, Post::builtins()).picture(&mut open_device("identity chains")?, 1.0);
    let mut seen: Vec<u8> = (0..=255).map(|g| at(&plain, g)[0]).collect();
    seen.dedup();
    assert_eq!(seen.len(), 256, "the scene draws every grey once");
    let chained = scene(kind, post).picture(&mut open_device("identity chains")?, 1.0);
    Some(
        (0..=255u8)
            .map(|g| (g, at(&chained, g), at(&plain, g)))
            .filter(|(_, chained, plain)| chained != plain)
            .collect(),
    )
}

#[test]
fn identity_chains_of_two_and_three_return_every_byte() {
    for kind in [4, 5] {
        let Some(differences) = identity_differences(kind, Post::builtins()) else {
            return;
        };
        assert!(differences.is_empty(), "chain {kind}: {differences:?}");
    }
}

/// Exposure +2 then each tone curve: the misses by curve.
fn tone_misses(post: impl Fn() -> Post) -> Option<Vec<(u32, Vec<Miss>)>> {
    let mut out = Vec::new();
    for (curve, map) in [
        (0, ToneCurve::None),
        (1, ToneCurve::Reinhard),
        (2, ToneCurve::Filmic),
    ] {
        let chain = Chain {
            kind: 6,
            curve,
            ..Chain::default()
        };
        let mut device = open_device("exposure then tone mapping")?;
        let pixels = Scene::new(chain, post(), [64.0, 64.0]).picture(&mut device, 1.0);
        let want = |g| grey(encode(map.map((decode(g) * 4.0) as f32) as f64));
        out.push((curve, misses(&pixels, want)));
    }
    Some(out)
}

#[test]
fn exposure_then_each_tone_curve_matches_the_arithmetic() {
    let Some(misses) = tone_misses(Post::builtins) else {
        return;
    };
    for (curve, misses) in misses {
        assert!(misses.is_empty(), "curve {curve}: {misses:?}");
    }
}

/// Texture bytes a first frame makes, by format, for the chain of `kind`.
fn texture_bytes(kind: u32, size: [f32; 2]) -> [u64; 3] {
    let chain = Chain {
        kind,
        ..Chain::default()
    };
    let mut scene = Scene::new(chain, Post::builtins(), size);
    let mut bytes = [0u64; 3];
    for command in scene.frame(1.0).commands {
        if let Command::CreateTexture(_, desc) = command {
            let (slot, per) = match desc.format {
                Format::Rgba16Float => (0, 8),
                Format::Depth32Float => (2, 4),
                _ => (1, 4),
            };
            bytes[slot] += per * desc.size.width as u64 * desc.size.height as u64;
        }
    }
    bytes
}

#[test]
fn only_targets_between_effects_are_float() {
    let pixels = 64 * 64;
    for (kind, effects, floats) in [(1, 1, 0), (4, 2, 1), (5, 3, 2)] {
        let [float, ..] = texture_bytes(kind, [64.0, 64.0]);
        assert_eq!(
            float,
            floats * 8 * pixels,
            "{effects} effects make {floats} float targets"
        );
    }
}

/// What a chain's targets cost at 1280 by 720, over the effect-free frame's.
#[test]
#[ignore]
fn chain_target_memory_at_1280_by_720() {
    let size = [1280.0, 720.0];
    let plain = texture_bytes(0, size);
    for (kind, effects) in [(1, 1), (4, 2), (5, 3)] {
        let [float, colour, depth] = texture_bytes(kind, size);
        println!(
            "{effects} effects: float {} B, 8-bit {} B, depth {} B over the effect-free frame",
            float - plain[0],
            colour - plain[1],
            depth - plain[2]
        );
    }
}

#[test]
fn an_effect_with_a_local_named_like_a_swizzle_draws() {
    let Some(mut device) = open_device("a local named like a swizzle") else {
        return;
    };
    let pixels = scene(7, Post::new().effect::<Gain>()).picture(&mut device, 1.0);
    let misses = misses(&pixels, |g| [encode(decode(g) * 0.5), g, g]);
    assert!(misses.is_empty(), "{misses:?}");
}

#[test]
fn two_effects_with_one_helper_and_local_name_both_draw() {
    let Some(mut device) = open_device("two effects' helpers and locals") else {
        return;
    };
    let post = Post::new().effect::<CurveA>().effect::<CurveB>();
    let pixels = scene(8, post).picture(&mut device, 1.0);
    let misses = misses(&pixels, |g| [encode(decode(g) * 0.5 + 0.25), g, g]);
    assert!(misses.is_empty(), "{misses:?}");
}

#[test]
fn a_field_and_a_comment_named_like_helpers_are_kept() {
    let snippet = ShaderSnippet::new::<Fielded>("test-fielded", Fielded::WGSL, &[]);
    let assembled = snippet.assemble("post_1");
    assert!(assembled.contains("/* A comment is not a declaration: fn rgb() { var x; } */"));
    assert!(assembled.contains("// curve() scales by the weight's field `curve`."));
    assert!(assembled.contains("struct post_1_Weights { curve: f32 }"));
    assert!(assembled.contains("return v * w.curve;"));
    assert!(assembled.contains(&SIGNATURE.replace("fn effect", "fn post_1_effect")));
    let Some(mut device) = open_device("a field and a comment named like helpers") else {
        return;
    };
    let post = Post::new().effect::<CurveA>().effect::<Fielded>();
    let pixels = scene(9, post).picture(&mut device, 1.0);
    let misses = misses(&pixels, |g| {
        let half = encode(decode(g) * 0.5);
        [encode(decode(g) * 0.25), half, half]
    });
    assert!(misses.is_empty(), "{misses:?}");
}

#[test]
fn an_attributes_name_and_a_longer_identifier_are_not_a_helpers() {
    let source = format!(
        "fn position() -> f32 {{ return 0.5; }}\n\
         fn curve(v: f32) -> f32 {{ return v; }}\n\
         struct V {{ @builtin(position) clip: vec4f, @location(0) @interpolate(linear) uv: vec2f }}\n\
         {SIGNATURE} {{\n    let curveé = position();\n    return colour * curve(curveé);\n}}"
    );
    let source: &'static str = Box::leak(source.into_boxed_str());
    let assembled =
        ShaderSnippet::new::<Fielded>("test-attributes", source, &[]).assemble("post_2");
    assert!(assembled.contains("@builtin(position) clip"), "{assembled}");
    assert!(assembled.contains("@interpolate(linear) uv"), "{assembled}");
    assert!(assembled.contains("fn post_2_position()"), "{assembled}");
    assert!(
        assembled.contains("let curveé = post_2_position();"),
        "{assembled}"
    );
    assert!(assembled.contains("post_2_curve(curveé)"), "{assembled}");
}

#[test]
#[should_panic(expected = "test-shadow")]
fn a_local_named_like_a_module_declaration_is_refused() {
    scene(10, Post::new().effect::<Shadow>());
}

#[cfg(debug_assertions)]
#[test]
fn seeded_dropped_transfers_are_refused() {
    let seeded = Post::builtins().seeded(PostSeed::TransfersDropped);
    let Some(misses) = single_grade_misses(seeded) else {
        return;
    };
    let grey = |misses: &[Miss]| misses.iter().find(|miss| miss.0 == 128).copied();
    assert!(misses[0].is_empty(), "phase 0 is the identity either way");
    assert!(
        grey(&misses[2]).is_some_and(|(_, got, _)| got[0] >= 250),
        "grey 128 at exposure 1 is drawn near 255 when encoded colour is taken as linear: {:?}",
        grey(&misses[2])
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_narrow_targets_are_refused() {
    let seeded = || Post::builtins().seeded(PostSeed::NarrowTargets);
    let Some(differences) = identity_differences(4, seeded()) else {
        return;
    };
    assert!(
        differences
            .iter()
            .any(|(g, chained, _)| *g == 1 && chained[0] == 0),
        "byte 1 is lost in an 8-bit linear target: {differences:?}"
    );
    let misses = tone_misses(seeded).unwrap();
    let white = misses[1].1.iter().find(|miss| miss.0 == 255);
    assert!(
        white.is_some_and(|(_, got, _)| got[0] < 200),
        "white at exposure +2 is clipped to one before Reinhard: {white:?}"
    );
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "invalid field accessor `post_0_x`")]
fn seeded_unscoped_namespacing_is_refused() {
    let built = scene(7, Post::new().effect::<Gain>().seeded(PostSeed::Unscoped));
    let shader = built
        .renderer
        .shaders()
        .into_iter()
        .find(|shader| shader.name == "post")
        .expect("post shader");
    let module = naga::front::wgsl::parse_str(&shader.text).unwrap_or_else(|error| {
        panic!(
            "effect `post`, WGSL diagnostic: {}",
            error.emit_to_string(&shader.text)
        )
    });
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|error| panic!("effect `post` has an invalid module: {error}"));
}

#[test]
#[ignore = "hourly bloom colour-space pixels"]
fn first_unlit_bloom_reads_encoded_greys() {
    let mut device = open_device("bloom on encoded greys").unwrap();
    let expected = |n: u8| {
        let t = (2.0 * f64::from(n) / 255.0 - 1.0).clamp(0.0, 1.0);
        let weight = t * t * (3.0 - 2.0 * t);
        grey((f64::from(n) * (1.0 + 0.5 * weight)).round() as u8)
    };
    let post = || Post::new().effect::<Grade>().effect::<Bloom>();
    let encoded = scene(11, post()).picture(&mut device, 1.0);
    assert!(misses(&encoded, expected).is_empty());
    #[cfg(debug_assertions)]
    {
        let mut device = open_device("a grade ahead of the bloom").unwrap();
        let linear = scene(12, post()).picture(&mut device, 1.0);
        assert!(!misses(&linear, expected).is_empty());
    }
}
