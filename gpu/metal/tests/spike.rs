#![cfg(any(target_os = "macos", target_env = "sim"))]
mod support;
use exact_gpu_bake::rewrite_frames;
use exact_gpu_device::*;
use exact_gpu_manifest::MetalMathMode;
use exact_gpu_metal::MetalDevice;
use exact_gpu_web_fixture::scene;
use support::{assert_byte_equal_with_wgpu, replay};
fn device() -> MetalDevice {
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    d.attach_surface(SurfaceId(0));
    d
}
fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}
#[cfg(debug_assertions)]
fn create(i: u32) -> Command {
    Command::CreateBuffer(
        Handle::new(i, 1),
        BufferDesc {
            size: 65536,
            usage: BufferUsage::COPY_DST,
        },
    )
}
fn upload(i: u32) -> Frame {
    Frame {
        commands: vec![Command::WriteBuffer {
            buffer: Handle::new(i, 1),
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: 65536,
            },
        }],
        bytes: vec![42; 65536],
    }
}
fn refused(d: &mut MetalDevice, f: &Frame) -> Refusal {
    d.submit(SubmissionId(19), f);
    let r = d.poll();
    assert_eq!(r.len(), 1);
    let ReplyBody::Refused(v) = &r[0].body else {
        panic!("{r:?}")
    };
    v.clone()
}
#[test]
fn wgsl_shader_is_refused_before_encoding() {
    let mut d = device();
    #[cfg(debug_assertions)]
    let before = d.counters();
    assert!(refused(&mut d, &scene(1)).reason.contains("exact-gpu-bake"));
    #[cfg(debug_assertions)]
    assert_eq!(d.counters(), before);
    assert!(
        refused(
            &mut d,
            &frame(vec![Command::CreateRenderPipeline(
                Handle::new(0, 1),
                PipelineDesc {
                    layout: Handle::new(0, 1),
                    shader: Handle::new(0, 1),
                    vertex_entry: ByteRange {
                        offset: 0,
                        length: 0,
                    },
                    fragment_entry: None,
                    vertices: vec![],
                    targets: vec![
                        ColorTarget {
                            format: Format::Rgba8Unorm,
                            blend: None,
                            write_mask: 15,
                        };
                        9
                    ],
                    depth: None,
                    topology: Topology::TriangleList,
                    strip_index: None,
                    samples: SampleCount::One,
                    cull: Cull::None,
                    front: FrontFace::Ccw,
                },
            )])
        )
        .reason
        .contains("target limit")
    );
    assert!(refused(&mut d, &upload(99)).reason.contains("unknown"));
    replay(&mut d, &[frame(vec![])]);
    #[cfg(debug_assertions)]
    assert_eq!(d.counters(), before);
}
#[cfg(debug_assertions)]
#[test]
fn creation_failure_rolls_back_without_encoding() {
    let mut d = device();
    let f = frame(vec![create(0), create(1)]);
    d.fail_nth_allocation(2);
    assert_eq!(refused(&mut d, &f).command_index, 1);
    assert!(d.failed_buffer_released());
    assert_eq!(d.counters().allocations, 1);
    assert_eq!(d.counters().command_buffers_created, 0);
    assert_eq!(d.counters().command_buffers_committed, 0);
    assert!(refused(&mut d, &upload(0)).reason.contains("unknown"));
    replay(&mut d, &[f, upload(1)]);
}
#[cfg(debug_assertions)]
#[test]
fn held_completion_blocks_retirement_and_belt_reuse() {
    let mut d = device();
    replay(&mut d, &[frame(vec![create(0), create(1)])]);
    d.hold_completion_at(Some(0));
    replay(
        &mut d,
        &[
            upload(0),
            frame(vec![Command::Destroy(Kind::Buffer, Handle::new(0, 1))]),
            upload(1),
            upload(1),
        ],
    );
    assert_eq!(d.counters().staging_allocations, 3);
    assert_eq!(d.counters().objects_retired, 0);
    d.hold_completion_at(None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while d.counters().objects_retired == 0 {
        d.poll();
        assert!(std::time::Instant::now() < deadline);
    }
    replay(&mut d, &[upload(1)]);
    assert_eq!(d.counters().objects_retired, 1);
    assert_eq!(d.counters().staging_allocations, 3);
}
#[test]
fn simulated_device_loss_and_recovery_reproduces_bytes() {
    let mut d = device();
    let recording = |g| {
        rewrite_frames(
            &[scene(g)],
            exact_gpu_metal::target(),
            MetalMathMode::DefaultFast,
        )
        .unwrap()
    };
    let first = recording(1);
    d.register_shaders(first.metal_variants).unwrap();
    let image = |r: Vec<Reply>| {
        r.into_iter()
            .find_map(|r| {
                if let ReplyBody::Readback { bytes, .. } = r.body {
                    Some(bytes)
                } else {
                    None
                }
            })
            .unwrap()
    };
    let original = image(replay(&mut d, &first.frames));
    d.lose_device();
    assert!(matches!(
        d.poll()[0].body,
        ReplyBody::DeviceLost { generation: 1 }
    ));
    assert_eq!(d.generation(), 1);
    assert!(
        refused(&mut d, &first.frames[0])
            .reason
            .contains("device lost")
    );
    d.recover_device().unwrap();
    assert_eq!(d.generation(), 2);
    assert!(
        refused(&mut d, &first.frames[0])
            .reason
            .contains("stale generation")
    );
    assert_eq!(image(replay(&mut d, &recording(2).frames)), original);
}
#[test]
fn eager_zero_init_unwritten_and_partial_write() {
    let h = Handle::new(0, 1);
    let f = Frame {
        commands: vec![
            Command::CreateTexture(
                h,
                TextureDesc {
                    size: Size {
                        width: 5,
                        height: 4,
                    },
                    format: Format::R8Unorm,
                    usage: TextureUsage::COPY_SRC | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::ReadTexture {
                texture: h,
                into: 1,
            },
            Command::WriteTexture(
                h,
                Rect {
                    x: 1,
                    y: 1,
                    width: 3,
                    height: 2,
                },
                ByteRange {
                    offset: 0,
                    length: 6,
                },
                3,
                0,
            ),
            Command::ReadTexture {
                texture: h,
                into: 2,
            },
        ],
        bytes: vec![1, 2, 3, 4, 5, 6],
    };
    let images = assert_byte_equal_with_wgpu(&[f]);
    assert_eq!(
        images,
        [
            vec![0; 20],
            vec![0, 0, 0, 0, 0, 0, 1, 2, 3, 0, 0, 4, 5, 6, 0, 0, 0, 0, 0, 0]
        ]
    );
    let mut f = scene(1);
    // Keep placement intact and expose the unwritten uniform as the fragment color.
    let shader = f
        .commands
        .iter_mut()
        .find_map(|c| {
            if let Command::CreateShaderModule(_, r, _) = c {
                Some(r)
            } else {
                None
            }
        })
        .unwrap();
    let source = std::str::from_utf8(
        &f.bytes[shader.offset as usize..(shader.offset + shader.length) as usize],
    )
    .unwrap()
    .replace("* uniforms.scale.xy", "")
    .replace("out.color = color", "out.color = uniforms.scale");
    *shader = ByteRange {
        offset: f.bytes.len() as u32,
        length: source.len() as u32,
    };
    f.bytes.extend_from_slice(source.as_bytes());
    f.commands
        .retain(|c| !matches!(c,Command::WriteBuffer{buffer,..} if buffer.index==2));
    let image = &assert_byte_equal_with_wgpu(&[f])[0];
    assert_eq!(
        image.chunks_exact(4).filter(|p| *p == [0; 4]).count(),
        12800
    );
}
#[test]
fn pulled_indexed_draw_with_oob_index_clamps_safely() {
    let mut f = scene(1);
    let index = Handle::new(9, 1);
    let offset = f.bytes.len() as u32;
    f.bytes.extend(
        [0u16, 1, 2, 3, 4, 999]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    f.commands.splice(
        0..0,
        [
            Command::CreateBuffer(
                index,
                BufferDesc {
                    size: 12,
                    usage: BufferUsage::INDEX | BufferUsage::COPY_DST,
                },
            ),
            Command::WriteBuffer {
                buffer: index,
                offset: 0,
                bytes: ByteRange { offset, length: 12 },
            },
        ],
    );
    let pos = f
        .commands
        .iter()
        .position(|c| matches!(c, Command::Draw(..)))
        .unwrap();
    f.commands.splice(
        pos..pos + 1,
        [
            Command::SetIndexBuffer(index, IndexFormat::Uint16, 0, 12),
            Command::DrawIndexed(Span { start: 0, end: 6 }, 0, Span { start: 0, end: 100 }),
        ],
    );
    let pixels = &assert_byte_equal_with_wgpu(&[f])[0];
    let green = pixels
        .chunks_exact(4)
        .filter(|p| *p == [0, 255, 0, 255])
        .count();
    assert!(green > 0 && green < 3200);
}

#[test]
fn reflected_buffer_minimum_is_refused_before_native_creation() {
    let mut rec = support::bake(&[scene(1)]);
    let mut d = device();
    d.register_shaders(rec.metal_variants).unwrap();
    let f = &mut rec.frames[0];
    for c in &mut f.commands {
        if let Command::CreateBindGroup(_, _, bindings) = c
            && let BindingResource::Buffer(_, _, size) = &mut bindings[0].resource
        {
            *size = 4;
        }
    }
    #[cfg(debug_assertions)]
    let before = d.counters();
    assert!(
        refused(&mut d, f)
            .reason
            .contains("shader binding too small")
    );
    #[cfg(debug_assertions)]
    assert_eq!(before, d.counters());
}
