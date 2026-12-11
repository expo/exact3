//! Validation-enabled Vulkan ASTC capability negotiation and compressed
//! block-buffer zero-initialization test (LLP 1226.001 D1).
#![cfg(any(target_os = "android", target_os = "linux"))]

use exact_gpu_device::*;
use exact_gpu_vulkan::VulkanDevice;
use std::time::{Duration, Instant};

#[test]
fn vulkan_astc_negotiation_and_compressed_zero_init_pass_validation() {
    const ASTC_SOLID_BLOCK: [u8; 16] = [
        0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 200, 200, 120, 120, 40, 40, 255, 255,
    ];

    match VulkanDevice::with_validation(Capabilities::TEXTURE_COMPRESSION_ASTC) {
        Ok(mut dev) => {
            let g = dev.generation();
            let tex = Handle::new(1, g);
            let frame = Frame {
                bytes: ASTC_SOLID_BLOCK.to_vec(),
                commands: vec![
                    // Multi-mip, multi-layer compressed texture whose untouched mips/layers
                    // rely on zero_compressed_image (vkCmdCopyBufferToImage, NOT vkCmdClearColorImage).
                    Command::CreateMipTexture(
                        tex,
                        TextureDesc {
                            size: Size {
                                width: 8,
                                height: 8,
                            },
                            format: Format::Astc4x4Unorm,
                            usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                            samples: SampleCount::One,
                            layers: 2,
                        },
                        3,
                    ),
                    // Partially write only the top-left 4x4 block of layer 0 mip 0.
                    Command::WriteTextureMip(
                        tex,
                        Rect {
                            x: 0,
                            y: 0,
                            width: 4,
                            height: 4,
                        },
                        ByteRange {
                            offset: 0,
                            length: 16,
                        },
                        16,
                        0,
                        0,
                    ),
                    Command::Destroy(Kind::Texture, Handle::new(tex.index, tex.generation)),
                ],
            };
            dev.submit(SubmissionId(1), &frame);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let replies = dev.poll();
                for reply in &replies {
                    assert!(
                        !matches!(
                            reply.body,
                            ReplyBody::Refused(_)
                                | ReplyBody::Fault { .. }
                                | ReplyBody::DeviceLost { .. }
                        ),
                        "unexpected Vulkan validation/device error: {reply:?}"
                    );
                }
                if replies.iter().any(|r| r.body == ReplyBody::Committed) {
                    break;
                }
                assert!(Instant::now() < deadline, "timed out waiting for commit");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Err(why) => {
            // Driver lacks textureCompressionASTC_LDR (e.g., software Lavapipe):
            // must refuse by exact capability name and fall back cleanly to BASE_INSTANCE.
            assert!(
                why.contains("TextureCompressionAstc"),
                "expected TextureCompressionAstc refusal, got: {why}"
            );
            let _fallback = VulkanDevice::with_validation(Capabilities::BASE_INSTANCE)
                .expect("fallback VulkanDevice without ASTC must open under validation");
        }
    }
}

#[test]
fn vulkan_mip_render_pass_transitions_base_mip_and_uses_mip_render_area() {
    let Ok(mut dev) = VulkanDevice::with_validation(Capabilities::default()) else {
        eprintln!("NOT RUN: vulkan_mip_render_pass: no Vulkan device");
        return;
    };
    let g = dev.generation();
    let tex = Handle::new(1, g);
    let mip1_view = Handle::new(2, g);
    let multi_view = Handle::new(3, g);

    // 1. Multi-mip view in render pass is refused before reaching Vulkan.
    let bad_multi = Frame {
        bytes: vec![],
        commands: vec![
            Command::CreateMipTexture(
                tex,
                TextureDesc {
                    size: Size {
                        width: 64,
                        height: 64,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
                3,
            ),
            Command::CreateTextureViewMip {
                handle: multi_view,
                texture: tex,
                base_mip: 1,
                mip_count: 2,
            },
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: multi_view,
                    resolve: None,
                    load: ColorLoad::Clear([Scalar::new(0.0); 4]),
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![],
                pass: 0,
            }),
            Command::EndRenderPass,
        ],
    };
    dev.submit(SubmissionId(1), &bad_multi);
    let replies = dev.poll();
    assert!(
        replies
            .iter()
            .any(|r| matches!(&r.body, ReplyBody::Refused(e) if e.command_index == 2)),
        "multi-mip view must be refused: {replies:?}"
    );

    // 2. Oversized 64x64 scissor on 32x32 mip-1 attachment is refused.
    let bad_scissor = Frame {
        bytes: vec![],
        commands: vec![
            Command::CreateMipTexture(
                tex,
                TextureDesc {
                    size: Size {
                        width: 64,
                        height: 64,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
                3,
            ),
            Command::CreateTextureViewMip {
                handle: mip1_view,
                texture: tex,
                base_mip: 1,
                mip_count: 1,
            },
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: mip1_view,
                    resolve: None,
                    load: ColorLoad::Clear([Scalar::new(0.0); 4]),
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![],
                pass: 0,
            }),
            Command::SetScissor(Rect {
                x: 0,
                y: 0,
                width: 64,
                height: 64,
            }),
            Command::EndRenderPass,
        ],
    };
    dev.submit(SubmissionId(2), &bad_scissor);
    let replies = dev.poll();
    assert!(
        replies
            .iter()
            .any(|r| matches!(&r.body, ReplyBody::Refused(e) if e.command_index == 3)),
        "oversized scissor on mip-1 view must be refused: {replies:?}"
    );

    // 3. Valid single-mip render pass on mip 1 (clear + discard, then load mip 1 and read mip 0)
    //    must pass Vulkan validation with zero validation errors and leave mip 0 defined.
    let good = Frame {
        bytes: vec![255u8; 64 * 64 * 4],
        commands: vec![
            Command::CreateMipTexture(
                tex,
                TextureDesc {
                    size: Size {
                        width: 64,
                        height: 64,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT
                        | TextureUsage::COPY_DST
                        | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
                3,
            ),
            Command::WriteTexture(
                tex,
                Rect {
                    x: 0,
                    y: 0,
                    width: 64,
                    height: 64,
                },
                ByteRange {
                    offset: 0,
                    length: 64 * 64 * 4,
                },
                64 * 4,
                0,
            ),
            Command::CreateTextureViewMip {
                handle: mip1_view,
                texture: tex,
                base_mip: 1,
                mip_count: 1,
            },
            // Discard mip 1: must mark mip 1 (NOT mip 0!) undefined.
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: mip1_view,
                    resolve: None,
                    load: ColorLoad::Clear([Scalar::new(1.0); 4]),
                    store: Store::Discard,
                }],
                depth: None,
                reads: vec![],
                pass: 0,
            }),
            Command::SetScissor(Rect {
                x: 0,
                y: 0,
                width: 32,
                height: 32,
            }),
            Command::EndRenderPass,
            // Load mip 1 (triggers define on mip 1 only) and store.
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: mip1_view,
                    resolve: None,
                    load: ColorLoad::Load,
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![],
                pass: 1,
            }),
            Command::EndRenderPass,
            // Read back mip 0: must still be white (255), NOT cleared to 0 by mip-1 discard!
            Command::ReadTexture {
                texture: tex,
                into: 11,
            },
        ],
    };
    dev.submit(SubmissionId(3), &good);
    let mut readback = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while readback.is_none() {
        for reply in dev.poll() {
            match reply.body {
                ReplyBody::Readback { id: 11, bytes, .. } => readback = Some(bytes),
                ReplyBody::Refused(e) => panic!("unexpected refusal: {e:?}"),
                ReplyBody::Fault { reason, .. } => panic!("unexpected fault: {reason}"),
                ReplyBody::DeviceLost { .. } => panic!("unexpected device loss"),
                _ => {}
            }
        }
        if readback.is_none() {
            assert!(Instant::now() < deadline, "timed out waiting for readback");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let bytes = readback.unwrap();
    assert_eq!(
        &bytes[..4],
        &[255, 255, 255, 255],
        "discarding mip 1 must not zero mip 0"
    );
    let messages = dev
        .close_with_validation_messages()
        .expect("clean Vulkan validation teardown");
    assert!(
        messages.is_empty(),
        "unexpected Vulkan validation messages: {messages:?}"
    );
}
