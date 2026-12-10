#![cfg(any(target_os = "macos", target_env = "sim"))]
//! Safe, slice-bounded `Command::DrawIndexedIndirect` parity, bounds, W1 seeded
//! clamp-bypass, and steady-frame zero-allocation tests (LLP 1187 D2, LLP 1236 O1).
#[allow(dead_code)]
mod support;
use exact_gpu_device::*;
use exact_gpu_metal::MetalDevice;
use support::{bake, parity_with_caps, replay};

struct FrameBuilder {
    commands: Vec<Command>,
    bytes: Vec<u8>,
}

impl FrameBuilder {
    fn new() -> Self {
        Self {
            commands: Vec::new(),
            bytes: Vec::new(),
        }
    }

    fn push_bytes(&mut self, data: &[u8]) -> ByteRange {
        let offset = self.bytes.len() as u32;
        self.bytes.extend_from_slice(data);
        ByteRange {
            offset,
            length: data.len() as u32,
        }
    }

    fn build(self) -> Frame {
        Frame {
            commands: self.commands,
            bytes: self.bytes,
        }
    }
}

fn push_u32s(fb: &mut FrameBuilder, words: &[u32]) -> ByteRange {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    fb.push_bytes(&bytes)
}

fn push_indirect_args(fb: &mut FrameBuilder, draws: &[(u32, u32, u32, i32, u32)]) -> ByteRange {
    let mut bytes = Vec::with_capacity(draws.len() * 20);
    for &(index_count, instance_count, first_index, base_vertex, first_instance) in draws {
        bytes.extend_from_slice(&index_count.to_le_bytes());
        bytes.extend_from_slice(&instance_count.to_le_bytes());
        bytes.extend_from_slice(&first_index.to_le_bytes());
        bytes.extend_from_slice(&base_vertex.to_le_bytes());
        bytes.extend_from_slice(&first_instance.to_le_bytes());
    }
    fb.push_bytes(&bytes)
}

fn push_f32s(fb: &mut FrameBuilder, floats: &[f32]) -> ByteRange {
    let bytes: Vec<u8> = floats.iter().flat_map(|f| f.to_le_bytes()).collect();
    fb.push_bytes(&bytes)
}

fn indirect_caps() -> Option<Capabilities> {
    let supported = MetalDevice::supported_capabilities().expect("probe capabilities");
    supported
        .contains(Capabilities::INDIRECT_FIRST_INSTANCE)
        .then_some(Capabilities::INDIRECT_FIRST_INSTANCE)
}

const VERTEX_COLOR_WGSL: &str = "
struct Out {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
};

@vertex fn vs(
    @location(0) pos: vec2f,
    @location(1) color: vec4f,
    @location(2) shift: vec2f,
) -> Out {
    var o: Out;
    o.pos = vec4f(pos + shift, 0.0, 1.0);
    o.color = color;
    return o;
}

@fragment fn fs(@location(0) color: vec4f) -> @location(0) vec4f {
    return color;
}
";

fn vertex_layouts() -> Vec<VertexLayout> {
    vec![
        VertexLayout {
            stride: 24,
            step: VertexStep::Vertex,
            attributes: vec![
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: 0,
                    location: 0,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x4,
                    offset: 8,
                    location: 1,
                },
            ],
        },
        VertexLayout {
            stride: 8,
            step: VertexStep::Instance,
            attributes: vec![VertexAttribute {
                format: VertexFormat::Float32x2,
                offset: 0,
                location: 2,
            }],
        },
    ]
}

fn count_color(pixels: &[u8], color: [u8; 4]) -> usize {
    pixels.chunks_exact(4).filter(|p| *p == color).count()
}

#[cfg(debug_assertions)]
fn readback_bytes(replies: &[Reply], id: ReadbackId) -> Vec<u8> {
    replies
        .iter()
        .find_map(|r| match &r.body {
            ReplyBody::Readback { id: got, bytes, .. } if *got == id => Some(bytes.clone()),
            _ => None,
        })
        .expect("expected texture readback")
}

/// Builds a frame testing valid `DrawIndexedIndirect` with nonzero `firstIndex`,
/// nonzero `baseVertex`, nonzero `firstInstance`, and nonzero `SetIndexBuffer`
/// offset for either `Uint16` or `Uint32` indices.
fn valid_indirect_frame(format: IndexFormat) -> Frame {
    let mut fb = FrameBuilder::new();
    let wgsl = fb.push_bytes(VERTEX_COLOR_WGSL.as_bytes());
    let vs = fb.push_bytes(b"vs");
    let fs = fb.push_bytes(b"fs");

    // 2 dummy vertices (indices 0, 1) + 3 green vertices (indices 2, 3, 4) in left half,
    // shifted right by instance 2's shift = (+0.5, 0.0) into the center-right band.
    let vertices: [f32; 5 * 6] = [
        // v0, v1: red decoys (must NOT be used when baseVertex = 2)
        -1.0, -1.0, 1.0, 0.0, 0.0, 1.0, //
        1.0, -1.0, 1.0, 0.0, 0.0, 1.0, //
        // v2, v3, v4: green triangle in x in [-0.75, -0.25], y in [-0.5, 0.5]
        -0.75, -0.5, 0.0, 1.0, 0.0, 1.0, //
        -0.25, -0.5, 0.0, 1.0, 0.0, 1.0, //
        -0.5, 0.5, 0.0, 1.0, 0.0, 1.0, //
    ];
    let v_range = push_f32s(&mut fb, &vertices);

    // 4 instance shifts; firstInstance = 2 selects (+0.75, 0.0) and (+0.25, 0.25)
    let instances: [f32; 4 * 2] = [
        -2.0, -2.0, // inst 0 (offscreen)
        -2.0, -2.0, // inst 1 (offscreen)
        0.75, 0.0, // inst 2 -> shifts green triangle to x in [0.0, 0.5]
        0.25, 0.25, // inst 3 -> shifts green triangle to x in [-0.5, 0.0], y in [-0.25, 0.75]
    ];
    let inst_range = push_f32s(&mut fb, &instances);

    // Nonzero SetIndexBuffer offset (8 bytes) + nonzero firstIndex (2):
    // First 8 bytes are decoy padding; slice starts at byte 8.
    // Within the slice: 2 decoy indices, then [0, 1, 2] (+ baseVertex 2 => v2, v3, v4).
    let (idx_bytes, idx_offset, idx_slice_size) = match format {
        IndexFormat::Uint16 => {
            let raw: Vec<u8> = [99u16, 99, 99, 99, 88, 88, 0, 1, 2, 77]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect();
            (fb.push_bytes(&raw), 8u64, 12u64)
        }
        IndexFormat::Uint32 => {
            let raw: Vec<u8> = [99u32, 99, 88, 88, 0, 1, 2, 77]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect();
            (fb.push_bytes(&raw), 8u64, 24u64)
        }
    };

    // Indirect args at byte offset 4 (4-byte aligned, nonzero):
    // indexCount = 3, instanceCount = 2, firstIndex = 2, baseVertex = 2, firstInstance = 2.
    let mut ind_raw = vec![0u8; 4];
    for word in [3u32, 2, 2, 2i32 as u32, 2] {
        ind_raw.extend_from_slice(&word.to_le_bytes());
    }
    let ind_range = fb.push_bytes(&ind_raw);

    let tex = Handle::new(0, 1);
    let view = Handle::new(0, 1);
    let vb = Handle::new(0, 1);
    let ib_inst = Handle::new(1, 1);
    let idx_buf = Handle::new(2, 1);
    let ind_buf = Handle::new(3, 1);
    let shader = Handle::new(0, 1);
    let pl = Handle::new(0, 1);
    let pipe = Handle::new(0, 1);

    fb.commands.extend([
        Command::CreateTexture(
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
        ),
        Command::CreateTextureView(view, tex),
        Command::CreateBuffer(
            vb,
            BufferDesc {
                size: (vertices.len() * 4) as u64,
                usage: BufferUsage::VERTEX | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateBuffer(
            ib_inst,
            BufferDesc {
                size: (instances.len() * 4) as u64,
                usage: BufferUsage::VERTEX | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateBuffer(
            idx_buf,
            BufferDesc {
                size: idx_bytes.length as u64,
                usage: BufferUsage::INDEX | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateBuffer(
            ind_buf,
            BufferDesc {
                size: ind_range.length as u64,
                usage: BufferUsage::INDIRECT | BufferUsage::COPY_DST,
            },
        ),
        Command::WriteBuffer {
            buffer: vb,
            offset: 0,
            bytes: v_range,
        },
        Command::WriteBuffer {
            buffer: ib_inst,
            offset: 0,
            bytes: inst_range,
        },
        Command::WriteBuffer {
            buffer: idx_buf,
            offset: 0,
            bytes: idx_bytes,
        },
        Command::WriteBuffer {
            buffer: ind_buf,
            offset: 0,
            bytes: ind_range,
        },
        Command::CreateShaderModule(shader, wgsl, Capabilities::default()),
        Command::CreatePipelineLayout(pl, vec![]),
        Command::CreateRenderPipeline(
            pipe,
            PipelineDesc {
                layout: pl,
                shader,
                vertex_entry: vs,
                fragment_entry: Some(fs),
                vertices: vertex_layouts(),
                targets: vec![ColorTarget {
                    format: Format::Rgba8Unorm,
                    blend: None,
                    write_mask: 15,
                }],
                depth: None,
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ),
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view,
                resolve: None,
                load: ColorLoad::Clear([
                    Scalar::new(0.0),
                    Scalar::new(0.0),
                    Scalar::new(0.0),
                    Scalar::new(1.0),
                ]),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![],
            pass: 1,
        }),
        Command::SetPipeline(pipe),
        Command::SetVertexBuffer(0, vb, 0, (vertices.len() * 4) as u64),
        Command::SetVertexBuffer(1, ib_inst, 0, (instances.len() * 4) as u64),
        Command::SetIndexBuffer(idx_buf, format, idx_offset, idx_slice_size),
        Command::DrawIndexedIndirect(ind_buf, 4),
        Command::EndRenderPass,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    ]);
    fb.build()
}

#[test]
fn parity_valid_indexed_indirect_u16_and_u32_with_offsets_and_base() {
    let Some(caps) = indirect_caps() else {
        return;
    };
    for format in [IndexFormat::Uint16, IndexFormat::Uint32] {
        let pixels = &parity_with_caps(&[valid_indirect_frame(format)], caps)[0];
        let green = count_color(pixels, [0, 255, 0, 255]);
        let red = count_color(pixels, [255, 0, 0, 255]);
        assert!(
            green > 200,
            "{format:?}: expected green pixels, got {green}"
        );
        assert_eq!(red, 0, "{format:?}: decoy red vertices must not draw");
    }
}

#[test]
fn parity_compute_written_indexed_indirect_buffer() {
    let Some(caps) = indirect_caps() else {
        return;
    };
    let compute_wgsl = "
@group(0) @binding(0) var<storage, read_write> args: array<u32>;
@compute @workgroup_size(1, 1, 1)
fn write_args() {
    args[0] = 3u; // indexCount
    args[1] = 1u; // instanceCount
    args[2] = 0u; // firstIndex
    args[3] = 0u; // baseVertex
    args[4] = 0u; // firstInstance
}
";
    let render_wgsl = "
struct Out {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
};
@vertex fn vs(@location(0) pos: vec2f) -> Out {
    var o: Out;
    o.pos = vec4f(pos, 0.0, 1.0);
    o.color = vec4f(0.0, 0.0, 1.0, 1.0);
    return o;
}
@fragment fn fs(@location(0) color: vec4f) -> @location(0) vec4f {
    return color;
}
";
    let mut fb = FrameBuilder::new();
    let comp_src = fb.push_bytes(compute_wgsl.as_bytes());
    let comp_entry = fb.push_bytes(b"write_args");
    let rend_src = fb.push_bytes(render_wgsl.as_bytes());
    let vs = fb.push_bytes(b"vs");
    let fs = fb.push_bytes(b"fs");
    let verts = push_f32s(&mut fb, &[-0.5, -0.5, 0.5, -0.5, 0.0, 0.5]);
    let indices = push_u32s(&mut fb, &[0, 1, 2]);

    let tex = Handle::new(0, 1);
    let view = Handle::new(0, 1);
    let vb = Handle::new(0, 1);
    let ib = Handle::new(1, 1);
    let ind_buf = Handle::new(2, 1);
    let sh_comp = Handle::new(0, 1);
    let sh_rend = Handle::new(1, 1);
    let bgl = Handle::new(0, 1);
    let bg = Handle::new(0, 1);
    let pl_comp = Handle::new(0, 1);
    let pl_rend = Handle::new(1, 1);
    let cp = Handle::new(0, 1);
    let rp = Handle::new(0, 1);

    fb.commands.extend([
        Command::CreateTexture(
            tex,
            TextureDesc {
                size: Size {
                    width: 32,
                    height: 32,
                },
                format: Format::Rgba8Unorm,
                usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        ),
        Command::CreateTextureView(view, tex),
        Command::CreateBuffer(
            vb,
            BufferDesc {
                size: verts.length as u64,
                usage: BufferUsage::VERTEX | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateBuffer(
            ib,
            BufferDesc {
                size: indices.length as u64,
                usage: BufferUsage::INDEX | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateBuffer(
            ind_buf,
            BufferDesc {
                size: 20,
                usage: BufferUsage::STORAGE | BufferUsage::INDIRECT,
            },
        ),
        Command::WriteBuffer {
            buffer: vb,
            offset: 0,
            bytes: verts,
        },
        Command::WriteBuffer {
            buffer: ib,
            offset: 0,
            bytes: indices,
        },
        Command::CreateShaderModule(sh_comp, comp_src, Capabilities::default()),
        Command::CreateShaderModule(sh_rend, rend_src, Capabilities::default()),
        Command::CreateBindGroupLayout(
            bgl,
            vec![BindingLayout {
                binding: 0,
                visibility: Stages::Compute,
                kind: BindingKind::StorageReadWrite,
            }],
        ),
        Command::CreateBindGroup(
            bg,
            bgl,
            vec![Binding {
                binding: 0,
                resource: BindingResource::Buffer(ind_buf, 0, 20),
            }],
        ),
        Command::CreatePipelineLayout(pl_comp, vec![bgl]),
        Command::CreatePipelineLayout(pl_rend, vec![]),
        Command::CreateComputePipeline(
            cp,
            ComputePipelineDesc {
                layout: pl_comp,
                shader: sh_comp,
                entry: comp_entry,
            },
        ),
        Command::CreateRenderPipeline(
            rp,
            PipelineDesc {
                layout: pl_rend,
                shader: sh_rend,
                vertex_entry: vs,
                fragment_entry: Some(fs),
                vertices: vec![VertexLayout {
                    stride: 8,
                    step: VertexStep::Vertex,
                    attributes: vec![VertexAttribute {
                        format: VertexFormat::Float32x2,
                        offset: 0,
                        location: 0,
                    }],
                }],
                targets: vec![ColorTarget {
                    format: Format::Rgba8Unorm,
                    blend: None,
                    write_mask: 15,
                }],
                depth: None,
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ),
        Command::BeginComputePass(ComputePassDesc {
            reads: vec![],
            writes: vec![],
            pass: 1,
        }),
        Command::SetComputePipeline(cp),
        Command::SetComputeBindGroup(0, bg),
        Command::DispatchWorkgroups(1, 1, 1),
        Command::EndComputePass,
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view,
                resolve: None,
                load: ColorLoad::Clear([
                    Scalar::new(0.0),
                    Scalar::new(0.0),
                    Scalar::new(0.0),
                    Scalar::new(1.0),
                ]),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![],
            pass: 2,
        }),
        Command::SetPipeline(rp),
        Command::SetVertexBuffer(0, vb, 0, verts.length as u64),
        Command::SetIndexBuffer(ib, IndexFormat::Uint32, 0, indices.length as u64),
        Command::DrawIndexedIndirect(ind_buf, 0),
        Command::EndRenderPass,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    ]);
    let pixels = &parity_with_caps(&[fb.build()], caps)[0];
    let blue = count_color(pixels, [0, 0, 255, 255]);
    assert!(
        blue > 100,
        "expected blue triangle from compute-written indirect args, got {blue}"
    );
}

/// Builds a sub-slice OOB bounds frame (LLP 1236 O1):
/// - 64-index `Uint16` buffer (128 bytes) holding:
///   - indices `0..3` -> green triangle covering left half (`x in [-1, 0]`)
///   - indices `3..6` -> red triangle covering right half (`x in [0, 1]`)
/// - `SetIndexBuffer` binds ONLY the first 3 indices (`offset = 0`, `size = 6` bytes).
/// - Issues `DrawIndexedIndirect` with the supplied `(indexCount, instanceCount, firstIndex, baseVertex, firstInstance)`.
fn sub_slice_bounds_frame(draw: (u32, u32, u32, i32, u32)) -> Frame {
    let wgsl = "
struct Out {
    @builtin(position) pos: vec4f,
    @location(0) color: vec4f,
};
@vertex fn vs(@location(0) pos: vec2f, @location(1) color: vec4f) -> Out {
    var o: Out;
    o.pos = vec4f(pos, 0.0, 1.0);
    o.color = color;
    return o;
}
@fragment fn fs(@location(0) color: vec4f) -> @location(0) vec4f {
    return color;
}
";
    let mut fb = FrameBuilder::new();
    let src = fb.push_bytes(wgsl.as_bytes());
    let vs = fb.push_bytes(b"vs");
    let fs = fb.push_bytes(b"fs");

    // 6 vertices: 0..3 = green left triangle, 3..6 = red right triangle.
    let vertices: [f32; 6 * 6] = [
        // Green triangle on left half
        -1.0, -1.0, 0.0, 1.0, 0.0, 1.0, //
        0.0, -1.0, 0.0, 1.0, 0.0, 1.0, //
        -0.5, 1.0, 0.0, 1.0, 0.0, 1.0, //
        // Red triangle on right half (past the 6-byte bound index slice!)
        0.0, -1.0, 1.0, 0.0, 0.0, 1.0, //
        1.0, -1.0, 1.0, 0.0, 0.0, 1.0, //
        0.5, 1.0, 1.0, 0.0, 0.0, 1.0, //
    ];
    let v_range = push_f32s(&mut fb, &vertices);

    // 64 Uint16 indices (128 bytes total): [0, 1, 2, 3, 4, 5, 0, ...]
    let mut idx_u16 = vec![0u16; 64];
    for (i, slot) in idx_u16.iter_mut().take(6).enumerate() {
        *slot = i as u16;
    }
    let idx_raw: Vec<u8> = idx_u16.into_iter().flat_map(u16::to_le_bytes).collect();
    let idx_range = fb.push_bytes(&idx_raw);
    let ind_range = push_indirect_args(&mut fb, &[draw]);

    let tex = Handle::new(0, 1);
    let view = Handle::new(0, 1);
    let vb = Handle::new(0, 1);
    let ib = Handle::new(1, 1);
    let ind_buf = Handle::new(2, 1);
    let shader = Handle::new(0, 1);
    let pl = Handle::new(0, 1);
    let pipe = Handle::new(0, 1);

    fb.commands.extend([
        Command::CreateTexture(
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
        ),
        Command::CreateTextureView(view, tex),
        Command::CreateBuffer(
            vb,
            BufferDesc {
                size: v_range.length as u64,
                usage: BufferUsage::VERTEX | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateBuffer(
            ib,
            BufferDesc {
                size: 128,
                usage: BufferUsage::INDEX | BufferUsage::COPY_DST,
            },
        ),
        Command::CreateBuffer(
            ind_buf,
            BufferDesc {
                size: 20,
                usage: BufferUsage::INDIRECT | BufferUsage::COPY_DST,
            },
        ),
        Command::WriteBuffer {
            buffer: vb,
            offset: 0,
            bytes: v_range,
        },
        Command::WriteBuffer {
            buffer: ib,
            offset: 0,
            bytes: idx_range,
        },
        Command::WriteBuffer {
            buffer: ind_buf,
            offset: 0,
            bytes: ind_range,
        },
        Command::CreateShaderModule(shader, src, Capabilities::default()),
        Command::CreatePipelineLayout(pl, vec![]),
        Command::CreateRenderPipeline(
            pipe,
            PipelineDesc {
                layout: pl,
                shader,
                vertex_entry: vs,
                fragment_entry: Some(fs),
                vertices: vec![VertexLayout {
                    stride: 24,
                    step: VertexStep::Vertex,
                    attributes: vec![
                        VertexAttribute {
                            format: VertexFormat::Float32x2,
                            offset: 0,
                            location: 0,
                        },
                        VertexAttribute {
                            format: VertexFormat::Float32x4,
                            offset: 8,
                            location: 1,
                        },
                    ],
                }],
                targets: vec![ColorTarget {
                    format: Format::Rgba8Unorm,
                    blend: None,
                    write_mask: 15,
                }],
                depth: None,
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ),
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view,
                resolve: None,
                load: ColorLoad::Clear([
                    Scalar::new(0.0),
                    Scalar::new(0.0),
                    Scalar::new(0.0),
                    Scalar::new(1.0),
                ]),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![],
            pass: 1,
        }),
        Command::SetPipeline(pipe),
        Command::SetVertexBuffer(0, vb, 0, v_range.length as u64),
        // Bind ONLY the first 3 Uint16 indices (6 bytes) out of the 128-byte buffer!
        Command::SetIndexBuffer(ib, IndexFormat::Uint16, 0, 6),
        Command::DrawIndexedIndirect(ind_buf, 0),
        Command::EndRenderPass,
        Command::ReadTexture {
            texture: tex,
            into: 1,
        },
    ]);
    fb.build()
}

#[test]
fn parity_sub_slice_oob_indexed_indirect_bounds_match_wgpu() {
    let Some(caps) = indirect_caps() else {
        return;
    };
    // (a) In-bounds: firstIndex=0, indexCount=3 -> draws green triangle only.
    let pixels_ok = &parity_with_caps(&[sub_slice_bounds_frame((3, 1, 0, 0, 0))], caps)[0];
    assert!(
        count_color(pixels_ok, [0, 255, 0, 255]) > 500,
        "case (a) must draw green triangle"
    );
    assert_eq!(count_color(pixels_ok, [255, 0, 0, 255]), 0);

    // (b) Spans past bound 6-byte slice: firstIndex=0, indexCount=6 -> dropped, 0 red pixels.
    let pixels_span = &parity_with_caps(&[sub_slice_bounds_frame((6, 1, 0, 0, 0))], caps)[0];
    assert_eq!(
        count_color(pixels_span, [255, 0, 0, 255]),
        0,
        "case (b) must not read indices 3..6 past bound slice"
    );
    assert_eq!(count_color(pixels_span, [0, 255, 0, 255]), 0);

    // (c) Starts past bound 6-byte slice: firstIndex=3, indexCount=3 -> dropped, 0 red pixels.
    let pixels_past = &parity_with_caps(&[sub_slice_bounds_frame((3, 1, 3, 0, 0))], caps)[0];
    assert_eq!(
        count_color(pixels_past, [255, 0, 0, 255]),
        0,
        "case (c) must not draw past bound slice"
    );

    // (d) u32 overflow: firstIndex=0xFFFF_FFFF, indexCount=3 -> 64-bit sum exceeds maxIndices, dropped cleanly.
    let pixels_overflow =
        &parity_with_caps(&[sub_slice_bounds_frame((3, 1, u32::MAX, 0, 0))], caps)[0];
    assert_eq!(count_color(pixels_overflow, [255, 0, 0, 255]), 0);
    assert_eq!(count_color(pixels_overflow, [0, 255, 0, 255]), 0);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_bypass_indirect_clamp_draws_oob_red_past_bound_slice() {
    let Some(caps) = indirect_caps() else {
        return;
    };
    for (label, draw) in [
        ("case (b) indexCount=6", (6, 1, 0, 0, 0)),
        ("case (c) firstIndex=3", (3, 1, 3, 0, 0)),
    ] {
        let rec = bake(&[sub_slice_bounds_frame(draw)]);
        // Clamped (production): zero red pixels.
        let mut clamped = MetalDevice::new(caps).unwrap();
        clamped
            .register_shaders(rec.metal_variants.clone())
            .unwrap();
        let clamped_pixels = readback_bytes(&replay(&mut clamped, &rec.frames), 1);
        assert_eq!(
            count_color(&clamped_pixels, [255, 0, 0, 255]),
            0,
            "{label}: clamped draw must produce zero red pixels"
        );

        // Seeded bypass: Metal reads past the 6-byte slice into the 128-byte buffer and draws red!
        let mut bypassed = MetalDevice::new(caps).unwrap();
        bypassed.seed_bypass_indirect_clamp(true);
        bypassed.register_shaders(rec.metal_variants).unwrap();
        let bypassed_pixels = readback_bytes(&replay(&mut bypassed, &rec.frames), 1);
        let red = count_color(&bypassed_pixels, [255, 0, 0, 255]);
        assert!(
            red > 500,
            "{label}: seeded clamp bypass must expose OOB red pixels (got {red})"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn steady_indexed_indirect_frames_make_zero_allocations() {
    let Some(caps) = indirect_caps() else {
        return;
    };
    let setup_and_draw = sub_slice_bounds_frame((3, 1, 0, 0, 0));
    let begin = setup_and_draw
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(_)))
        .unwrap();
    let end = setup_and_draw
        .commands
        .iter()
        .position(|c| matches!(c, Command::EndRenderPass))
        .unwrap();
    let setup = Frame {
        commands: setup_and_draw.commands[..begin].to_vec(),
        bytes: setup_and_draw.bytes.clone(),
    };
    let draw_only = Frame {
        commands: setup_and_draw.commands[begin..=end].to_vec(),
        bytes: vec![],
    };

    let rec = bake(&[setup]);
    let mut device = MetalDevice::new(caps).unwrap();
    device.register_shaders(rec.metal_variants).unwrap();
    replay(&mut device, &rec.frames);

    let drain_flight = |device: &mut MetalDevice| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while device.commands_in_flight() > 0 {
            let _ = device.poll();
            assert!(
                std::time::Instant::now() < deadline,
                "timed out draining in-flight indirect frame"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    drain_flight(&mut device);
    // P9 check: setup had 0 DrawIndexedIndirect commands, so clamp pipeline/scratch not loaded.
    let base_idle = device.memory().belt_idle;
    let base_libs = device.counters().libraries_loaded;
    assert_eq!(
        base_libs, 2,
        "only the 2 setup shader stages should be loaded"
    );

    // Run 5 frames with DrawIndexedIndirect; frame 1 warms up the clamp pipeline +
    // scratch buffer, and frames 3..=5 must allocate 0 buffers once completed frames recycle.
    let mut allocs_per_frame = Vec::with_capacity(5);
    for frame_idx in 1..=5 {
        device.reset_counters();
        replay(&mut device, std::slice::from_ref(&draw_only));
        let c = device.counters();
        assert_eq!(c.draws, 1);
        assert_eq!(c.command_buffers_created, 1);
        assert_eq!(c.command_buffers_committed, 1);
        allocs_per_frame.push(c.allocations);
        if frame_idx >= 3 {
            assert_eq!(
                c.allocations, 0,
                "frame {frame_idx} allocated during steady DrawIndexedIndirect: {allocs_per_frame:?}"
            );
            assert_eq!(c.libraries_loaded, 0);
            assert_eq!(c.pipelines_created, 0);
        }
        drain_flight(&mut device);
    }
    let after_one_slot = device.memory().belt_idle;
    assert!(
        after_one_slot >= base_idle + 4096,
        "pooled indirect scratch buffer must be accounted in MetalMemory: base={base_idle} after={after_one_slot}"
    );

    // Also verify 3-in-flight pipelined steady frames without draining between submissions:
    // hold completion to fill all 3 pool slots, release, then run 5 consecutive submissions
    // with 0 allocations on frames 3..=5 (and in fact 0 on all 5 once the 3 slots are warm).
    device.hold_completion_at(Some(0));
    for _ in 0..3 {
        replay(&mut device, std::slice::from_ref(&draw_only));
    }
    device.hold_completion_at(None);
    drain_flight(&mut device);
    let pool_bytes = device.memory().belt_idle - base_idle;
    assert!(
        pool_bytes >= 3 * 4096,
        "expected 3 pooled scratch buffers, got {pool_bytes}"
    );
    for frame_idx in 1..=5 {
        device.reset_counters();
        replay(&mut device, std::slice::from_ref(&draw_only));
        let c = device.counters();
        assert_eq!(
            c.allocations, 0,
            "pipelined steady frame {frame_idx} must make 0 allocations"
        );
    }
}

#[test]
fn indexed_indirect_with_timestamps_keeps_pass_time_and_skips_clamp_encoder() {
    let supported = MetalDevice::supported_capabilities().expect("probe capabilities");
    let needed = Capabilities::INDIRECT_FIRST_INSTANCE | Capabilities::TIMESTAMP_QUERIES;
    if !supported.contains(needed) {
        return;
    }
    let rec = bake(&[sub_slice_bounds_frame((3, 1, 0, 0, 0))]);
    let mut device = MetalDevice::new(needed).unwrap();
    device.register_shaders(rec.metal_variants).unwrap();
    let replies = replay(&mut device, &rec.frames);
    let pass_times: Vec<_> = replies
        .iter()
        .filter_map(|r| match r.body {
            ReplyBody::PassTime { pass, nanos } => Some((pass, nanos)),
            _ => None,
        })
        .collect();
    assert_eq!(
        pass_times.len(),
        1,
        "only user render pass must emit PassTime: {pass_times:?}"
    );
    assert_eq!(pass_times[0].0, 1);
    assert!(
        pass_times[0].1.is_some(),
        "render pass must report real GPU timestamp nanos"
    );
}

#[test]
fn indexed_indirect_multiple_draws_switching_index_slices_in_one_pass() {
    let Some(caps) = indirect_caps() else {
        return;
    };
    // One pass, two SetIndexBuffer slices + three DrawIndexedIndirect draws:
    //   draw 0: slice [0..6) (3 u16 indices, green), args (3, 1, 0, 0, 0) -> draws green
    //   draw 1: slice [0..6) (3 u16 indices), args (3, 1, 3, 0, 0) -> OOB, dropped (no red)
    //   draw 2: slice [6..12) (3 u16 indices at offset 6, red), args (3, 1, 0, 0, 0) -> draws red!
    let mut frame = sub_slice_bounds_frame((3, 1, 0, 0, 0));
    let base_offset = frame.bytes.len() as u32;
    for &(ic, inst, first, base, fi) in &[
        (3u32, 1u32, 0u32, 0i32, 0u32),
        (3, 1, 3, 0, 0),
        (3, 1, 0, 0, 0),
    ] {
        frame.bytes.extend_from_slice(&ic.to_le_bytes());
        frame.bytes.extend_from_slice(&inst.to_le_bytes());
        frame.bytes.extend_from_slice(&first.to_le_bytes());
        frame.bytes.extend_from_slice(&base.to_le_bytes());
        frame.bytes.extend_from_slice(&fi.to_le_bytes());
    }
    let ind_buf = Handle::new(2, 1);
    let ib = Handle::new(1, 1);
    for c in &mut frame.commands {
        match c {
            Command::CreateBuffer(h, d) if *h == ind_buf => d.size = 60,
            Command::WriteBuffer { buffer, bytes, .. } if *buffer == ind_buf => {
                *bytes = ByteRange {
                    offset: base_offset,
                    length: 60,
                };
            }
            _ => {}
        }
    }
    let draw_pos = frame
        .commands
        .iter()
        .position(|c| matches!(c, Command::DrawIndexedIndirect(..)))
        .unwrap();
    frame.commands.splice(
        draw_pos..draw_pos + 1,
        [
            Command::DrawIndexedIndirect(ind_buf, 0),
            Command::DrawIndexedIndirect(ind_buf, 20),
            Command::SetIndexBuffer(ib, IndexFormat::Uint16, 6, 6),
            Command::DrawIndexedIndirect(ind_buf, 40),
        ],
    );
    let pixels = &parity_with_caps(&[frame], caps)[0];
    assert!(count_color(pixels, [0, 255, 0, 255]) > 500, "draw 0 green");
    assert!(
        count_color(pixels, [255, 0, 0, 255]) > 500,
        "draw 2 red after rebinding index slice"
    );
}

#[test]
fn indexed_indirect_refused_without_capability() {
    let frame = sub_slice_bounds_frame((3, 1, 0, 0, 0));
    let rec = bake(&[frame]);
    let mut device = MetalDevice::new(Capabilities::default()).unwrap();
    device.register_shaders(rec.metal_variants).unwrap();
    device.submit(SubmissionId(1), &rec.frames[0]);
    let replies = device.poll();
    assert!(
        matches!(replies.as_slice(), [Reply { body: ReplyBody::Refused(r), .. }]
            if r.reason.contains("IndirectFirstInstance")),
        "expected IndirectFirstInstance refusal without capability, got {replies:?}"
    );
}
