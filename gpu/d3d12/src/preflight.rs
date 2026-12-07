//! Direct3D 12 checks that run inside shared validation, in command order, before any
//! native call: what the runtime would refuse, what reads outside a binding or a bound slice,
//! and what the executor does not grant, each refused by name with its fix (LLP 1187 D2).
use crate::{D3d12Device, convert, objects::Object};
use exact_gpu_device::*;
use exact_gpu_manifest::{dxil::BakedDxilShader, serves, vertex_layouts_digest};
use std::{collections::BTreeMap, rc::Rc};
use windows::Win32::Graphics::Direct3D12::*;

/// The interface's comparison limit for buffer binding offsets, which the constant buffer
/// view placement alignment (256 bytes) also requires.
const OFFSET_ALIGNMENT: u64 = 256;
/// `D3D12_REQ_CONSTANT_BUFFER_ELEMENT_COUNT` 16-byte elements.
const CONSTANT_BUFFER_LIMIT: u64 = 65_536;
/// The largest buffer: within the runtime's resource size requirement
/// (`D3D12_REQ_RESOURCE_SIZE_IN_MEGABYTES_EXPRESSION_C_TERM`, 2,048 MiB), so every byte range
/// of it, rounded up to 256 bytes, fits the 32-bit lengths of native views.
pub(crate) const BUFFER_LIMIT: u64 =
    (D3D12_REQ_RESOURCE_SIZE_IN_MEGABYTES_EXPRESSION_C_TERM as u64) << 20;
/// The input assembler's largest vertex stride and attribute offset.
const STRIDE_LIMIT: u64 = 2048;
/// A vertex stage's output and a pixel stage's input registers, four components each, and
/// the render targets.
const INTERFACE_LIMITS: [u32; 3] = [32 * 4, 32 * 4, D3D12_SIMULTANEOUS_RENDER_TARGET_COUNT];

/// Each reflected buffer binding's least size, by (group, binding).
pub(crate) type Minimums = BTreeMap<(u32, u32), u64>;

/// The least size of each buffer binding the entries at `entries` reflect.
pub(crate) fn minimums(shader: &BakedDxilShader, entries: &[usize]) -> Minimums {
    let mut out = Minimums::new();
    for b in entries
        .iter()
        .flat_map(|&e| &shader.reflection.entries[e].bindings)
    {
        if b.min_binding_size != 0 {
            let size = out.entry((b.group, b.binding)).or_default();
            *size = (*size).max(b.min_binding_size);
        }
    }
    out
}

/// The alignment of a vertex attribute's address: its component size, which the input
/// assembler requires of the view's address plus the attribute's offset.
fn vertex_alignment(format: VertexFormat) -> u64 {
    if format == VertexFormat::Unorm8x4 {
        1
    } else {
        4
    }
}

fn vertex_width(format: VertexFormat) -> u64 {
    match format {
        VertexFormat::Float32 | VertexFormat::Uint32 | VertexFormat::Unorm8x4 => 4,
        VertexFormat::Float32x2 => 8,
        VertexFormat::Float32x3 => 12,
        VertexFormat::Float32x4 => 16,
    }
}

/// What a pass has bound so far.
#[derive(Default)]
struct Pass {
    extent: Option<(Size, SampleCount)>,
    pipeline: Option<u32>,
    /// Each slot's vertex buffer offset and size.
    vertices: BTreeMap<u32, (u64, u64)>,
    index: Option<(IndexFormat, u64)>,
}

pub(crate) struct Preflight<'a> {
    device: &'a D3d12Device,
    frame: &'a Frame,
    /// Shader modules this frame creates, by handle index.
    modules: BTreeMap<u32, Rc<BakedDxilShader>>,
    /// Whether each sampler this frame creates compares.
    samplers: BTreeMap<u32, bool>,
    /// The minimums of pipelines this frame creates.
    minimums: BTreeMap<u32, Minimums>,
    pass: Pass,
}

fn require(yes: bool, reason: &str) -> Result<(), String> {
    if yes { Ok(()) } else { Err(reason.into()) }
}

impl<'a> Preflight<'a> {
    pub fn new(device: &'a D3d12Device, frame: &'a Frame) -> Self {
        Self {
            device,
            frame,
            modules: BTreeMap::new(),
            samplers: BTreeMap::new(),
            minimums: BTreeMap::new(),
            pass: Pass::default(),
        }
    }

    fn live(&self, kind: Kind, index: u32) -> Option<&'a Object> {
        self.device.objects.get(&(kind as u32, index))
    }

    fn module(&self, index: u32) -> Rc<BakedDxilShader> {
        if let Some(m) = self.modules.get(&index) {
            return m.clone();
        }
        match self.live(Kind::ShaderModule, index) {
            Some(Object::Shader(s)) => s.clone(),
            _ => unreachable!("validated shader module"),
        }
    }

    fn compares(&self, index: u32) -> bool {
        self.samplers.get(&index).copied().unwrap_or_else(|| {
            matches!(
                self.live(Kind::Sampler, index),
                Some(Object::Sampler(_, true))
            )
        })
    }

    fn pipeline_minimums(&self, index: u32) -> Option<&Minimums> {
        self.minimums
            .get(&index)
            .or_else(|| match self.live(Kind::RenderPipeline, index) {
                Some(Object::Pipeline(p)) => Some(&p.minimums),
                _ => None,
            })
    }

    pub fn command(&mut self, c: &Command, view: ValidationView<'_, '_>) -> Result<(), String> {
        use Command::*;
        match c {
            CreateComputePipeline(..)
            | BeginComputePass(..)
            | SetComputePipeline(..)
            | SetComputeBindGroup(..)
            | DispatchWorkgroups(..)
            | DispatchWorkgroupsIndirect(..)
            | EndComputePass
            | ReadBuffer { .. }
            | CreateTextureViewMip { .. } => {
                return Err(
                    "Direct3D 12 compute/mip-view/buffer-readback is not yet enabled; fix: use exact-gpu-wgpu"
                        .into(),
                );
            }
            CreateTexture(_, d) | CreateMipTexture(_, d, _)
                if d.usage.contains(TextureUsage::STORAGE_BINDING) =>
            {
                return Err(
                    "Direct3D 12 STORAGE_BINDING texture is not yet enabled; fix: use exact-gpu-wgpu"
                        .into(),
                );
            }
            CreateBindGroupLayout(_, entries)
                if entries.iter().any(|e| {
                    e.visibility == Stages::Compute
                        || matches!(
                            e.kind,
                            BindingKind::StorageReadWrite
                                | BindingKind::StorageTextureWriteRgba16Float
                                | BindingKind::StorageTextureWriteR32Float
                                | BindingKind::StorageTextureWriteRgba8Unorm
                                | BindingKind::TextureUnfilterable
                                | BindingKind::TextureUint
                        )
                }) =>
            {
                return Err(
                    "Direct3D 12 compute binding layout is not yet enabled; fix: use exact-gpu-wgpu"
                        .into(),
                );
            }
            CreateShaderModule(..) => {
                return Err(
                    "Direct3D 12 compiles no WGSL; fix: run the DXIL bake and create the module by key"
                        .into(),
                );
            }
            CreateBakedShaderModule(h, key, _) => {
                let shader = self.device.shaders.get(key).ok_or(
                    "unknown DXIL shader key; fix: register the baked shader before creating its module",
                )?;
                self.modules.insert(h.index, shader.clone());
            }
            Present {
                target: PresentTarget::CompletedImage(_),
            } => {
                return Err(
                    "Direct3D 12 completed-image presentation unavailable; fix: present to an attached surface or a shared texture"
                        .into(),
                );
            }
            Present {
                target: PresentTarget::Surface { surface, texture },
            } => {
                let s = &self.device.surfaces[&surface.0];
                let d = view.texture(texture)?;
                require(
                    d.format == s.format && d.size == s.size,
                    "Direct3D 12 surface present copies a texture of the surface's format and size; fix: present one, or resize the surface first",
                )?;
            }
            CreateBuffer(_, d) => require(
                d.size <= BUFFER_LIMIT,
                "Direct3D 12 buffer limit; fix: make buffers of at most 2 GiB",
            )?,
            CreateTexture(_, d) | CreateMipTexture(_, d, _) => self.texture(d)?,
            CreateSampler(h, d) | CreateAnisotropicSampler(h, d, _) => {
                self.samplers.insert(h.index, d.compare.is_some());
            }
            CreateBindGroup(_, layout, entries) => {
                let layout = view.bindings(layout)?;
                for entry in entries {
                    let kind = layout
                        .iter()
                        .find(|l| l.binding == entry.binding)
                        .ok_or("validated binding")?
                        .kind;
                    match entry.resource {
                        BindingResource::Buffer(_, offset, size) => {
                            require(
                                offset % OFFSET_ALIGNMENT == 0,
                                "Direct3D 12 buffer binding offset; fix: align binding offsets to 256 bytes",
                            )?;
                            require(
                                kind != BindingKind::Uniform || size <= CONSTANT_BUFFER_LIMIT,
                                "Direct3D 12 constant buffer limit; fix: bind at most 65,536 bytes as a uniform",
                            )?;
                            // A storage view holds whole words, and no storage type is shorter.
                            require(
                                kind != BindingKind::StorageRead || size >= 4,
                                "Direct3D 12 storage binding below one word; fix: bind at least four bytes",
                            )?;
                        }
                        BindingResource::Texture(v) => {
                            let desc = view.attachment(&v)?;
                            require(
                                desc.samples == SampleCount::One
                                    && (desc.format == Format::Depth32Float)
                                        == (kind == BindingKind::DepthTexture),
                                "Direct3D 12 sampled texture kind mismatch; fix: use a single-sample view of the declared kind",
                            )?;
                        }
                        BindingResource::Sampler(s) => require(
                            self.compares(s.index) == (kind == BindingKind::ComparisonSampler),
                            "Direct3D 12 sampler kind mismatch; fix: match sampler comparison to the layout",
                        )?,
                    }
                }
            }
            CreatePipelineLayout(_, groups) => {
                // Three words of root constants, and a word for each table a group emits: one
                // for its views and one for its samplers, each only when present.
                let mut words = 3;
                let mut counts = [0; 3];
                for g in groups {
                    let (views, samplers) = crate::objects::split(view.bindings(g)?);
                    words += usize::from(!views.is_empty()) + usize::from(!samplers.is_empty());
                    let uniforms = views.iter().filter(|e| e.kind == BindingKind::Uniform);
                    counts[0] += uniforms.count();
                    counts[1] += views.len();
                    counts[2] += samplers.len();
                }
                counts[1] -= counts[0];
                require(
                    words <= D3D12_MAX_ROOT_COST as usize,
                    "Direct3D 12 root signature limit; fix: use fewer groups of views and samplers, within 64 words",
                )?;
                self.binding_tier(counts)?;
            }
            CreateRenderPipeline(h, d) => {
                let minimums = self.pipeline(d, &view)?;
                self.minimums.insert(h.index, minimums);
            }
            BeginRenderPass(p) => {
                let first = p
                    .colors
                    .first()
                    .map(|a| a.view)
                    .or_else(|| p.depth.as_ref().map(|a| a.view))
                    .ok_or("empty render pass; fix: attach a color or depth texture")?;
                require(
                    p.colors.len() <= D3D12_SIMULTANEOUS_RENDER_TARGET_COUNT as usize,
                    "Direct3D 12 render target limit; fix: attach at most eight colors",
                )?;
                let attachment = view.attachment(&first)?;
                self.pass = Pass {
                    extent: Some((attachment.size, attachment.samples)),
                    ..Pass::default()
                };
            }
            SetPipeline(h) => self.pass.pipeline = Some(h.index),
            SetVertexBuffer(slot, _, offset, size) => {
                self.pass.vertices.insert(*slot, (*offset, *size));
            }
            SetIndexBuffer(_, format, _, size) => self.pass.index = Some((*format, *size)),
            SetScissor(r) => {
                let (size, _) = self.pass.extent.ok_or("validated pass")?;
                require(
                    r.x.checked_add(r.width).is_some_and(|v| v <= size.width)
                        && r.y.checked_add(r.height).is_some_and(|v| v <= size.height),
                    "scissor exceeds attachment bounds; fix: clip it to the render target",
                )?;
            }
            SetViewport(v) => {
                let (x, y, w, h) = (v.x.value(), v.y.value(), v.width.value(), v.height.value());
                let (lower, upper) = (
                    D3D12_VIEWPORT_BOUNDS_MIN as f32,
                    D3D12_VIEWPORT_BOUNDS_MAX as f32,
                );
                require(
                    x >= lower && y >= lower && x + w <= upper && y + h <= upper,
                    "Direct3D 12 viewport bounds; fix: keep the viewport within -32,768 to 32,767",
                )?;
            }
            Draw(..) | DrawIndexed(..) => self.draw(c, &view)?,
            _ => {}
        }
        Ok(())
    }

    /// The descriptor limits of the device's resource binding tier, given a layout's uniform,
    /// shader resource and sampler bindings. Every table is visible to every stage, so each
    /// stage sees them all. Tiers 1 and 2 allow 14 constant buffer views a stage, tier 1 also
    /// 128 shader resource views and 16 samplers; tier 3 is bounded by the heaps.
    fn binding_tier(&self, [uniforms, resources, samplers]: [usize; 3]) -> Result<(), String> {
        #[cfg(test)]
        if self.device.seed == crate::tests::Seed::IgnoreBindingTier {
            return Ok(());
        }
        let tier = self.device.cx().binding_tier;
        for (count, limit, kind, tiers) in [
            (uniforms, 14, "uniform", 2),
            (resources, 128, "storage or texture", 1),
            (samplers, 16, "sampler", 1),
        ] {
            if tier <= tiers && count > limit {
                return Err(format!(
                    "Direct3D 12 resource binding tier {tier} allows {limit} {kind} bindings a pipeline layout, not {count}; fix: use at most {limit} across its groups"
                ));
            }
        }
        Ok(())
    }

    /// The runtime's texture limits and the format's support for each use, before any
    /// allocation.
    fn texture(&self, d: &TextureDesc) -> Result<(), String> {
        let cx = self.device.cx();
        require(
            d.samples != SampleCount::Two,
            "Direct3D 12 two-sample textures are not granted; fix: use one or four samples",
        )?;
        require(
            d.size.width <= D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION
                && d.size.height <= D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION
                && d.layers <= D3D12_REQ_TEXTURE2D_ARRAY_AXIS_DIMENSION,
            "Direct3D 12 texture limit; fix: use at most 16,384 texels a side and 2,048 layers",
        )?;
        let attachment = d.usage.contains(TextureUsage::RENDER_ATTACHMENT);
        require(
            d.samples == SampleCount::One || attachment,
            "multisampled texture needs attachment usage; fix: use one sample or declare RENDER_ATTACHMENT",
        )?;
        let target = convert::view_format(d.format);
        let role = if d.format == Format::Depth32Float {
            D3D12_FORMAT_SUPPORT1_DEPTH_STENCIL
        } else {
            D3D12_FORMAT_SUPPORT1_RENDER_TARGET
        };
        require(
            (!attachment || cx.supports(target, role))
                && (!d.usage.contains(TextureUsage::TEXTURE_BINDING)
                    || cx.supports(
                        convert::shader_format(d.format),
                        D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE,
                    ))
                && (d.samples != SampleCount::Four || cx.four_samples(target)),
            "Direct3D 12 format unsupported for this usage or sample count; fix: choose another format",
        )
    }

    /// The baked record must hold both entries for these vertex layouts, every binding the
    /// entries reflect must be in the pipeline layout with its kind and stage, the fragment
    /// entry must read only what the vertex entry writes, and every target, attribute and
    /// count must be within the runtime's limits. Returns the binding minimums.
    fn pipeline(
        &self,
        d: &PipelineDesc,
        view: &ValidationView<'_, '_>,
    ) -> Result<Minimums, String> {
        let cx = self.device.cx();
        require(
            d.vertices.len() <= D3D12_IA_VERTEX_INPUT_RESOURCE_SLOT_COUNT as usize
                && d.targets.len() <= D3D12_SIMULTANEOUS_RENDER_TARGET_COUNT as usize,
            "Direct3D 12 vertex buffer or target count; fix: use at most 32 vertex buffers and 8 targets",
        )?;
        let mut locations = std::collections::BTreeSet::new();
        for layout in &d.vertices {
            require(
                layout.stride <= STRIDE_LIMIT,
                "Direct3D 12 vertex stride limit; fix: use a stride of at most 2,048 bytes",
            )?;
            for a in &layout.attributes {
                let align = vertex_alignment(a.format);
                if a.offset % align != 0 || layout.stride % align != 0 {
                    return Err(format!(
                        "Direct3D 12 vertex attribute address unaligned; fix: align offset and stride to {align} bytes"
                    ));
                }
                require(
                    a.offset < STRIDE_LIMIT
                        && a.location < D3D12_IA_VERTEX_INPUT_STRUCTURE_ELEMENT_COUNT
                        && locations.insert(a.location),
                    "Direct3D 12 vertex attribute limit or duplicate location; fix: use distinct locations below 32 and offsets below 2,048",
                )?;
            }
        }
        let four = d.samples == SampleCount::Four;
        for t in &d.targets {
            let format = convert::view_format(t.format);
            let needs = if t.blend.is_some() {
                D3D12_FORMAT_SUPPORT1(
                    D3D12_FORMAT_SUPPORT1_RENDER_TARGET.0 | D3D12_FORMAT_SUPPORT1_BLENDABLE.0,
                )
            } else {
                D3D12_FORMAT_SUPPORT1_RENDER_TARGET
            };
            require(
                cx.supports(format, needs) && (!four || cx.four_samples(format)),
                "Direct3D 12 target format lacks rendering, blending or this sample count; fix: choose another target format",
            )?;
        }
        if d.depth.is_some() && four {
            require(
                cx.four_samples(convert::view_format(Format::Depth32Float)),
                "Direct3D 12 depth format lacks this sample count; fix: use one sample",
            )?;
        }
        let shader = self.module(d.shader.index);
        let digest = vertex_layouts_digest(&d.vertices);
        require(
            shader.vertex_layouts.contains(&digest),
            "vertex layouts not baked for this DXIL shader; fix: bake the shader with the pipeline's vertex layouts",
        )?;
        let name = |range: ByteRange| arena(self.frame, range);
        let entry = |range: ByteRange, stage: Stages| -> Result<usize, String> {
            let wanted = name(range)?;
            shader
                .reflection
                .entries
                .iter()
                .position(|e| e.stage == stage && e.name.as_bytes() == wanted)
                .ok_or_else(|| {
                    format!(
                        "DXIL shader has no {stage:?} entry {:?}; fix: bake the entry the pipeline names",
                        String::from_utf8_lossy(wanted)
                    )
                })
        };
        let vertex = entry(d.vertex_entry, Stages::Vertex)?;
        require(
            serves(&shader.reflection.entries[vertex], &d.vertices),
            "vertex layouts do not supply every input of the DXIL vertex entry; fix: add the missing attributes",
        )?;
        let fragment = d
            .fragment_entry
            .map(|f| entry(f, Stages::Fragment))
            .transpose()?;
        shader.interfaces[vertex]
            .pair(
                fragment.map(|f| &shader.interfaces[f]),
                INTERFACE_LIMITS,
                d.targets.len(),
            )
            .map_err(|e| e.replacen("Vulkan", "Direct3D 12", 1))?;
        let groups = view.layout(&d.layout)?;
        let entries: Vec<_> = std::iter::once(vertex).chain(fragment).collect();
        for &e in &entries {
            let stage = shader.reflection.entries[e].stage;
            for b in &shader.reflection.entries[e].bindings {
                let layout = groups
                    .get(b.group as usize)
                    .map(|g| view.bindings(g))
                    .transpose()?
                    .and_then(|entries| entries.iter().find(|l| l.binding == b.binding));
                if !layout.is_some_and(|l| {
                    l.kind == b.kind
                        && (l.visibility == stage || l.visibility == Stages::VertexFragment)
                }) {
                    return Err(format!(
                        "DXIL binding group {} binding {} missing from the pipeline layout, of another kind or not visible to its stage; fix: declare it as {:?} for {stage:?}",
                        b.group, b.binding, b.kind
                    ));
                }
            }
        }
        Ok(minimums(&shader, &entries))
    }

    /// A direct draw: the pass and pipeline agree on samples, every buffer binding holds its
    /// reflected minimum, and every span stays inside the slices bound for it.
    fn draw(&self, c: &Command, view: &ValidationView<'_, '_>) -> Result<(), String> {
        let (_, pipeline) = view.drawing();
        let (_, samples) = self.pass.extent.ok_or("validated pass")?;
        require(
            samples == pipeline.samples,
            "Direct3D 12 pass sample count mismatch; fix: match samples to the pipeline",
        )?;
        let index = self.pass.pipeline.ok_or("validated pipeline")?;
        for (&(group, slot), &minimum) in self.pipeline_minimums(index).into_iter().flatten() {
            let size = view.group(group)?.iter().find_map(|b| match b.resource {
                BindingResource::Buffer(_, _, size) if b.binding == slot => Some(size),
                _ => None,
            });
            require(
                size.is_some_and(|size| size >= minimum),
                "Direct3D 12 shader buffer binding too small; fix: bind the reflected minimum bytes",
            )?;
        }
        for (slot, layout) in pipeline.vertices.iter().enumerate() {
            let (offset, _) = self.pass.vertices[&(slot as u32)];
            require(
                layout
                    .attributes
                    .iter()
                    .all(|a| offset % vertex_alignment(a.format) == 0),
                "Direct3D 12 vertex buffer offset unaligned for its attribute; fix: align the offset to the component size",
            )?;
        }
        let (span, instances, indexed) = match c {
            Command::Draw(s, i) => (s, i, false),
            Command::DrawIndexed(s, _, i) => (s, i, true),
            _ => unreachable!("direct draws only"),
        };
        require(
            instances.start == 0
                || self
                    .device
                    .table
                    .capabilities
                    .contains(Capabilities::BASE_INSTANCE),
            "ungranted BaseInstance; fix: use first instance zero or request BaseInstance",
        )?;
        if indexed {
            let (format, size) = self.pass.index.ok_or("validated index buffer")?;
            let width = if format == IndexFormat::Uint16 { 2 } else { 4 };
            require(
                u64::from(span.end) * width <= size,
                "Direct3D 12 index count exceeds the bound slice; fix: use a smaller span",
            )?;
        }
        if span.start == span.end || instances.start == instances.end {
            return Ok(());
        }
        for (slot, layout) in pipeline.vertices.iter().enumerate() {
            let end = match layout.step {
                VertexStep::Instance => instances.end,
                // An index selects any vertex; the input assembler reads zero outside the view.
                VertexStep::Vertex if indexed => continue,
                VertexStep::Vertex => span.end,
            };
            let (_, size) = self.pass.vertices[&(slot as u32)];
            for a in &layout.attributes {
                let used = u64::from(end - 1)
                    .checked_mul(layout.stride)
                    .and_then(|n| n.checked_add(a.offset + vertex_width(a.format)));
                require(
                    used.is_some_and(|used| used <= size),
                    "Direct3D 12 draw exceeds a bound vertex slice; fix: use a smaller span",
                )?;
            }
        }
        Ok(())
    }
}
