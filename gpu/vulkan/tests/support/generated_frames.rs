//! Seeded legal frame sequences over the device interface. The build bakes the one shader they
//! use; the tests replay each sequence on the reference and on the Vulkan executor.
use exact_gpu_device::*;

pub const SHADER: &str = "
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var<uniform> u: vec4f;
@group(0) @binding(2) var a: texture_2d_array<f32>;
@group(1) @binding(0) var<storage, read> s: vec4f;
struct Out { @builtin(position) p: vec4f, @location(0) @interpolate(flat) c: vec4f }
fn position(i: u32) -> vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f { return position(i); }
@vertex fn vs(@builtin(vertex_index) i: u32) -> Out {
    return Out(position(i), textureLoad(t, vec2i(1, 2), 0) * 0.5 + u * 0.5);
}
@fragment fn fc(o: Out) -> @location(0) vec4f { return o.c; }
@fragment fn fcs(o: Out) -> @location(0) vec4f {
    return o.c * 0.5 + textureLoad(t, vec2i(o.p.xy), 0) * 0.5;
}
@fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let q = vec2i(p.xy);
    return textureLoad(t, q, 0) * 0.25 + textureLoad(t, q / 2, 1) * 0.25
        + textureLoad(a, q, 1, 0) * 0.25 + s * 0.25;
}
@fragment fn fu() -> @location(0) vec4f { return u; }
@fragment fn ft(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return textureLoad(t, vec2i(p.xy), 0);
}
";

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u32) -> u32 {
        (self.next() % u64::from(n.max(1))) as u32
    }
    fn chance(&mut self, num: u32, den: u32) -> bool {
        self.below(den) < num
    }
}

#[derive(Default)]
struct Builder {
    frames: Vec<Frame>,
    commands: Vec<Command>,
    bytes: Vec<u8>,
    live: Vec<(Kind, u32)>,
}

impl Builder {
    fn put(&mut self, data: &[u8]) -> ByteRange {
        let range = ByteRange {
            offset: self.bytes.len() as u32,
            length: data.len() as u32,
        };
        self.bytes.extend_from_slice(data);
        range
    }
    fn push(&mut self, c: Command) {
        if let Some(key) = create_key(&c) {
            self.live.push(key);
        }
        if let Command::Destroy(kind, h) = &c {
            self.live.retain(|k| *k != (*kind, h.index));
        }
        self.commands.push(c);
    }
    fn cut(&mut self) {
        if !self.commands.is_empty() {
            self.frames.push(Frame {
                commands: std::mem::take(&mut self.commands),
                bytes: std::mem::take(&mut self.bytes),
            });
        }
    }
}

const SIZE: u32 = 4;
const MIPS: u32 = 3;
/// Each sequence owns 16 indices of every kind, so sequences on one device stay independent.
const SPAN: u32 = 16;

fn floats(rng: &mut Rng, bytes: usize) -> Vec<u8> {
    let value = (rng.below(17) as f32 / 16.0).to_le_bytes();
    let mut out = Vec::with_capacity(bytes);
    while out.len() < bytes {
        out.extend_from_slice(&if out.len() % 64 == 0 {
            value
        } else {
            (rng.below(17) as f32 / 16.0).to_le_bytes()
        });
    }
    out
}

/// A pipeline's handles and the texture indices its groups sample.
struct Pipe {
    pipeline: Handle<RenderPipeline>,
    groups: Vec<Handle<BindGroup>>,
    samples: Vec<u32>,
}

pub fn sequence(seed: u32) -> Vec<Frame> {
    use Command::*;
    let mut rng = Rng(u64::from(seed).wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x5eed);
    let mut b = Builder::default();
    let base = seed * SPAN;
    macro_rules! h {
        ($i:expr) => {
            Handle::new(base + $i, 1)
        };
    }
    let size = Size {
        width: SIZE,
        height: SIZE,
    };
    let texture = |samples, usage, layers| TextureDesc {
        size,
        samples,
        usage,
        layers,
        format: Format::Rgba8Unorm,
    };
    let (source, array, msaa, rendered) = (0, 1, 8, 9);
    let mut output = 2;
    let buffer_size: u64 = match rng.below(8) {
        0 => 3 << 20,
        1..=3 => 4096,
        _ => 512,
    };
    let offset = |rng: &mut Rng| u64::from(rng.below(2)) * 256;
    let (uniform_at, storage_at) = (offset(&mut rng), offset(&mut rng));
    b.push(CreateMipTexture(
        h!(source),
        texture(
            SampleCount::One,
            TextureUsage::COPY_DST
                | TextureUsage::COPY_SRC
                | TextureUsage::TEXTURE_BINDING
                | TextureUsage::RENDER_ATTACHMENT,
            0,
        ),
        MIPS,
    ));
    b.push(CreateTexture(
        h!(array),
        texture(
            SampleCount::One,
            TextureUsage::COPY_DST | TextureUsage::COPY_SRC | TextureUsage::TEXTURE_BINDING,
            2,
        ),
    ));
    let attachment = TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC;
    b.push(CreateTexture(
        h!(output),
        texture(SampleCount::One, attachment, 0),
    ));
    b.push(CreateTexture(
        h!(msaa),
        texture(SampleCount::Four, TextureUsage::RENDER_ATTACHMENT, 0),
    ));
    b.push(CreateTexture(
        h!(rendered),
        texture(
            SampleCount::One,
            attachment | TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            0,
        ),
    ));
    for i in [source, array, output, msaa, rendered] {
        b.push(CreateTextureView(h!(i), h!(i)));
    }
    b.push(CreateBuffer(
        h!(0),
        BufferDesc {
            size: buffer_size,
            usage: BufferUsage::COPY_DST | BufferUsage::UNIFORM | BufferUsage::STORAGE,
        },
    ));
    let shader = b.put(SHADER.as_bytes());
    b.push(CreateShaderModule(h!(0), shader, Capabilities::default()));
    let uniform = |binding| Binding {
        binding,
        resource: BindingResource::Buffer(h!(0), uniform_at, 16),
    };
    let sampled = |texture| Binding {
        binding: 0,
        resource: BindingResource::Texture(h!(texture)),
    };
    let layered = Binding {
        binding: 2,
        resource: BindingResource::Texture(h!(array)),
    };
    let entry = |binding, kind, visibility| BindingLayout {
        binding,
        kind,
        visibility,
    };
    let mut pipes = Vec::new();
    let stages = [
        (0, "vs", "fc"),
        (1, "v", "fs"),
        (2, "v", "fu"),
        (3, "vs", "fcs"),
        (5, "v", "ft"),
    ];
    for (i, vertex, fragment) in stages {
        let (entries, resources) = match i {
            0 => (
                vec![
                    entry(0, BindingKind::Texture, Stages::Vertex),
                    entry(1, BindingKind::Uniform, Stages::Vertex),
                ],
                vec![sampled(rendered), uniform(1)],
            ),
            1 => (
                vec![
                    entry(0, BindingKind::Texture, Stages::Fragment),
                    entry(2, BindingKind::TextureArray, Stages::Fragment),
                ],
                vec![sampled(source), layered.clone()],
            ),
            2 => (
                vec![entry(1, BindingKind::Uniform, Stages::Fragment)],
                vec![uniform(1)],
            ),
            3 => (
                vec![
                    entry(0, BindingKind::Texture, Stages::VertexFragment),
                    entry(1, BindingKind::Uniform, Stages::Vertex),
                ],
                vec![sampled(rendered), uniform(1)],
            ),
            _ => (
                vec![entry(0, BindingKind::Texture, Stages::Fragment)],
                vec![sampled(rendered)],
            ),
        };
        b.push(CreateBindGroupLayout(h!(i), entries));
        b.push(CreateBindGroup(h!(i), h!(i), resources));
        let mut layouts = vec![h!(i)];
        let mut groups = vec![h!(i)];
        if i == 1 {
            b.push(CreateBindGroupLayout(
                h!(4),
                vec![entry(0, BindingKind::StorageRead, Stages::Fragment)],
            ));
            b.push(CreateBindGroup(
                h!(4),
                h!(4),
                vec![Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(h!(0), storage_at, 16),
                }],
            ));
            layouts.push(h!(4));
            groups.push(h!(4));
        }
        b.push(CreatePipelineLayout(h!(i), layouts));
        let vertex_entry = b.put(vertex.as_bytes());
        let fragment_entry = Some(b.put(fragment.as_bytes()));
        b.push(CreateRenderPipeline(
            h!(i),
            PipelineDesc {
                layout: h!(i),
                shader: h!(0),
                vertex_entry,
                fragment_entry,
                vertices: vec![],
                targets: vec![ColorTarget {
                    format: Format::Rgba8Unorm,
                    write_mask: 15,
                    blend: None,
                }],
                depth: None,
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ));
        pipes.push(Pipe {
            pipeline: h!(i),
            groups,
            samples: match i {
                0 | 3 | 5 => vec![rendered],
                1 => vec![source, array],
                _ => vec![],
            },
        });
    }
    let mut reads = 0;
    let mut passes = 0;
    let clear = |rng: &mut Rng| {
        let v = [0.0, 0.25, 0.5, 1.0];
        ColorLoad::Clear([0; 4].map(|_| Scalar::new(v[rng.below(4) as usize])))
    };
    let store = |rng: &mut Rng| {
        if rng.chance(1, 3) {
            Store::Discard
        } else {
            Store::Store
        }
    };
    let steps = 4 + rng.below(14);
    for _ in 0..steps {
        match rng.below(12) {
            0..=3 => {
                let target = if rng.chance(1, 4) { rendered } else { output };
                let load = if rng.chance(1, 2) {
                    ColorLoad::Load
                } else {
                    clear(&mut rng)
                };
                let store = store(&mut rng);
                let mut draws = Vec::new();
                for _ in 0..rng.below(4) {
                    let i = rng.below(pipes.len() as u32) as usize;
                    if !pipes[i].samples.contains(&target) {
                        draws.push(i);
                    }
                }
                let mut sampled = Vec::new();
                for &i in &draws {
                    for &t in &pipes[i].samples {
                        if !sampled.contains(&h!(t)) {
                            sampled.push(h!(t));
                        }
                    }
                }
                if rng.chance(1, 6) && !sampled.contains(&h!(array)) {
                    sampled.push(h!(array));
                }
                b.push(BeginRenderPass(PassDesc {
                    colors: vec![ColorAttachment {
                        view: h!(target),
                        resolve: None,
                        load,
                        store,
                    }],
                    depth: None,
                    reads: sampled,
                    pass: passes,
                }));
                passes += 1;
                for i in draws {
                    b.push(SetPipeline(pipes[i].pipeline));
                    for (slot, g) in pipes[i].groups.clone().into_iter().enumerate() {
                        b.push(SetBindGroup(slot as u32, g));
                    }
                    b.push(Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }));
                }
                b.push(EndRenderPass);
            }
            4 | 5 => {
                let texture = [source, output, rendered][rng.below(3) as usize];
                b.push(ReadTexture {
                    texture: h!(texture),
                    into: reads,
                });
                reads += 1;
            }
            6 => {
                for _ in 0..1 + rng.below(3) {
                    let (at, len) = if buffer_size > 1 << 20 && rng.chance(1, 3) {
                        // Larger than one upload run.
                        (0, (2 << 20) + 4096 * u64::from(1 + rng.below(64)))
                    } else {
                        let len = 4 * u64::from(1 + rng.below(16));
                        let at = 4 * u64::from(rng.below(((buffer_size - len) / 4) as u32 + 1));
                        (at, len)
                    };
                    let data = floats(&mut rng, len as usize);
                    let bytes = b.put(&data);
                    b.push(WriteBuffer {
                        buffer: h!(0),
                        offset: at,
                        bytes,
                    });
                }
            }
            7 => {
                let kind = rng.below(4);
                let layered = kind == 0;
                let mip = if kind < 2 { 0 } else { rng.below(MIPS) };
                let extent = SIZE >> mip;
                let x = rng.below(extent);
                let y = rng.below(extent);
                let width = 1 + rng.below(extent - x);
                let height = 1 + rng.below(extent - y);
                let pitch = width * 4 + 4 * rng.below(3);
                let data: Vec<u8> = (0..pitch * height).map(|_| rng.below(256) as u8).collect();
                let bytes = b.put(&data);
                let area = Rect {
                    x,
                    y,
                    width,
                    height,
                };
                b.push(if layered {
                    WriteTexture(h!(array), area, bytes, pitch, rng.below(2))
                } else if kind == 1 {
                    WriteTexture(h!(rendered), area, bytes, pitch, 0)
                } else {
                    WriteTextureMip(h!(source), area, bytes, pitch, 0, mip)
                });
            }
            8 | 9 => b.cut(),
            10 if output < msaa - 1 => {
                b.push(Destroy(Kind::TextureView, Handle::new(base + output, 1)));
                b.push(Destroy(Kind::Texture, Handle::new(base + output, 1)));
                output += 1;
                b.push(CreateTexture(
                    h!(output),
                    texture(SampleCount::One, attachment, 0),
                ));
                b.push(CreateTextureView(h!(output), h!(output)));
            }
            _ => {
                let load = if rng.chance(1, 2) {
                    ColorLoad::Load
                } else {
                    clear(&mut rng)
                };
                let store = store(&mut rng);
                b.push(BeginRenderPass(PassDesc {
                    colors: vec![ColorAttachment {
                        view: h!(msaa),
                        resolve: Some(h!(output)),
                        load,
                        store,
                    }],
                    depth: None,
                    reads: vec![],
                    pass: passes,
                }));
                passes += 1;
                b.push(EndRenderPass);
            }
        }
    }
    for texture in [source, output, rendered] {
        b.push(ReadTexture {
            texture: h!(texture),
            into: reads,
        });
        reads += 1;
    }
    b.cut();
    for (kind, index) in b.live.clone().into_iter().rev() {
        b.push(Destroy(kind, Handle::new(index, 1)));
    }
    b.cut();
    b.frames
}

/// Every command kind by name. A new command without a name here does not compile.
#[cfg(test)]
pub fn command_kind(c: &Command) -> &'static str {
    use Command::*;
    match c {
        CreateBuffer(..) => "buffer",
        CreateTexture(..) => "texture",
        CreateTextureView(..) => "view",
        CreateSampler(..) | CreateAnisotropicSampler(..) => "sampler",
        CreateShaderModule(..) => "source",
        CreateBakedShaderModule(..) => "baked",
        CreateBindGroupLayout(..) => "group layout",
        CreateBindGroup(..) => "group",
        CreatePipelineLayout(..) => "pipeline layout",
        CreateRenderPipeline(..) => "pipeline",
        Destroy(..) => "destroy",
        WriteBuffer { .. } => "buffer write",
        WriteTexture(..) => "image write",
        BeginRenderPass(..) => "pass",
        SetPipeline(..) => "bind pipeline",
        SetBindGroup(..) => "bind group",
        SetVertexBuffer(..) => "vertex buffer",
        SetIndexBuffer(..) => "index buffer",
        SetViewport(..) => "viewport",
        SetScissor(..) => "scissor",
        SetBlendConstant(..) => "blend constant",
        Draw(..) => "draw",
        DrawIndexed(..) => "indexed",
        DrawIndirect(..) => "indirect",
        DrawIndexedIndirect(..) => "indexed indirect",
        EndRenderPass => "end pass",
        ReadTexture { .. } => "readback",
        CopyTexture { .. } => "image copy",
        Present { .. } => "present",
        CreateMipTexture(..) => "mips",
        WriteTextureMip(..) => "mip write",
        CreateComputePipeline(..) => "compute pipeline",
        BeginComputePass(..) => "compute pass",
        SetComputePipeline(..) => "bind compute pipeline",
        SetComputeBindGroup(..) => "compute bind group",
        DispatchWorkgroups(..) => "dispatch",
        DispatchWorkgroupsIndirect(..) => "indirect dispatch",
        EndComputePass => "end compute pass",
        ReadBuffer { .. } => "buffer readback",
        CreateTextureViewMip { .. } => "mip view",
    }
}
