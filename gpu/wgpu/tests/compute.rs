//! Headless GPU compute acceptance tests on `exact-gpu-wgpu` (LLP 1187.002).
#![cfg(not(target_arch = "wasm32"))]

use exact_gpu_device::*;
use exact_gpu_wgpu::WgpuDevice;

fn push_bytes(frame: &mut Frame, bytes: &[u8]) -> ByteRange {
    let offset = frame.bytes.len() as u32;
    frame.bytes.extend_from_slice(bytes);
    ByteRange {
        offset,
        length: bytes.len() as u32,
    }
}

fn h<K>(i: u32) -> Handle<K> {
    Handle::new(i, 1)
}

#[test]
fn compute_storage_buffer_mip_view_and_read_buffer_end_to_end() {
    let Ok(mut dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        eprintln!(
            "NOT RUN: compute_storage_buffer_mip_view_and_read_buffer_end_to_end: no adapter"
        );
        return;
    };

    // WGSL compute shader: doubles 4 u32 values in RW storage buffer AND downsamples 2x2 R32Float mip 0 -> 1x1 mip 1 via min!
    let wgsl_src = r#"
@group(0) @binding(0) var<storage, read_write> data: array<u32>;
@group(0) @binding(1) var src_mip: texture_2d<f32>;
@group(0) @binding(2) var dst_mip: texture_storage_2d<r32float, write>;

@compute @workgroup_size(4)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x < 4u) {
        data[gid.x] = data[gid.x] * 3u + gid.x;
    }
    if (gid.x == 0u) {
        let d00 = textureLoad(src_mip, vec2<i32>(0, 0), 0).r;
        let d10 = textureLoad(src_mip, vec2<i32>(1, 0), 0).r;
        let d01 = textureLoad(src_mip, vec2<i32>(0, 1), 0).r;
        let d11 = textureLoad(src_mip, vec2<i32>(1, 1), 0).r;
        let m = min(min(d00, d10), min(d01, d11));
        textureStore(dst_mip, vec2<i32>(0, 0), vec4<f32>(m, 0.0, 0.0, 1.0));
    }
}
"#;

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let wgsl = push_bytes(&mut frame, wgsl_src.as_bytes());
    let entry = push_bytes(&mut frame, b"main");
    let init_u32: Vec<u8> = [10u32, 20, 30, 40]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let init_buf_range = push_bytes(&mut frame, &init_u32);
    let init_f32: Vec<u8> = [0.8_f32, 0.3, 0.9, 0.5]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let init_tex_range = push_bytes(&mut frame, &init_f32);
    let indirect_args: Vec<u8> = [1u32, 1, 1].iter().flat_map(|v| v.to_le_bytes()).collect();
    let indirect_range = push_bytes(&mut frame, &indirect_args);

    frame.commands.extend([
        Command::CreateBuffer(
            h(0),
            BufferDesc {
                size: 16,
                usage: BufferUsage::STORAGE | BufferUsage::COPY_DST | BufferUsage::COPY_SRC,
            },
        ),
        Command::WriteBuffer {
            buffer: h(0),
            offset: 0,
            bytes: init_buf_range,
        },
        Command::CreateBuffer(
            h(1),
            BufferDesc {
                size: 12,
                usage: BufferUsage::INDIRECT | BufferUsage::COPY_DST,
            },
        ),
        Command::WriteBuffer {
            buffer: h(1),
            offset: 0,
            bytes: indirect_range,
        },
        Command::CreateMipTexture(
            h(0),
            TextureDesc {
                size: Size {
                    width: 2,
                    height: 2,
                },
                format: Format::R32Float,
                usage: TextureUsage::COPY_DST
                    | TextureUsage::TEXTURE_BINDING
                    | TextureUsage::STORAGE_BINDING,
                samples: SampleCount::One,
                layers: 0,
            },
            2,
        ),
        Command::WriteTextureMip(
            h(0),
            Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            init_tex_range,
            8,
            0,
            0,
        ),
        Command::CreateTextureViewMip {
            handle: h(0),
            texture: h(0),
            base_mip: 0,
            mip_count: 1,
        },
        Command::CreateTextureViewMip {
            handle: h(1),
            texture: h(0),
            base_mip: 1,
            mip_count: 1,
        },
        Command::CreateShaderModule(h(0), wgsl, Capabilities::default()),
        Command::CreateBindGroupLayout(
            h(0),
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageReadWrite,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteR32Float,
                },
            ],
        ),
        Command::CreateBindGroup(
            h(0),
            h(0),
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(h(0), 0, 16),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(h(0)),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Texture(h(1)),
                },
            ],
        ),
        Command::CreatePipelineLayout(h(0), vec![h(0)]),
        Command::CreateComputePipeline(
            h(0),
            ComputePipelineDesc {
                layout: h(0),
                shader: h(0),
                entry,
            },
        ),
        Command::BeginComputePass(ComputePassDesc {
            reads: vec![h(0)],
            writes: vec![h(1)],
            pass: 1,
        }),
        Command::SetComputePipeline(h(0)),
        Command::SetComputeBindGroup(0, h(0)),
        Command::DispatchWorkgroupsIndirect(h(1), 0),
        Command::EndComputePass,
        Command::ReadBuffer {
            buffer: h(0),
            offset: 0,
            size: 16,
            into: 42,
        },
    ]);

    dev.submit(SubmissionId(1), &frame);
    let mut got_bytes = None;
    for _ in 0..10_000 {
        for reply in dev.poll() {
            match reply.body {
                ReplyBody::BufferReadback { id: 42, bytes } => got_bytes = Some(bytes),
                ReplyBody::Refused(r) => panic!("refused cmd {}: {}", r.command_index, r.reason),
                ReplyBody::Fault { reason, .. } => panic!("fault: {reason}"),
                _ => {}
            }
        }
        if got_bytes.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let bytes = got_bytes.expect("BufferReadback reply");
    let vals: Vec<u32> = bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    assert_eq!(vals, vec![30, 61, 92, 123]);
}

#[test]
fn wgpu_array_mip_view_binds_as_texture_array_without_validation_error() {
    let Ok(mut dev) = pollster::block_on(WgpuDevice::new(Capabilities::default())) else {
        eprintln!("NOT RUN: wgpu_array_mip_view_binds_as_texture_array: no adapter");
        return;
    };

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let wgsl = push_bytes(
        &mut frame,
        br#"
@group(0) @binding(0) var arr_mip: texture_2d_array<f32>;
@group(0) @binding(1) var<storage, read_write> out_px: array<u32>;

@compute @workgroup_size(1)
fn main() {
    let c = textureLoad(arr_mip, vec2<i32>(0, 0), 0, 0);
    out_px[0] = u32(round(c.r * 255.0));
}
"#,
    );
    let entry = push_bytes(&mut frame, b"main");
    let mip1_red = push_bytes(&mut frame, &[200u8, 0, 0, 255]);

    frame.commands.extend([
        Command::CreateMipTexture(
            h(0),
            TextureDesc {
                size: Size {
                    width: 2,
                    height: 2,
                },
                format: Format::Rgba8Unorm,
                usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                samples: SampleCount::One,
                layers: 1,
            },
            2,
        ),
        Command::WriteTextureMip(
            h(0),
            Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            mip1_red,
            4,
            0,
            1,
        ),
        Command::CreateTextureViewMip {
            handle: h(0),
            texture: h(0),
            base_mip: 1,
            mip_count: 1,
        },
        Command::CreateBuffer(
            h(0),
            BufferDesc {
                size: 4,
                usage: BufferUsage::STORAGE | BufferUsage::COPY_SRC,
            },
        ),
        Command::CreateShaderModule(h(0), wgsl, Capabilities::default()),
        Command::CreateBindGroupLayout(
            h(0),
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureArray,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageReadWrite,
                },
            ],
        ),
        Command::CreateBindGroup(
            h(0),
            h(0),
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Texture(h(0)),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Buffer(h(0), 0, 4),
                },
            ],
        ),
        Command::CreatePipelineLayout(h(0), vec![h(0)]),
        Command::CreateComputePipeline(
            h(0),
            ComputePipelineDesc {
                layout: h(0),
                shader: h(0),
                entry,
            },
        ),
        Command::BeginComputePass(ComputePassDesc {
            reads: vec![h(0)],
            writes: vec![],
            pass: 1,
        }),
        Command::SetComputePipeline(h(0)),
        Command::SetComputeBindGroup(0, h(0)),
        Command::DispatchWorkgroups(1, 1, 1),
        Command::EndComputePass,
        Command::ReadBuffer {
            buffer: h(0),
            offset: 0,
            size: 4,
            into: 77,
        },
    ]);

    dev.submit(SubmissionId(1), &frame);
    let mut got = None;
    for _ in 0..10_000 {
        for reply in dev.poll() {
            match reply.body {
                ReplyBody::BufferReadback { id: 77, bytes } => got = Some(bytes),
                ReplyBody::Refused(r) => panic!("refused cmd {}: {}", r.command_index, r.reason),
                ReplyBody::Fault { reason, .. } => panic!("fault: {reason}"),
                _ => {}
            }
        }
        if got.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let bytes = got.expect("BufferReadback");
    assert_eq!(
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        200
    );
}
