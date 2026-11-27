use exact_gpu_device::*;
pub const RECORDS: u32 = 64_000;
pub const RECORD_BYTES: usize = 40;
pub const BUF_BYTES: usize = RECORDS as usize * RECORD_BYTES;
pub const WIDTH: u32 = 800;

const READBACK_WGSL: &str = r#"
@group(0) @binding(0) var<storage, read> data: array<u32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let x = f32(i32(i & 1u) * 4 - 1);
    let y = f32(i32(i & 2u) * 2 - 1);
    return vec4f(x, y, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let idx = u32(pos.y) * 800u + u32(pos.x);
    let w = data[idx];
    return vec4f(
        f32(w & 255u),
        f32((w >> 8u) & 255u),
        f32((w >> 16u) & 255u),
        f32((w >> 24u) & 255u),
    ) / 255.0;
}
"#;

pub fn readback_height(records: u32) -> u32 {
    let words = records * (RECORD_BYTES as u32 / 4);
    assert_eq!(
        words % WIDTH,
        0,
        "record words must fill whole texture rows"
    );
    words / WIDTH
}

pub fn setup(g: u32, records: u32) -> Frame {
    let buf_bytes = records as u64 * RECORD_BYTES as u64;
    let height = readback_height(records);
    let buf = Handle::new(0, g);
    let tex = Handle::new(0, g);
    let view = Handle::new(0, g);
    let shader = Handle::new(0, g);
    let bgl = Handle::new(0, g);
    let bg = Handle::new(0, g);
    let pl = Handle::new(0, g);
    let pipe = Handle::new(0, g);

    let mut bytes = Vec::new();
    let mut push = |s: &[u8]| {
        let range = ByteRange {
            offset: bytes.len() as u32,
            length: s.len() as u32,
        };
        bytes.extend_from_slice(s);
        range
    };
    let wgsl = push(READBACK_WGSL.as_bytes());
    let vs = push(b"vs");
    let fs = push(b"fs");

    Frame {
        commands: vec![
            Command::CreateBuffer(
                buf,
                BufferDesc {
                    size: buf_bytes,
                    usage: BufferUsage::STORAGE | BufferUsage::COPY_DST,
                },
            ),
            Command::CreateTexture(
                tex,
                TextureDesc {
                    size: Size {
                        width: WIDTH,
                        height,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::CreateTextureView(view, tex),
            Command::CreateShaderModule(shader, wgsl, Capabilities::default()),
            Command::CreateBindGroupLayout(
                bgl,
                vec![BindingLayout {
                    binding: 0,
                    visibility: Stages::Fragment,
                    kind: BindingKind::StorageRead,
                }],
            ),
            Command::CreateBindGroup(
                bg,
                bgl,
                vec![Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(buf, 0, buf_bytes),
                }],
            ),
            Command::CreatePipelineLayout(pl, vec![bgl]),
            Command::CreateRenderPipeline(
                pipe,
                PipelineDesc {
                    layout: pl,
                    shader,
                    vertex_entry: vs,
                    fragment_entry: Some(fs),
                    vertices: vec![],
                    topology: Topology::TriangleList,
                    strip_index: None,
                    front: FrontFace::Ccw,
                    cull: Cull::None,
                    depth: None,
                    samples: SampleCount::One,
                    targets: vec![ColorTarget {
                        format: Format::Rgba8Unorm,
                        blend: None,
                        write_mask: 15,
                    }],
                },
            ),
        ],
        bytes,
    }
}
pub fn draw(g: u32, tex: Handle<Texture>, id: ReadbackId) -> Frame {
    Frame {
        commands: vec![
            Command::BeginRenderPass(PassDesc {
                pass: 0,
                colors: vec![ColorAttachment {
                    view: Handle::new(0, g),
                    resolve: None,
                    load: ColorLoad::Clear([
                        Scalar::new(0.0),
                        Scalar::new(0.0),
                        Scalar::new(0.0),
                        Scalar::new(0.0),
                    ]),
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![],
            }),
            Command::SetPipeline(Handle::new(0, g)),
            Command::SetBindGroup(0, Handle::new(0, g)),
            Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
            Command::EndRenderPass,
            Command::ReadTexture {
                texture: tex,
                into: id,
            },
        ],
        bytes: vec![],
    }
}
pub fn fill_record(dst: &mut [u8], index: u32, tag: u32) {
    let mut x = index
        .wrapping_mul(0x9e37_79b9)
        .wrapping_add(tag.wrapping_mul(0x85eb_ca6b));
    for word in dst.chunks_exact_mut(4) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        word.copy_from_slice(&x.to_le_bytes());
    }
}

pub fn base_bytes(records: u32) -> Vec<u8> {
    let mut out = vec![0u8; records as usize * RECORD_BYTES];
    for i in 0..records {
        fill_record(
            &mut out[i as usize * RECORD_BYTES..(i as usize + 1) * RECORD_BYTES],
            i,
            1,
        );
    }
    out
}

/// Builds a frame writing every second record in `0..records` as a disjoint
/// 40-byte `WriteBuffer`, optionally followed by overlapping overwrites so the
/// later bytes in the same frame must win.
pub fn half_dirty_frame(
    buf: Handle<Buffer>,
    records: u32,
    tag: u32,
    overwrites: &[u32],
    expected: &mut [u8],
) -> Frame {
    let dirty = records.div_ceil(2) as usize + overwrites.len();
    let mut commands = Vec::with_capacity(dirty);
    let mut bytes = Vec::with_capacity(dirty * RECORD_BYTES);
    let mut rec = [0u8; RECORD_BYTES];
    for i in (0..records).step_by(2) {
        fill_record(&mut rec, i, tag);
        let at = bytes.len() as u32;
        bytes.extend_from_slice(&rec);
        commands.push(Command::WriteBuffer {
            buffer: buf,
            offset: i as u64 * RECORD_BYTES as u64,
            bytes: ByteRange {
                offset: at,
                length: RECORD_BYTES as u32,
            },
        });
        expected[i as usize * RECORD_BYTES..(i as usize + 1) * RECORD_BYTES].copy_from_slice(&rec);
    }
    for (k, &i) in overwrites.iter().enumerate() {
        fill_record(&mut rec, i, tag + 100 + k as u32);
        let at = bytes.len() as u32;
        bytes.extend_from_slice(&rec);
        commands.push(Command::WriteBuffer {
            buffer: buf,
            offset: i as u64 * RECORD_BYTES as u64,
            bytes: ByteRange {
                offset: at,
                length: RECORD_BYTES as u32,
            },
        });
        expected[i as usize * RECORD_BYTES..(i as usize + 1) * RECORD_BYTES].copy_from_slice(&rec);
    }
    Frame { commands, bytes }
}
