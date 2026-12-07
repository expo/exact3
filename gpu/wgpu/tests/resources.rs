#![cfg(not(target_arch = "wasm32"))]
use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;

#[test]
fn uploads_and_readbacks_preserve_all_color_formats_and_row_padding() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    for (i, format) in [
        Format::Rgba8Unorm,
        Format::Rgba8UnormSrgb,
        Format::Bgra8Unorm,
        Format::Bgra8UnormSrgb,
        Format::R8Unorm,
        Format::Rgba16Float,
    ]
    .into_iter()
    .enumerate()
    {
        let h = Handle::new(i as u32, 1);
        let view = Handle::new(i as u32, 1);
        let sampler = Handle::new(i as u32, 1);
        let layout = Handle::new(i as u32, 1);
        let group = Handle::new(i as u32, 1);
        let row = 3 * format.bytes_per_pixel();
        let bytes: Vec<_> = (0..row * 2).map(|b| b as u8).collect();
        let frame = Frame {
            commands: vec![
                Command::CreateTexture(
                    h,
                    TextureDesc {
                        size: Size {
                            width: 3,
                            height: 2,
                        },
                        format,
                        usage: TextureUsage::COPY_SRC
                            | TextureUsage::COPY_DST
                            | TextureUsage::TEXTURE_BINDING,
                        samples: SampleCount::One,
                        layers: 0,
                    },
                ),
                Command::CreateTextureView(view, h),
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
                    layout,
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
                    group,
                    layout,
                    vec![
                        Binding {
                            binding: 0,
                            resource: BindingResource::Texture(view),
                        },
                        Binding {
                            binding: 1,
                            resource: BindingResource::Sampler(sampler),
                        },
                    ],
                ),
                Command::WriteTexture(
                    h,
                    Rect {
                        x: 0,
                        y: 0,
                        width: 3,
                        height: 2,
                    },
                    ByteRange {
                        offset: 0,
                        length: row * 2,
                    },
                    row,
                    0,
                ),
                Command::ReadTexture {
                    texture: h,
                    into: i as u64,
                },
            ],
            bytes: bytes.clone(),
        };
        device.submit(SubmissionId(1), &frame);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut read = false;
        while !read {
            for reply in device.poll() {
                match reply.body {
                    ReplyBody::Refused(r) => panic!("{r:?}"),
                    ReplyBody::Readback {
                        id,
                        width,
                        height,
                        format: f,
                        bytes: actual,
                    } => {
                        assert_eq!((id, width, height, f), (i as u64, 3, 2, format));
                        assert_eq!(actual, bytes);
                        read = true;
                    }
                    _ => {}
                }
            }
            assert!(std::time::Instant::now() < deadline);
        }
        device.submit(
            SubmissionId(1),
            &Frame {
                commands: vec![
                    Command::Destroy(Kind::BindGroup, Handle::new(i as u32, 1)),
                    Command::Destroy(Kind::BindGroupLayout, Handle::new(i as u32, 1)),
                    Command::Destroy(Kind::Sampler, Handle::new(i as u32, 1)),
                    Command::Destroy(Kind::TextureView, Handle::new(i as u32, 1)),
                    Command::Destroy(Kind::Texture, Handle::new(i as u32, 1)),
                ],
                bytes: vec![],
            },
        );
        assert!(
            device
                .poll()
                .iter()
                .all(|r| !matches!(&r.body, ReplyBody::Refused(_)))
        );
        device.submit(
            SubmissionId(1),
            &Frame {
                commands: vec![Command::ReadTexture {
                    texture: h,
                    into: 0,
                }],
                bytes: vec![],
            },
        );
        assert!(device.poll().iter().any(
            |r| matches!(&r.body,ReplyBody::Refused(r) if r.reason.contains("unknown Texture"))
        ));
    }
}
#[test]
fn seeded_oversized_texture_is_refused_before_backend_arithmetic() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    let h = Handle::new(0, 1);
    device.submit(
        SubmissionId(1),
        &Frame {
            commands: vec![
                Command::CreateTexture(
                    h,
                    TextureDesc {
                        size: Size {
                            width: u32::MAX,
                            height: u32::MAX,
                        },
                        format: Format::Rgba16Float,
                        usage: TextureUsage::COPY_SRC,
                        samples: SampleCount::One,
                        layers: 0,
                    },
                ),
                Command::ReadTexture {
                    texture: h,
                    into: 0,
                },
            ],
            bytes: vec![],
        },
    );
    assert!(device.poll().iter().any(
        |r| matches!(&r.body,ReplyBody::Refused(r) if r.command_index==0 && r.reason.contains("limit"))
    ));
}

#[test]
fn anisotropic_sampler_creates_on_gpu_and_refuses_seeded_invalid_descriptors() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    let linear = SamplerDesc {
        address: AddressMode::Repeat,
        mag: Filter::Linear,
        min: Filter::Linear,
        mipmap: Filter::Linear,
        compare: None,
    };
    let nearest = SamplerDesc {
        address: AddressMode::ClampToEdge,
        mag: Filter::Nearest,
        min: Filter::Nearest,
        mipmap: Filter::Nearest,
        compare: None,
    };
    let cmp_linear = SamplerDesc {
        compare: Some(Compare::GreaterEqual),
        ..linear.clone()
    };
    let s8 = Handle::new(0, 1);
    let s1 = Handle::new(1, 1);
    let s16 = Handle::new(2, 1);
    let scmp = Handle::new(3, 1);
    let layout = Handle::new(0, 1);
    let group = Handle::new(0, 1);
    device.submit(
        SubmissionId(1),
        &Frame {
            commands: vec![
                Command::CreateAnisotropicSampler(s8, linear.clone(), 8),
                Command::CreateAnisotropicSampler(s1, nearest, 1),
                Command::CreateAnisotropicSampler(s16, linear.clone(), 16),
                Command::CreateAnisotropicSampler(scmp, cmp_linear, 8),
                Command::CreateBindGroupLayout(
                    layout,
                    vec![
                        BindingLayout {
                            binding: 0,
                            visibility: Stages::Fragment,
                            kind: BindingKind::Sampler,
                        },
                        BindingLayout {
                            binding: 1,
                            visibility: Stages::Fragment,
                            kind: BindingKind::ComparisonSampler,
                        },
                    ],
                ),
                Command::CreateBindGroup(
                    group,
                    layout,
                    vec![
                        Binding {
                            binding: 0,
                            resource: BindingResource::Sampler(s8),
                        },
                        Binding {
                            binding: 1,
                            resource: BindingResource::Sampler(scmp),
                        },
                    ],
                ),
                Command::Destroy(Kind::BindGroup, Handle::new(0, 1)),
                Command::Destroy(Kind::BindGroupLayout, Handle::new(0, 1)),
                Command::Destroy(Kind::Sampler, Handle::new(0, 1)),
                Command::Destroy(Kind::Sampler, Handle::new(1, 1)),
                Command::Destroy(Kind::Sampler, Handle::new(2, 1)),
                Command::Destroy(Kind::Sampler, Handle::new(3, 1)),
            ],
            bytes: vec![],
        },
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut committed = false;
    while !committed {
        for r in device.poll() {
            match r.body {
                ReplyBody::Committed if r.submission == SubmissionId(1) => committed = true,
                ReplyBody::Refused(e) => panic!("unexpected refusal: {e:?}"),
                ReplyBody::Fault { reason, .. } => panic!("unexpected fault: {reason}"),
                ReplyBody::DeviceLost { .. } => panic!("unexpected device loss"),
                _ => {}
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for commit"
        );
    }

    // Seeded invalid: anisotropy out of bounds and non-linear filter with anisotropy > 1.
    for (sub, desc, aniso, expect_msg) in [
        (2u64, linear.clone(), 0u8, "sampler anisotropy"),
        (3u64, linear.clone(), 17u8, "sampler anisotropy"),
        (
            4u64,
            SamplerDesc {
                mipmap: Filter::Nearest,
                ..linear
            },
            8u8,
            "anisotropic filter",
        ),
    ] {
        device.submit(
            SubmissionId(sub),
            &Frame {
                commands: vec![Command::CreateAnisotropicSampler(
                    Handle::new(sub as u32, 1),
                    desc,
                    aniso,
                )],
                bytes: vec![],
            },
        );
        let replies = device.poll();
        assert!(
            replies.iter().any(
                |r| matches!(&r.body, ReplyBody::Refused(refusal) if refusal.command_index == 0 && refusal.reason.contains(expect_msg))
            ),
            "expected refusal containing {expect_msg:?}, got {replies:?}"
        );
    }
}
