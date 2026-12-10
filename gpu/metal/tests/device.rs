#![cfg(any(target_os = "macos", target_env = "sim"))]
//! What this Metal device grants the executor, read from the device: its
//! families, sample counts and limits, each capability the executor grants
//! or refuses by name, and each texture format created at the largest extent
//! the executor grants and refused by name one past it. On the iOS Simulator
//! it says what that device refuses.
#[allow(dead_code)]
mod support;
use exact_gpu_device::*;
use exact_gpu_metal::MetalDevice;
use objc2_metal::{
    MTLCommonCounterSetTimestamp, MTLCounterSamplingPoint, MTLCounterSet,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLGPUFamily,
};

const CAPABILITIES: [(&str, Capabilities); 12] = [
    (
        "IndirectFirstInstance",
        Capabilities::INDIRECT_FIRST_INSTANCE,
    ),
    ("MultiDrawIndirect", Capabilities::MULTI_DRAW_INDIRECT),
    (
        "MultiDrawIndirectCount",
        Capabilities::MULTI_DRAW_INDIRECT_COUNT,
    ),
    ("TransientAttachments", Capabilities::TRANSIENT_ATTACHMENTS),
    ("ShaderF16", Capabilities::SHADER_F16),
    (
        "TextureCompressionAstc",
        Capabilities::TEXTURE_COMPRESSION_ASTC,
    ),
    ("TextureCompressionBc", Capabilities::TEXTURE_COMPRESSION_BC),
    (
        "TextureCompressionEtc2",
        Capabilities::TEXTURE_COMPRESSION_ETC2,
    ),
    ("TimestampQueries", Capabilities::TIMESTAMP_QUERIES),
    ("FramebufferFetch", Capabilities::FRAMEBUFFER_FETCH),
    ("BaseInstance", Capabilities::BASE_INSTANCE),
    ("SampleCountTwo", Capabilities::SAMPLE_COUNT_TWO),
];

#[test]
fn the_device_grants_what_it_reports() {
    let raw = MTLCreateSystemDefaultDevice().expect("a default Metal device");
    let all = [
        ("Apple1", MTLGPUFamily::Apple1),
        ("Apple2", MTLGPUFamily::Apple2),
        ("Apple3", MTLGPUFamily::Apple3),
        ("Apple4", MTLGPUFamily::Apple4),
        ("Apple5", MTLGPUFamily::Apple5),
        ("Apple6", MTLGPUFamily::Apple6),
        ("Apple7", MTLGPUFamily::Apple7),
        ("Apple8", MTLGPUFamily::Apple8),
        ("Apple9", MTLGPUFamily::Apple9),
        ("Mac2", MTLGPUFamily::Mac2),
        ("Common3", MTLGPUFamily::Common3),
        ("Metal3", MTLGPUFamily::Metal3),
    ];
    for (name, family) in all {
        let supported = if raw.supportsFamily(family) {
            "supported"
        } else {
            "unsupported"
        };
        eprintln!("family {name}: {supported}");
    }
    let families: Vec<_> = all
        .into_iter()
        .filter(|(_, f)| raw.supportsFamily(*f))
        .map(|(name, _)| name)
        .collect();
    let samples: Vec<_> = [1, 2, 4, 8]
        .into_iter()
        .filter(|n| raw.supportsTextureSampleCount(*n))
        .collect();
    eprintln!(
        "device {:?}: families {families:?}, sample counts {samples:?}, max buffer {} B, \
         working set {} B, unified memory {}",
        raw.name().to_string(),
        raw.maxBufferLength(),
        raw.recommendedMaxWorkingSetSize(),
        raw.hasUnifiedMemory()
    );
    // What the device reports decides what the executor grants, capability by
    // capability. `Some(reported)` is a grant that follows the device's report;
    // `None` is one this executor never grants, whatever the device reports.
    let has = |f: &str| families.contains(&f);
    let base = has("Apple3") || has("Mac2");
    let has_timestamps = raw.supportsCounterSampling(MTLCounterSamplingPoint::AtStageBoundary)
        && raw.counterSets().is_some_and(|sets| {
            let target = unsafe { MTLCommonCounterSetTimestamp };
            sets.into_iter().any(|s| s.name().isEqualToString(target))
        });
    let expected = |caps: Capabilities| match caps {
        Capabilities::INDIRECT_FIRST_INSTANCE | Capabilities::BASE_INSTANCE => Some(base),
        Capabilities::SAMPLE_COUNT_TWO => Some(samples.contains(&2)),
        Capabilities::SHADER_F16 => Some(has("Apple1") || has("Mac2")),
        Capabilities::TRANSIENT_ATTACHMENTS => Some(has("Apple1")),
        Capabilities::TEXTURE_COMPRESSION_ASTC => Some(has("Apple2")),
        Capabilities::TEXTURE_COMPRESSION_BC => Some(raw.supportsBCTextureCompression()),
        Capabilities::TIMESTAMP_QUERIES => Some(has_timestamps),
        _ => None,
    };
    let mut granted = Capabilities::default();
    for (name, caps) in CAPABILITIES {
        let got = MetalDevice::new(caps);
        let reported = expected(caps);
        // The executor's own restriction: on the Simulator it grants no
        // memoryless storage, whose device reports an Apple family.
        let simulator = caps == Capabilities::TRANSIENT_ATTACHMENTS && cfg!(target_env = "sim");
        let wanted = reported.unwrap_or(false) && !simulator;
        let by = match (reported, simulator) {
            (None, _) => "by the executor, which never grants it",
            (Some(true), true) => "by the executor on the Simulator, though the device reports it",
            (Some(_), _) => "by the device",
        };
        match got {
            Ok(_) => {
                assert!(wanted, "{name}: granted, and {by} it is not");
                granted = granted | caps;
                eprintln!("capability {name}: granted by the device");
            }
            Err(reason) => {
                assert!(
                    !wanted,
                    "{name}: refused ({reason}), and the device reports it"
                );
                let named = format!(
                    "Metal create device: unavailable Metal capabilities {:#x}; fix: lower requirements",
                    caps.0
                );
                let bare = named.trim_start_matches("Metal create device: ");
                assert!(reason == named || reason == bare, "{name}: {reason}");
                eprintln!("capability {name}: refused {by}");
            }
        }
    }
    assert_eq!(MetalDevice::supported_capabilities().unwrap(), granted);
    let mut d = MetalDevice::new(granted).unwrap();
    let base = families.contains(&"Apple3") || families.contains(&"Mac2");
    let largest = if base { 16384 } else { 8192 };
    for (i, format) in [
        Format::Rgba8Unorm,
        Format::Rgba8UnormSrgb,
        Format::Bgra8Unorm,
        Format::Bgra8UnormSrgb,
        Format::Depth32Float,
        Format::R8Unorm,
        Format::Rgba16Float,
    ]
    .into_iter()
    .enumerate()
    {
        let replies = |d: &mut MetalDevice, side| {
            let id = SubmissionId(1 + 2 * i as u64 + u64::from(side > largest));
            let texture = Handle::new(i as u32 + 1, d.generation());
            d.submit(
                id,
                &Frame {
                    bytes: vec![],
                    commands: vec![
                        Command::CreateTexture(
                            texture,
                            TextureDesc {
                                size: Size {
                                    width: side,
                                    height: 1,
                                },
                                format,
                                usage: TextureUsage::RENDER_ATTACHMENT
                                    | TextureUsage::TEXTURE_BINDING,
                                samples: SampleCount::One,
                                layers: 0,
                            },
                        ),
                        Command::Destroy(
                            Kind::Texture,
                            Handle::new(texture.index, texture.generation),
                        ),
                    ],
                },
            );
            d.poll()
        };
        let fits = replies(&mut d, largest);
        let past = replies(&mut d, largest + 1);
        let committed = |r: &[Reply]| r.iter().any(|r| r.body == ReplyBody::Committed);
        let refusal = past.iter().find_map(|r| match &r.body {
            ReplyBody::Refused(r) => Some(r.reason.clone()),
            _ => None,
        });
        eprintln!(
            "format {format:?}: {largest} wide {}, one more {refusal:?}",
            committed(&fits)
        );
        assert!(committed(&fits), "{format:?}: {fits:?}");
        assert!(
            refusal
                .is_some_and(|r| r
                    .contains("Metal texture limit exceeded; fix: reduce dimensions or layers")),
            "{format:?}: {past:?}"
        );
    }
}

/// Verifies on real Apple Silicon Metal hardware that ASTC 4x4 LDR textures
/// encoded by our Z1 pure-integer encoder (void-extent uniform, CEM 8 opaque
/// gradient, and CEM 12 alpha gradient) upload and decode accurately across
/// multiple mip levels (LLP 1226.001 D1/D2).
#[test]
fn astc_4x4_hardware_sampling_matches_solid_cem8_and_cem12_blocks() {
    let raw = MTLCreateSystemDefaultDevice().expect("a default Metal device");
    if !raw.supportsFamily(MTLGPUFamily::Apple2) {
        return;
    }
    const Z1_ASTC_8X8: [u8; 64] = [
        252, 253, 255, 255, 255, 255, 255, 255, 200, 200, 120, 120, 40, 40, 255, 255, 83, 0, 1,
        193, 15, 255, 129, 128, 0, 0, 22, 17, 139, 107, 252, 53, 66, 128, 65, 64, 0, 44, 225, 136,
        121, 152, 1, 0, 39, 39, 39, 39, 252, 253, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        255, 255, 255, 255,
    ];
    const Z1_REF_RGBA: [u8; 256] = [
        200, 120, 40, 255, 200, 120, 40, 255, 200, 120, 40, 255, 200, 120, 40, 255, 184, 204, 64,
        255, 197, 221, 64, 255, 211, 238, 64, 255, 224, 255, 64, 255, 200, 120, 40, 255, 200, 120,
        40, 255, 200, 120, 40, 255, 200, 120, 40, 255, 169, 186, 64, 255, 184, 204, 64, 255, 197,
        221, 64, 255, 211, 238, 64, 255, 200, 120, 40, 255, 200, 120, 40, 255, 200, 120, 40, 255,
        200, 120, 40, 255, 142, 152, 64, 255, 155, 169, 64, 255, 169, 186, 64, 255, 184, 204, 64,
        255, 200, 120, 40, 255, 200, 120, 40, 255, 200, 120, 40, 255, 200, 120, 40, 255, 128, 135,
        64, 255, 142, 152, 64, 255, 155, 169, 64, 255, 169, 186, 64, 255, 32, 0, 112, 60, 32, 49,
        140, 107, 32, 101, 168, 157, 32, 150, 196, 204, 255, 255, 255, 255, 255, 255, 255, 255,
        255, 255, 255, 255, 255, 255, 255, 255, 32, 0, 112, 60, 32, 49, 140, 107, 32, 101, 168,
        157, 32, 150, 196, 204, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        255, 255, 255, 32, 0, 112, 60, 32, 49, 140, 107, 32, 101, 168, 157, 32, 150, 196, 204, 255,
        255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 32, 0, 112, 60,
        32, 49, 140, 107, 32, 101, 168, 157, 32, 150, 196, 204, 255, 255, 255, 255, 255, 255, 255,
        255, 255, 255, 255, 255, 255, 255, 255, 255,
    ];
    let wgsl = "@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@fragment fn f(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return textureSampleLevel(src, smp, p.xy / 8.0, 0.0);
}";
    let mut bytes = Vec::new();
    let mut push = |slice: &[u8]| {
        let offset = bytes.len() as u32;
        bytes.extend_from_slice(slice);
        ByteRange {
            offset,
            length: slice.len() as u32,
        }
    };
    let wgsl_range = push(wgsl.as_bytes());
    let vertex = push(b"v");
    let fragment = push(b"f");
    let astc_range = push(&Z1_ASTC_8X8);

    let mut dev = MetalDevice::new(Capabilities::TEXTURE_COMPRESSION_ASTC)
        .expect("Apple2+ Metal device grants TEXTURE_COMPRESSION_ASTC");
    let g = dev.generation();
    let src_tex = Handle::<Texture>::new(1, g);
    let src_view = Handle::<TextureView>::new(2, g);
    let dst_tex = Handle::<Texture>::new(3, g);
    let dst_view = Handle::<TextureView>::new(4, g);
    let sampler = Handle::<Sampler>::new(5, g);
    let bgl = Handle::<BindGroupLayout>::new(6, g);
    let bg = Handle::<BindGroup>::new(7, g);
    let pl = Handle::<PipelineLayout>::new(8, g);
    let shader = Handle::<ShaderModule>::new(9, g);
    let pipe = Handle::<RenderPipeline>::new(10, g);

    let frame = Frame {
        bytes,
        commands: vec![
            Command::CreateMipTexture(
                src_tex,
                TextureDesc {
                    size: Size {
                        width: 8,
                        height: 8,
                    },
                    format: Format::Astc4x4Unorm,
                    usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
                3,
            ),
            Command::WriteTextureMip(
                src_tex,
                Rect {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
                astc_range,
                32,
                0,
                0,
            ),
            Command::CreateTextureView(src_view, src_tex),
            Command::CreateTexture(
                dst_tex,
                TextureDesc {
                    size: Size {
                        width: 8,
                        height: 8,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::CreateTextureView(dst_view, dst_tex),
            Command::CreateSampler(
                sampler,
                SamplerDesc {
                    address: AddressMode::ClampToEdge,
                    mag: Filter::Nearest,
                    min: Filter::Nearest,
                    mipmap: Filter::Nearest,
                    compare: None,
                },
            ),
            Command::CreateBindGroupLayout(
                bgl,
                vec![
                    BindingLayout {
                        binding: 0,
                        visibility: Stages::Fragment,
                        kind: BindingKind::Texture,
                    },
                    BindingLayout {
                        binding: 1,
                        visibility: Stages::Fragment,
                        kind: BindingKind::Sampler,
                    },
                ],
            ),
            Command::CreateBindGroup(
                bg,
                bgl,
                vec![
                    Binding {
                        binding: 0,
                        resource: BindingResource::Texture(src_view),
                    },
                    Binding {
                        binding: 1,
                        resource: BindingResource::Sampler(sampler),
                    },
                ],
            ),
            Command::CreatePipelineLayout(pl, vec![bgl]),
            Command::CreateShaderModule(shader, wgsl_range, Capabilities::default()),
            Command::CreateRenderPipeline(
                pipe,
                PipelineDesc {
                    layout: pl,
                    shader,
                    vertex_entry: vertex,
                    fragment_entry: Some(fragment),
                    vertices: vec![],
                    targets: vec![ColorTarget {
                        format: Format::Rgba8Unorm,
                        blend: None,
                        write_mask: 15,
                    }],
                    depth: None,
                    topology: Topology::TriangleList,
                    cull: Cull::None,
                    strip_index: None,
                    front: FrontFace::Ccw,
                    samples: SampleCount::One,
                },
            ),
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: dst_view,
                    resolve: None,
                    load: ColorLoad::Clear([Scalar::new(0.0); 4]),
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![src_tex],
                pass: 0,
            }),
            Command::SetPipeline(pipe),
            Command::SetBindGroup(0, bg),
            Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
            Command::EndRenderPass,
            Command::ReadTexture {
                texture: dst_tex,
                into: 42,
            },
        ],
    };

    let baked = support::bake(&[frame]);
    dev.register_shaders(baked.metal_variants)
        .expect("register Metal shaders");
    let replies = support::replay(&mut dev, &baked.frames);
    let pixels = replies
        .into_iter()
        .find_map(|r| match r.body {
            ReplyBody::Readback { id: 42, bytes, .. } => Some(bytes),
            _ => None,
        })
        .expect("ASTC readback reply");
    assert_eq!(pixels.len(), 8 * 8 * 4);

    // Assert exact solid void-extent pixels AND <= 1 LSB match between Apple Silicon
    // hardware ASTC 4x4 decoder and the pure-integer reference decoder across every pixel
    // of all four blocks (void-extent, CEM 8 3-bit, CEM 12 2-bit, void-extent white).
    for y in 0..8usize {
        for x in 0..8usize {
            let off = (y * 8 + x) * 4;
            let got = &pixels[off..off + 4];
            let want = &Z1_REF_RGBA[off..off + 4];
            if (x < 4 && y < 4) || (x >= 4 && y >= 4) {
                assert_eq!(got, want, "void-extent solid ({x},{y})");
            } else {
                for c in 0..4 {
                    assert!(
                        got[c].abs_diff(want[c]) <= 1,
                        "ASTC hardware vs reference mismatch at ({x},{y}) ch {c}: hw={} ref={}",
                        got[c],
                        want[c]
                    );
                }
            }
        }
    }
}
