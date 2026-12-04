#![cfg(any(target_os = "macos", target_env = "sim"))]
//! What this Metal device grants the executor, read from the device: its
//! families, sample counts and limits, each capability the executor grants
//! or refuses by name, and each texture format created at the largest extent
//! the executor grants and refused by name one past it. On the iOS Simulator
//! it says what that device refuses.
use exact_gpu_device::*;
use exact_gpu_metal::MetalDevice;
use objc2_metal::{MTLCreateSystemDefaultDevice, MTLDevice, MTLGPUFamily};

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
    let expected = |caps: Capabilities| match caps {
        Capabilities::INDIRECT_FIRST_INSTANCE | Capabilities::BASE_INSTANCE => Some(base),
        Capabilities::SAMPLE_COUNT_TWO => Some(samples.contains(&2)),
        Capabilities::SHADER_F16 => Some(has("Apple1") || has("Mac2")),
        Capabilities::TRANSIENT_ATTACHMENTS => Some(has("Apple1")),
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

#[cfg(debug_assertions)]
#[test]
fn background_not_permitted_command_buffer_loses_device_and_recovers() {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    assert_eq!(d.background_not_permitted_count(), 0);
    let h = Handle::new(0, 1);
    let f = Frame {
        bytes: vec![1, 2, 3, 4],
        commands: vec![
            Command::CreateBuffer(
                h,
                BufferDesc {
                    size: 16,
                    usage: BufferUsage::COPY_DST,
                },
            ),
            Command::WriteBuffer {
                buffer: h,
                offset: 0,
                bytes: ByteRange {
                    offset: 0,
                    length: 4,
                },
            },
        ],
    };
    let id = SubmissionId(1);
    d.submit(id, &f);
    d.fail_next_command_buffer_not_permitted();
    let mut replies = Vec::new();
    for _ in 0..200 {
        replies.extend(d.poll());
        if replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::DeviceLost { .. }))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(d.background_not_permitted_count(), 1);
    assert!(
        replies.iter().any(|r| matches!(
            &r.body,
            ReplyBody::Fault { reason, .. } if reason.contains("notPermitted")
        )),
        "expected Fault naming notPermitted, got {replies:?}"
    );
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::DeviceLost { generation: 1 })),
        "expected DeviceLost generation 1, got {replies:?}"
    );

    // Recovery advances generation cleanly and accepts new submissions (LLP 1187.000 A9/M4).
    d.recover_device().unwrap();
    assert_eq!(d.generation(), 2);
    assert_eq!(d.background_not_permitted_count(), 1);
    let f2 = Frame {
        bytes: vec![],
        commands: vec![Command::CreateBuffer(
            Handle::new(0, 2),
            BufferDesc {
                size: 16,
                usage: BufferUsage::COPY_DST,
            },
        )],
    };
    d.submit(SubmissionId(2), &f2);
    let mut r2 = Vec::new();
    for _ in 0..200 {
        r2.extend(d.poll());
        if r2.iter().any(|r| matches!(r.body, ReplyBody::Committed)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        r2.iter().any(|r| matches!(r.body, ReplyBody::Committed)),
        "recovered device must commit subsequent frames: {r2:?}"
    );
}
