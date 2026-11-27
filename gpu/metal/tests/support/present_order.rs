use super::{bake, modes, replay};
use exact_gpu_device::*;
use exact_gpu_metal::{MetalDevice, MetalSurfaceConfig};
use exact_gpu_wgpu::{WgpuDevice, WgpuShaderSource};
use objc2::runtime::ProtocolObject;
use objc2_metal::*;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};

const SURFACE: SurfaceId = SurfaceId(0);
const FORMAT: Format = Format::Bgra8Unorm;

fn fixture(side: u32, samples: SampleCount, texture: Handle<Texture>) -> Frame {
    let size = Size {
        width: side,
        height: side,
    };
    let mut f = modes::frame(samples, false, false);
    for cmd in &mut f.commands {
        match cmd {
            Command::CreateTexture(_, d) => {
                d.format = FORMAT;
                d.size = size;
            }
            Command::CreateRenderPipeline(_, d) => d.targets[0].format = FORMAT,
            _ => {}
        }
    }
    let draw = f
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(_)))
        .unwrap();
    let Command::BeginRenderPass(mut blue) = f.commands[draw].clone() else {
        unreachable!()
    };
    blue.pass = 1;
    f.commands.splice(
        draw..draw,
        [
            Command::BeginRenderPass(blue),
            Command::EndRenderPass,
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture,
                },
            },
        ],
    );
    f
}

fn read(replies: &[Reply], id: ReadbackId) -> &[u8] {
    replies
        .iter()
        .find_map(|r| match &r.body {
            ReplyBody::Readback { id: n, bytes, .. } if *n == id => Some(bytes.as_slice()),
            _ => None,
        })
        .expect("readback")
}

fn drawable_pixels(texture: &ProtocolObject<dyn MTLTexture>, side: u32) -> Vec<u8> {
    let row = side as usize * 4;
    let pitch = row.next_multiple_of(256);
    let queue = texture.device().newCommandQueue().unwrap();
    let command = queue.commandBuffer().unwrap();
    let bytes = pitch * side as usize;
    let buffer = texture
        .device()
        .newBufferWithLength_options(bytes, MTLResourceOptions::StorageModeShared)
        .unwrap();
    let encoder = command.blitCommandEncoder().unwrap();
    // The source is the retained drawable after the prior frame's completion,
    // and the destination has one aligned row per source row.
    unsafe {
        encoder.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
            texture, 0, 0, MTLOrigin { x: 0, y: 0, z: 0 },
            MTLSize { width: side as usize, height: side as usize, depth: 1 },
            &buffer, 0, pitch, 0,
        );
    }
    encoder.endEncoding();
    command.commit();
    command.waitUntilCompleted();
    assert_eq!(command.status(), MTLCommandBufferStatus::Completed);
    // GPU completion makes the entire shared destination readable.
    let base = buffer.contents().as_ptr().cast::<u8>();
    let mut pixels = Vec::with_capacity(row * side as usize);
    for y in 0..side as usize {
        // SAFETY: The completed copy initialized this row, excluding padding.
        pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(y * pitch), row) });
    }
    pixels
}

fn compare(side: u32, samples: SampleCount, late: bool) {
    let texture = Handle::new(u32::from(samples != SampleCount::One), 1);
    let recording = bake(&[fixture(side, samples, texture)]);
    let mut native_frame = recording.frames[0].clone();
    let present = native_frame
        .commands
        .iter()
        .position(|c| matches!(c, Command::Present { .. }))
        .unwrap();
    let mut reference_frame = native_frame.clone();
    // The headless reference has no layer. Read its presented source at the
    // command, not at the end of the frame, as its native surface blit would.
    reference_frame
        .commands
        .insert(present, Command::ReadTexture { texture, into: 1 });
    let mut reference =
        pollster::block_on(WgpuDevice::new_native_comparison(Default::default())).unwrap();
    reference
        .attach(
            SURFACE,
            texture,
            Size {
                width: side,
                height: side,
            },
        )
        .unwrap();
    reference
        .register_shaders(
            recording
                .sources
                .into_iter()
                .map(|source| WgpuShaderSource {
                    wgsl: source.wgsl,
                    reflection: source.reflection,
                })
                .collect(),
        )
        .unwrap();
    let expected = replay(&mut reference, &[reference_frame]);
    assert_eq!(reference.presented(), Some(texture));
    assert_eq!(
        read(&expected, 1),
        [255, 0, 0, 255].repeat((side * side) as usize)
    );
    assert_eq!(
        read(&expected, 0),
        [0, 0, 255, 255].repeat((side * side) as usize)
    );

    if late {
        let command = native_frame.commands.remove(present);
        native_frame.commands.push(command);
    }
    let layer = CAMetalLayer::new();
    layer.setDrawableSize(objc2_core_foundation::CGSize::new(side.into(), side.into()));
    let mut native = MetalDevice::new(Default::default()).unwrap();
    native.register_shaders(recording.metal_variants).unwrap();
    native
        .attach_metal_layer(
            SURFACE,
            layer.clone(),
            MetalSurfaceConfig {
                width: side,
                height: side,
                format: FORMAT,
                allows_next_drawable_timeout: true,
            },
        )
        .unwrap();
    let drawable = layer.nextDrawable().expect("headless layer drawable");
    let drawable_texture = drawable.texture();
    native
        .supply_next_drawable(SURFACE, drawable.clone())
        .unwrap();
    let actual = replay(&mut native, std::slice::from_ref(&native_frame));
    assert!(
        !actual
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
    );
    assert_eq!(read(&actual, 0), read(&expected, 0));
    let pixels = drawable_pixels(&drawable_texture, side);
    let mismatches = pixels
        .iter()
        .zip(read(&expected, 1))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(mismatches, 0, "differing bytes in presented image");
    drop(drawable);
    let begin = native_frame
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(_)))
        .unwrap();
    native_frame.commands.drain(..begin);
    native_frame.commands.pop(); // the final readback would itself allocate a buffer
    #[cfg(debug_assertions)]
    native.reset_counters();
    let start = std::time::Instant::now();
    let drawn = replay(&mut native, &[native_frame]);
    assert!(drawn.iter().any(|r| matches!(r.body, ReplyBody::Committed)));
    assert!(
        !drawn
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
    );
    #[cfg(debug_assertions)]
    {
        assert_eq!(native.counters().allocations, 0);
        assert_eq!(native.counters().presents, 1);
        assert_eq!(native.counters().command_buffers_committed, 1);
    }
    eprintln!(
        "{side}×{side} reused present snapshot in {:?}",
        start.elapsed()
    );
}

#[test]
fn present_before_draw_snapshots_command_position() {
    for side in [8, 64] {
        compare(side, SampleCount::One, false);
    }
}

#[test]
#[should_panic(expected = "differing bytes in presented image")]
fn seeded_present_at_end_fails_the_pixel_oracle() {
    compare(64, SampleCount::One, true);
}

#[test]
fn present_before_resolve_snapshots_command_position() {
    for side in [8, 64] {
        compare(side, SampleCount::Four, false);
    }
}
