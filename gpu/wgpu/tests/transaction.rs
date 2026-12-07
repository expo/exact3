#![cfg(not(target_arch = "wasm32"))]
use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;

fn open() -> WgpuDevice {
    pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap()
}
fn shader(source: &[u8]) -> Frame {
    Frame {
        commands: vec![Command::CreateShaderModule(
            Handle::new(0, 1),
            ByteRange {
                offset: 0,
                length: source.len() as u32,
            },
            Capabilities::default(),
        )],
        bytes: source.to_vec(),
    }
}
#[test]
fn refused_creation_commits_no_upload_or_handle_and_retry_succeeds() {
    let mut device = open();
    let mut frame = shader(b"oops");
    frame.commands.insert(
        0,
        Command::CreateBuffer(
            Handle::new(0, 1),
            BufferDesc {
                size: 4,
                usage: BufferUsage::COPY_DST,
            },
        ),
    );
    frame.commands.insert(
        1,
        Command::WriteBuffer {
            buffer: Handle::new(0, 1),
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: 4,
            },
        },
    );
    device.submit(SubmissionId(1), &frame);
    assert!(
        device
            .poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Refused(_)))
    );
    #[cfg(debug_assertions)]
    assert_eq!(
        device.uploaded_bytes(),
        0,
        "a refused frame uploads nothing"
    );
    frame.bytes = b"//ok".to_vec();
    device.submit(SubmissionId(1), &frame);
    assert!(
        device
            .poll()
            .iter()
            .all(|r| !matches!(r.body, ReplyBody::Refused(_))),
        "repair reuses every uncommitted handle"
    );
    #[cfg(debug_assertions)]
    assert_eq!(device.uploaded_bytes(), 4);
}
#[test]
fn comment_is_not_a_shader_capability() {
    let mut device = open();
    device.submit(SubmissionId(1), &shader(b"// f16 is unused"));
    assert!(
        device
            .poll()
            .iter()
            .all(|r| !matches!(r.body, ReplyBody::Refused(_)))
    );
}
#[test]
fn unavailable_multidraw_is_named() {
    unavailable(Capabilities::MULTI_DRAW_INDIRECT, "MultiDrawIndirect");
}
#[test]
fn unavailable_transient_is_named() {
    unavailable(Capabilities::TRANSIENT_ATTACHMENTS, "TransientAttachments");
}
#[test]
fn timers_capability_is_granted_when_adapter_supports_it_or_named_when_absent() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .expect("host GPU adapter");
    let supported = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    match pollster::block_on(WgpuDevice::new(Capabilities::TIMESTAMP_QUERIES)) {
        Ok(device) => {
            assert!(
                supported,
                "TimestampQueries granted without adapter TIMESTAMP_QUERY"
            );
            assert!(device.capabilities().has(Capability::TimestampQueries));
        }
        Err(reason) => {
            assert!(
                !supported,
                "adapter supports TIMESTAMP_QUERY but WgpuDevice refused it: {reason}"
            );
            assert!(
                reason.contains("TimestampQueries"),
                "must name TimestampQueries on refusal, got: {reason}"
            );
        }
    }
}
fn unavailable(cap: Capabilities, name: &str) {
    let result = pollster::block_on(WgpuDevice::new(cap));
    assert!(
        matches!(result, Err(ref reason) if reason.contains(name)),
        "must refuse {name}"
    );
}
fn terminal(device: &mut WgpuDevice) -> Vec<Reply> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut replies = vec![];
    loop {
        replies.extend(device.poll());
        if replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed | ReplyBody::Refused(_)))
        {
            return replies;
        }
        assert!(std::time::Instant::now() < deadline);
    }
}
fn readback(device: &mut WgpuDevice, submission: u64) -> Vec<u8> {
    device.submit(
        SubmissionId(submission),
        &Frame {
            commands: vec![Command::ReadTexture {
                texture: Handle::new(0, 1),
                into: 1,
            }],
            bytes: vec![],
        },
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        for r in device.poll() {
            assert_eq!((r.submission, r.generation), (SubmissionId(submission), 1));
            match r.body {
                ReplyBody::Readback { bytes, .. } => return bytes,
                ReplyBody::Refused(r) => panic!("{r:?}"),
                ReplyBody::Fault { reason, .. } => panic!("{reason}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline);
    }
}
#[test]
fn backend_refusal_preserves_texture_pass_and_present_until_repair() {
    let mut device = open();
    device
        .attach(
            SurfaceId(0),
            Handle::new(0, 1),
            Size {
                width: 1,
                height: 1,
            },
        )
        .unwrap();
    let desc = TextureDesc {
        size: Size {
            width: 1,
            height: 1,
        },
        format: Format::Rgba8Unorm,
        usage: TextureUsage::COPY_SRC | TextureUsage::COPY_DST | TextureUsage::RENDER_ATTACHMENT,
        samples: SampleCount::One,
        layers: 0,
    };
    device.submit(
        SubmissionId(10),
        &Frame {
            commands: vec![
                Command::CreateTexture(Handle::new(0, 1), desc.clone()),
                Command::CreateTexture(Handle::new(1, 1), desc),
                Command::CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
                Command::WriteTexture(
                    Handle::new(0, 1),
                    Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    },
                    ByteRange {
                        offset: 0,
                        length: 4,
                    },
                    4,
                    0,
                ),
                Command::Present {
                    target: PresentTarget::Surface {
                        surface: SurfaceId(0),
                        texture: Handle::new(0, 1),
                    },
                },
            ],
            bytes: vec![0, 0, 255, 255],
        },
    );
    assert!(
        terminal(&mut device)
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    let mut failed = shader(b"oops");
    failed.commands.splice(
        0..0,
        [
            Command::WriteTexture(
                Handle::new(0, 1),
                Rect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                ByteRange {
                    offset: 0,
                    length: 4,
                },
                4,
                0,
            ),
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: Handle::new(0, 1),
                    resolve: None,
                    load: ColorLoad::Clear([
                        Scalar::new(1.),
                        Scalar::new(0.),
                        Scalar::new(0.),
                        Scalar::new(1.),
                    ]),
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![],
                pass: 3,
            }),
            Command::EndRenderPass,
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SurfaceId(0),
                    texture: Handle::new(1, 1),
                },
            },
        ],
    );
    device.submit(SubmissionId(11), &failed);
    let refused = terminal(&mut device);
    assert_eq!(refused.len(), 1);
    assert_eq!(
        (refused[0].submission, refused[0].generation),
        (SubmissionId(11), 1)
    );
    assert!(matches!(refused[0].body, ReplyBody::Refused(_)));
    assert_eq!(device.presented(), Some(Handle::new(0, 1)));
    assert_eq!(readback(&mut device, 12), [0, 0, 255, 255]);
    failed.bytes = b"//ok".to_vec();
    device.submit(SubmissionId(13), &failed);
    assert!(
        terminal(&mut device)
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    assert_eq!(device.presented(), Some(Handle::new(1, 1)));
    assert_eq!(readback(&mut device, 14), [255, 0, 0, 255]);
}
#[test]
fn undeclared_f16_is_backend_refusal_and_retry_commits() {
    let mut device = open();
    let frame = shader(b"enable f16; fn half() -> f16 { return 1.0h; }");
    assert!(validate(&frame, &ResourceTable::new(1, Capabilities::default())).is_ok());
    device.submit(SubmissionId(20), &frame);
    let replies = terminal(&mut device);
    assert!(
        replies.iter().any(
            |r| matches!(&r.body,ReplyBody::Refused(e) if e.reason.contains("wgpu validation"))
        )
    );
    assert!(
        !replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    device.submit(SubmissionId(21), &shader(b"// f16 is unused"));
    assert!(
        terminal(&mut device)
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
}

#[test]
fn reference_entry_refuses_experimental_capability_bits() {
    for bits in [1024, 512, 2048] {
        match pollster::block_on(WgpuDevice::new(Capabilities(bits))) {
            Err(reason) => assert_eq!(
                reason,
                "unknown capability; fix: request listed capabilities"
            ),
            Ok(_) => panic!("reference device granted experimental bit {bits}"),
        }
    }
}
