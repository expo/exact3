//! One triangle. Binding sizes come from reflection, the layouts from the game.
use crate::corpus::Variant;
use exact_gpu_device::*;
use std::time::{Duration, Instant};

pub const DEPTH_PROBE: &str = include_str!("depth_probe.wgsl");

pub fn observes_multisampled_depth(v: &Variant) -> bool {
    v.desc.samples != SampleCount::One && v.desc.targets.is_empty()
}

pub struct DrawFrame {
    pub frame: Frame,
    pub colour: Format,
}

struct Build {
    frame: Frame,
    next: u32,
    reads: Vec<Handle<Texture>>,
    retire: Vec<Command>,
}
impl Build {
    fn handle<T>(&mut self, kind: Kind) -> Handle<T> {
        self.next += 1;
        self.retire
            .push(Command::Destroy(kind, Handle::new(self.next, 1)));
        Handle::new(self.next, 1)
    }
    fn bytes(&mut self, b: &[u8]) -> ByteRange {
        let offset = self.frame.bytes.len() as u32;
        self.frame.bytes.extend(b);
        ByteRange {
            offset,
            length: b.len() as u32,
        }
    }
    fn cmd(&mut self, c: Command) {
        self.frame.commands.push(c);
    }
    fn buffer(&mut self, data: &[u8], usage: BufferUsage) -> Handle<Buffer> {
        let buffer = self.handle(Kind::Buffer);
        self.cmd(Command::CreateBuffer(
            buffer,
            BufferDesc {
                size: data.len() as u64,
                usage: usage | BufferUsage::COPY_DST,
            },
        ));
        let bytes = self.bytes(data);
        self.cmd(Command::WriteBuffer {
            buffer,
            offset: 0,
            bytes,
        });
        buffer
    }
    fn texture(
        &mut self,
        format: Format,
        usage: TextureUsage,
        samples: SampleCount,
        layers: u32,
    ) -> (Handle<Texture>, Handle<TextureView>) {
        let t = self.handle(Kind::Texture);
        let v = self.handle(Kind::TextureView);
        self.cmd(Command::CreateTexture(
            t,
            TextureDesc {
                size: Size {
                    width: 4,
                    height: 4,
                },
                format,
                usage,
                samples,
                layers,
            },
        ));
        self.cmd(Command::CreateTextureView(v, t));
        (t, v)
    }
    fn colour(
        &mut self,
        format: Format,
        samples: SampleCount,
    ) -> (Handle<Texture>, ColorAttachment) {
        let attachment = TextureUsage::RENDER_ATTACHMENT;
        let readable = attachment | TextureUsage::COPY_SRC;
        let multisampled = samples != SampleCount::One;
        let usage = if multisampled { attachment } else { readable };
        let (texture, view) = self.texture(format, usage, samples, 0);
        let resolve = multisampled.then(|| self.texture(format, readable, SampleCount::One, 0));
        (
            resolve.map_or(texture, |(t, _)| t),
            ColorAttachment {
                view,
                resolve: resolve.map(|(_, v)| v),
                load: ColorLoad::Clear([1., 0., 1., 1.].map(Scalar::new)),
                store: Store::Store,
            },
        )
    }

    fn depth_probe(
        &mut self,
        desc: &PipelineDesc,
    ) -> (Handle<RenderPipeline>, Handle<Texture>, ColorAttachment) {
        let shader = self.handle(Kind::ShaderModule);
        self.cmd(Command::CreateBakedShaderModule(
            shader,
            exact_gpu_manifest::shader_text_key(DEPTH_PROBE),
            Default::default(),
        ));
        let layout = self.handle(Kind::PipelineLayout);
        self.cmd(Command::CreatePipelineLayout(layout, vec![]));
        let vertex_entry = self.bytes(b"depth_probe_vertex");
        let fragment_entry = self.bytes(b"depth_probe_fragment");
        let pipeline = self.handle(Kind::RenderPipeline);
        self.cmd(Command::CreateRenderPipeline(
            pipeline,
            PipelineDesc {
                layout,
                shader,
                vertex_entry,
                fragment_entry: Some(fragment_entry),
                vertices: vec![],
                targets: vec![ColorTarget {
                    format: Format::Rgba8Unorm,
                    blend: None,
                    write_mask: 15,
                }],
                depth: Some(DepthState {
                    format: desc.depth.as_ref().unwrap().format,
                    write: false,
                    compare: Compare::NotEqual,
                    stencil: Default::default(),
                    bias_constant: 0,
                    bias_slope: Scalar::new(0.),
                }),
                topology: Topology::TriangleList,
                strip_index: None,
                samples: desc.samples,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ));
        let (read, mut colour) = self.colour(Format::Rgba8Unorm, desc.samples);
        colour.store = Store::Discard;
        (pipeline, read, colour)
    }
    fn resource(
        &mut self,
        entry: &BindingLayout,
        group: u32,
        min: u64,
        vertex: &str,
    ) -> BindingResource {
        match entry.kind {
            BindingKind::Uniform | BindingKind::StorageRead | BindingKind::StorageReadWrite => {
                let bytes = buffer_data(group, entry.binding, min, vertex);
                let usage = if entry.kind == BindingKind::Uniform {
                    BufferUsage::UNIFORM
                } else {
                    BufferUsage::STORAGE
                };
                BindingResource::Buffer(self.buffer(&bytes, usage), 0, bytes.len() as u64)
            }
            BindingKind::Sampler | BindingKind::ComparisonSampler => {
                let h = self.handle(Kind::Sampler);
                self.cmd(Command::CreateSampler(
                    h,
                    SamplerDesc {
                        address: AddressMode::ClampToEdge,
                        mag: Filter::Nearest,
                        min: Filter::Nearest,
                        mipmap: Filter::Nearest,
                        compare: (entry.kind == BindingKind::ComparisonSampler)
                            .then_some(Compare::GreaterEqual),
                    },
                ));
                BindingResource::Sampler(h)
            }
            BindingKind::Texture | BindingKind::TextureArray => {
                let (t, v) = self.texture(
                    Format::Rgba8Unorm,
                    TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    SampleCount::One,
                    u32::from(entry.kind == BindingKind::TextureArray),
                );
                let bytes = self.bytes(&[51, 102, 153, 255].repeat(16));
                self.cmd(Command::WriteTexture(
                    t,
                    Rect {
                        x: 0,
                        y: 0,
                        width: 4,
                        height: 4,
                    },
                    bytes,
                    16,
                    0,
                ));
                self.reads.push(t);
                BindingResource::Texture(v)
            }
            BindingKind::DepthTexture => {
                let (t, v) = self.texture(
                    Format::Depth32Float,
                    TextureUsage::TEXTURE_BINDING | TextureUsage::RENDER_ATTACHMENT,
                    SampleCount::One,
                    0,
                );
                self.cmd(Command::BeginRenderPass(PassDesc {
                    colors: vec![],
                    depth: Some(depth(v)),
                    reads: vec![],
                    pass: 0,
                }));
                self.cmd(Command::EndRenderPass);
                self.reads.push(t);
                BindingResource::Texture(v)
            }
            BindingKind::TextureUnfilterable => {
                let (t, v) = self.texture(
                    Format::R32Float,
                    TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    SampleCount::One,
                    0,
                );
                self.reads.push(t);
                BindingResource::Texture(v)
            }
            BindingKind::TextureUint => {
                let (t, v) = self.texture(
                    Format::R32Uint,
                    TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    SampleCount::One,
                    0,
                );
                self.reads.push(t);
                BindingResource::Texture(v)
            }
            BindingKind::StorageTextureWriteRgba16Float
            | BindingKind::StorageTextureWriteR32Float
            | BindingKind::StorageTextureWriteRgba8Unorm => {
                let format = match entry.kind {
                    BindingKind::StorageTextureWriteRgba16Float => Format::Rgba16Float,
                    BindingKind::StorageTextureWriteR32Float => Format::R32Float,
                    _ => Format::Rgba8Unorm,
                };
                let (_t, v) =
                    self.texture(format, TextureUsage::STORAGE_BINDING, SampleCount::One, 0);
                BindingResource::Texture(v)
            }
        }
    }
}

fn depth(view: Handle<TextureView>) -> DepthAttachment {
    DepthAttachment {
        view,
        load: DepthLoad::Clear(Scalar::new(0.)),
        store: Store::Store,
    }
}

fn floats(bytes: &mut [u8], word: usize, data: &[f32]) {
    for (dst, value) in bytes[word * 4..].chunks_exact_mut(4).zip(data) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
}
fn buffer_data(group: u32, binding: u32, min: u64, vertex: &str) -> Vec<u8> {
    let mut data = vec![0; min.max(512).next_multiple_of(16) as usize];
    match (group, binding) {
        (0, 0) => {
            for i in [0, 5, 10, 15] {
                floats(&mut data, i, &[1.]);
            }
            floats(&mut data, 16, &[4., 4.]);
        }
        (0, 1 | 2) => floats(&mut data, 6, &[1., 1., 1., 1.]),
        (0, 3) if vertex == "sprite_vertex" || vertex == "mesh_vertex" => data[8..12].fill(255),
        (1, 0) if vertex == "sprite_vertex" => floats(&mut data, 0, &[1., 1., 0.5, 0.5]),
        (1, 0) if vertex == "mesh_vertex" => {
            data[12..16].fill(255);
            floats(&mut data, 7, &[1., 1., 1., 1.]);
        }
        // The first material: white and opaque, so a blended pane covers what is behind it.
        (1, 0) if vertex == "lit_vertex" || vertex == "model_vertex" => {
            floats(&mut data, 0, &[1., 1., 1., 1.])
        }
        (1, 0) if vertex == "post_vertex" => {
            // Positive radius and softness at both ends of interpolation.
            for base in [0, 32] {
                for field in 0..8 {
                    floats(&mut data, base + field * 4, &[0.5]);
                }
            }
        }
        _ => (),
    }
    data
}

fn vertices(v: &VertexLayout) -> Vec<u8> {
    let mut data = vec![0; 3 * v.stride as usize];
    for (i, [x, y]) in [[-1., -1.], [3., -1.], [-1., 3.]].into_iter().enumerate() {
        for a in &v.attributes {
            let offset = i * v.stride as usize + a.offset as usize;
            match a.format {
                VertexFormat::Float32x2 if a.location == 0 => {
                    floats(&mut data, offset / 4, &[x, y])
                }
                VertexFormat::Float32x3 if a.location == 0 => {
                    floats(&mut data, offset / 4, &[x, y, 0.5])
                }
                VertexFormat::Float32x3 => floats(&mut data, offset / 4, &[0., 0., 1.]),
                VertexFormat::Unorm8x4 => data[offset..offset + 4].fill(255),
                VertexFormat::Float32x4 => floats(&mut data, offset / 4, &[1., 1., 1., 1.]),
                _ => (),
            }
        }
    }
    data
}

pub fn make(v: &Variant, reflection: &ShaderReflection, base: u32) -> DrawFrame {
    let mut b = Build {
        frame: Frame {
            bytes: v.bytes.clone(),
            commands: vec![],
        },
        next: base,
        reads: vec![],
        retire: vec![],
    };
    let mut d = v.desc.clone();
    let vertex = v.entry(d.vertex_entry);
    d.shader = b.handle(Kind::ShaderModule);
    b.cmd(Command::CreateBakedShaderModule(
        d.shader,
        reflection.key,
        Default::default(),
    ));
    let mut layouts = Vec::new();
    let mut groups = Vec::new();
    let layout = smallest(v);
    for (i, entries) in layout.groups.iter().enumerate() {
        let layout = b.handle(Kind::BindGroupLayout);
        b.cmd(Command::CreateBindGroupLayout(layout, entries.clone()));
        let mut bindings = vec![];
        for e in entries {
            let min = reflection
                .entries
                .iter()
                .flat_map(|e| &e.bindings)
                .filter(|r| r.group == i as u32 && r.binding == e.binding)
                .map(|r| r.min_binding_size)
                .max()
                .unwrap_or(0);
            bindings.push(Binding {
                binding: e.binding,
                resource: b.resource(e, i as u32, min, vertex),
            });
        }
        let group = b.handle(Kind::BindGroup);
        b.cmd(Command::CreateBindGroup(group, layout, bindings));
        layouts.push(layout);
        groups.push(group);
    }
    d.layout = b.handle(Kind::PipelineLayout);
    b.cmd(Command::CreatePipelineLayout(d.layout, layouts));
    let pipeline = b.handle(Kind::RenderPipeline);
    b.cmd(Command::CreateRenderPipeline(pipeline, d.clone()));
    let mut streams = vec![];
    for layout in &d.vertices {
        let data = vertices(layout);
        streams.push((b.buffer(&data, BufferUsage::VERTEX), data.len() as u64));
    }
    let mut colors = vec![];
    let mut read = None;
    let samples = d.samples;
    let attachment = TextureUsage::RENDER_ATTACHMENT;
    let readable = attachment | TextureUsage::COPY_SRC;
    for target in &d.targets {
        let (texture, color) = b.colour(target.format, samples);
        read = Some((texture, target.format));
        colors.push(color);
    }
    let depth = d.depth.as_ref().map(|d| {
        let single_depth = read.is_none() && samples == SampleCount::One;
        let usage = if single_depth { readable } else { attachment };
        let (t, v) = b.texture(d.format, usage, samples, 0);
        if single_depth {
            read = Some((t, d.format));
        }
        depth(v)
    });
    let probe = observes_multisampled_depth(v).then(|| b.depth_probe(&d));
    let reads = std::mem::take(&mut b.reads);
    b.cmd(Command::BeginRenderPass(PassDesc {
        colors,
        depth: depth.clone(),
        reads,
        pass: 1,
    }));
    b.cmd(Command::SetPipeline(pipeline));
    for (i, g) in groups.into_iter().enumerate() {
        b.cmd(Command::SetBindGroup(i as u32, g));
    }
    for (i, (buffer, n)) in streams.into_iter().enumerate() {
        b.cmd(Command::SetVertexBuffer(i as u32, buffer, 0, n));
    }
    b.cmd(Command::Draw(
        Span { start: 0, end: 3 },
        Span { start: 0, end: 1 },
    ));
    b.cmd(Command::EndRenderPass);
    if let Some((pipeline, texture, colour)) = probe {
        // A sample contributes green only where the depth draw changed its clear value.
        let depth = DepthAttachment {
            view: depth.unwrap().view,
            load: DepthLoad::Load,
            store: Store::Discard,
        };
        b.cmd(Command::BeginRenderPass(PassDesc {
            colors: vec![colour],
            depth: Some(depth),
            reads: vec![],
            pass: 2,
        }));
        b.cmd(Command::SetPipeline(pipeline));
        b.cmd(Command::Draw(
            Span { start: 0, end: 3 },
            Span { start: 0, end: 1 },
        ));
        b.cmd(Command::EndRenderPass);
        read = Some((texture, Format::Rgba8Unorm));
    }
    let (texture, colour) = read.unwrap();
    b.cmd(Command::ReadTexture { texture, into: 1 });
    b.frame.commands.extend(b.retire.into_iter().rev());
    DrawFrame {
        frame: b.frame,
        colour,
    }
}

pub fn reference_frame(mut frame: Frame, text: &str) -> Frame {
    let probe = exact_gpu_manifest::shader_text_key(DEPTH_PROBE);
    for command in &mut frame.commands {
        if let Command::CreateBakedShaderModule(handle, key, caps) = *command {
            let source = if key == probe { DEPTH_PROBE } else { text };
            let offset = frame.bytes.len() as u32;
            frame.bytes.extend_from_slice(source.as_bytes());
            let length = source.len() as u32;
            *command = Command::CreateShaderModule(handle, ByteRange { offset, length }, caps);
        }
    }
    frame
}

/// The variant's pipeline and what it is made from, then destroyed: no resource, no draw.
pub fn pipeline_only(v: &Variant, reflection: &ShaderReflection, base: u32) -> Frame {
    let mut b = Build {
        frame: Frame {
            bytes: v.bytes.clone(),
            commands: vec![],
        },
        next: base,
        reads: vec![],
        retire: vec![],
    };
    let mut d = v.desc.clone();
    d.shader = b.handle(Kind::ShaderModule);
    b.cmd(Command::CreateBakedShaderModule(
        d.shader,
        reflection.key,
        Default::default(),
    ));
    let layout = smallest(v);
    let mut layouts = Vec::new();
    for entries in &layout.groups {
        let layout = b.handle(Kind::BindGroupLayout);
        b.cmd(Command::CreateBindGroupLayout(layout, entries.clone()));
        layouts.push(layout);
    }
    d.layout = b.handle(Kind::PipelineLayout);
    b.cmd(Command::CreatePipelineLayout(d.layout, layouts));
    let pipeline = b.handle(Kind::RenderPipeline);
    b.cmd(Command::CreateRenderPipeline(pipeline, d));
    b.frame.commands.extend(b.retire.into_iter().rev());
    b.frame
}

/// The recorded binding layout with the fewest bindings, which every draw here uses.
fn smallest(v: &Variant) -> &crate::corpus::GroupLayout {
    v.layouts
        .values()
        .min_by_key(|l| l.groups.iter().map(Vec::len).sum::<usize>())
        .unwrap()
}

/// Whether a four-by-four readback differs from the clear colour at any pixel; a readback
/// of another size is refused.
pub fn changed(bytes: &[u8], f: Format) -> Result<bool, String> {
    let clear: &[u8] = match f {
        Format::Bgra8Unorm
        | Format::Bgra8UnormSrgb
        | Format::Rgba8Unorm
        | Format::Rgba8UnormSrgb => &[255, 0, 255, 255],
        Format::Rgba16Float => &[0, 60, 0, 0, 0, 60, 0, 60],
        Format::Depth32Float | Format::R32Float | Format::R32Uint => &[0; 4],
        Format::Rg16Float => &[0; 4],
        Format::R8Unorm => &[255],
        Format::Astc4x4Unorm
        | Format::Astc4x4UnormSrgb
        | Format::Astc8x8Unorm
        | Format::Astc8x8UnormSrgb
        | Format::Bc7RgbaUnorm
        | Format::Bc7RgbaUnormSrgb => {
            return Err("compressed texture readback is unsupported".into());
        }
    };
    if bytes.len() != 16 * clear.len() {
        return Err(format!("a readback of {} bytes", bytes.len()));
    }
    Ok(bytes.chunks_exact(clear.len()).any(|p| p != clear))
}

pub enum Outcome {
    Pixels(Vec<u8>),
    Committed,
    Refused(String),
}

/// Waits for the frame's readback, or for its commit when it reads nothing back.
pub fn submit(
    device: &mut (impl Device + ?Sized),
    frame: &Frame,
    id: u64,
) -> Result<Outcome, String> {
    submit_with_timeout(device, frame, id, Duration::from_secs(20))
}

pub fn submit_with_timeout(
    device: &mut (impl Device + ?Sized),
    frame: &Frame,
    id: u64,
    timeout: Duration,
) -> Result<Outcome, String> {
    let id = SubmissionId(id);
    let reads = frame
        .commands
        .iter()
        .any(|c| matches!(c, Command::ReadTexture { .. }));
    let mut pipelines = frame
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::CreateRenderPipeline(handle, _) => Some(*handle),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>();
    device.submit(id, frame);
    let start = Instant::now();
    let mut committed = 0;
    let mut pixels = None;
    loop {
        for reply in device.poll() {
            if reply.submission != id {
                return Err(format!("unexpected submission {:?}", reply.submission));
            }
            match reply.body {
                ReplyBody::PipelineReady(handle) => {
                    if !pipelines.remove(&handle) {
                        return Err(format!("unexpected pipeline readiness {handle:?}"));
                    }
                }
                ReplyBody::Committed => committed += 1,
                ReplyBody::Refused(r) => {
                    return Ok(Outcome::Refused(format!(
                        "command {}: {}",
                        r.command_index, r.reason
                    )));
                }
                ReplyBody::Readback {
                    id: 1,
                    width: 4,
                    height: 4,
                    bytes,
                    ..
                } if reads && pipelines.is_empty() && committed == 1 && pixels.is_none() => {
                    pixels = Some(bytes);
                }
                ReplyBody::PassTime { .. } => (),
                other => return Err(format!("unexpected reply {other:?}")),
            }
        }
        if let Some(bytes) = pixels {
            return Ok(Outcome::Pixels(bytes));
        }
        if !reads && pipelines.is_empty() && committed == 1 {
            return Ok(Outcome::Committed);
        }
        if start.elapsed() >= timeout {
            return Err("submission timed out".into());
        }
        // A software queue can use this CPU while the readback is pending.
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub fn priority(v: &Variant) -> (bool, u8, bool, bool, bool) {
    let vertex = v.entry(v.desc.vertex_entry);
    let frag = v.desc.fragment_entry.map(|r| v.entry(r));
    (
        !v.desc.targets.is_empty(),
        match vertex {
            "model_vertex" => 4,
            "lit_vertex" | "sprite_vertex" => 3,
            "particle_vertex" => 1,
            _ => 2,
        },
        frag.is_some_and(|s| s == "lit_opaque_sun" || s == "lit_opaque" || s == "post_fragment_0"),
        v.desc.cull == Cull::None,
        v.desc.depth.as_ref().is_some_and(|d| d.write),
    )
}

/// Byte-equal readbacks of the reference and a native executor, and whether the draw changed any pixel from the clear colour.
pub fn parity(reference: &[u8], native: &[u8], colour: Format) -> Result<bool, String> {
    if reference.len() != native.len() {
        return Err(format!(
            "readback lengths {} and {}",
            reference.len(),
            native.len()
        ));
    }
    if let Some(i) = reference.iter().zip(native).position(|(a, b)| a != b) {
        return Err(format!(
            "byte {i} reference {} native {}",
            reference[i], native[i]
        ));
    }
    changed(reference, colour)
}
