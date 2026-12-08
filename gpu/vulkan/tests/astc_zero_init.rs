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
