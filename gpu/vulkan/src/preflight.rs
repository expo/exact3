//! Native checks, run in command order after each shared check and before any Vulkan call
//! (LLP 1187 D2). The first failing command is the refusal's index.
use crate::{
    convert as cv,
    resources::{Object, Objects, Shader},
    slots::Slots,
    *,
};
use ash::vk;
use exact_gpu_manifest::vertex_layouts_digest;

/// The interface's comparison limit for buffer-binding offsets, which the reference and the
/// Metal preflight apply; a device's own alignment can only make it stricter.
pub(super) const BINDING_ALIGNMENT: u64 = 256;

/// Each format's image limits for every usage the executor asks for, and the features of every
/// texture and vertex format, read once at device creation so the preflight makes no Vulkan
/// call.
#[derive(Default)]
pub(super) struct Formats {
    images: BTreeMap<(vk::Format, vk::ImageUsageFlags), vk::ImageFormatProperties>,
    features: BTreeMap<vk::Format, vk::FormatProperties>,
}

impl Formats {
    fn optimal(&self, format: vk::Format) -> vk::FormatFeatureFlags {
        self.features[&format].optimal_tiling_features
    }
}

const VERTEX_FORMATS: [VertexFormat; 6] = [
    VertexFormat::Float32,
    VertexFormat::Float32x2,
    VertexFormat::Float32x3,
    VertexFormat::Float32x4,
    VertexFormat::Uint32,
    VertexFormat::Unorm8x4,
];

pub(super) fn formats(cx: &ffi::Context) -> Formats {
    use vk::{FormatFeatureFlags as F, ImageUsageFlags as U};
    let usages = [
        (U::TRANSFER_SRC, F::TRANSFER_SRC),
        (U::SAMPLED, F::SAMPLED_IMAGE),
        (U::COLOR_ATTACHMENT, F::COLOR_ATTACHMENT),
        (U::DEPTH_STENCIL_ATTACHMENT, F::DEPTH_STENCIL_ATTACHMENT),
    ];
    let mut formats = Formats::default();
    for format in VERTEX_FORMATS.map(cv::vertex) {
        formats.features.insert(format, cx.format_features(format));
    }
    for format in [
        Format::Rgba8Unorm,
        Format::Rgba8UnormSrgb,
        Format::Bgra8Unorm,
        Format::Bgra8UnormSrgb,
        Format::Depth32Float,
        Format::R8Unorm,
        Format::Rgba16Float,
        Format::Rg16Float,
        Format::R32Uint,
        Format::R32Float,
        Format::Astc4x4Unorm,
        Format::Astc4x4UnormSrgb,
        Format::Astc8x8Unorm,
        Format::Astc8x8UnormSrgb,
        Format::Bc7RgbaUnorm,
        Format::Bc7RgbaUnormSrgb,
    ] {
        let format = cv::format(format);
        // Only combinations the format's features allow are queried; others are unsupported.
        let properties = cx.format_features(format);
        formats.features.insert(format, properties);
        let features = properties.optimal_tiling_features;
        for subset in 0..1u32 << usages.len() {
            let chosen = (0..usages.len()).filter(|i| subset >> i & 1 == 1);
            let (usage, needs) = chosen.fold((U::TRANSFER_DST, F::TRANSFER_DST), |(u, f), i| {
                (u | usages[i].0, f | usages[i].1)
            });
            if features.contains(needs)
                && let Ok(limits) = cx.image_limits(format, usage)
            {
                formats.images.insert((format, usage), limits);
            }
        }
    }
    formats
}

#[derive(Default)]
struct Pass {
    size: (u32, u32),
    samples: Option<SampleCount>,
    pipeline: Option<u32>,
    /// Each bound group's handle, as index and generation.
    groups: Slots<(u32, u32)>,
    vertices: Slots<Bound>,
    index: Option<(IndexFormat, u64)>,
    /// What the bound pipeline, groups and vertex slices passed together. Nothing in a pass
    /// creates, destroys or writes, so it holds until one of the three is bound anew.
    checked: Option<Checked>,
}

/// A vertex slice: its buffer, size and offset, and whether it is the whole buffer.
#[derive(Clone, Copy, PartialEq)]
struct Bound {
    buffer: u32,
    size: u64,
    offset: u64,
    whole: bool,
}

#[derive(Clone, Copy)]
struct Checked {
    /// Whether GPU-selected fetches were found inside every slice a direct indexed draw
    /// reads, and every slice an indirect draw reads.
    slices: [bool; 2],
    /// The greatest vertex count and instance count every bound slice holds.
    held: [u64; 2],
}

pub(super) struct Preflight<'a> {
    cx: &'a ffi::Context,
    formats: &'a Formats,
    surfaces: &'a BTreeMap<u32, present::Surface>,
    offscreen: &'a BTreeMap<u32, Size>,
    live: &'a Objects,
    shaders: &'a BTreeMap<ShaderKey, Rc<Shader>>,
    frame: &'a Frame,
    caps: Capabilities,
    modules: BTreeMap<u32, ShaderKey>,
    buffer_sizes: BTreeMap<u32, u64>,
    /// This frame's samplers: comparison, and linear filtering at any level.
    samplers: BTreeMap<u32, (bool, bool)>,
    minimums: BTreeMap<u32, Minimums>,
    pass: Pass,
}

/// Each reflected buffer binding's least size, by (group, binding).
pub(super) type Minimums = BTreeMap<(u32, u32), u64>;

pub(super) fn footprint(size: Size, format: Format, max_buffer: u64) -> Result<usize, String> {
    format
        .row_bytes(size.width)
        .checked_mul(u64::from(format.block_rows(size.height)))
        .filter(|&n| n <= max_buffer)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| "Vulkan transfer footprint exceeds the host or a buffer; fix: use a smaller texture or region".into())
}

pub(super) fn binding(
    kind: BindingKind,
    offset: u64,
    size: u64,
    limits: &vk::PhysicalDeviceLimits,
) -> Result<(), String> {
    let (alignment, maximum) = if kind == BindingKind::Uniform {
        (
            limits.min_uniform_buffer_offset_alignment,
            limits.max_uniform_buffer_range,
        )
    } else {
        (
            limits.min_storage_buffer_offset_alignment,
            limits.max_storage_buffer_range,
        )
    };
    if !offset.is_multiple_of(alignment.max(BINDING_ALIGNMENT)) || size > u64::from(maximum) {
        return Err(format!(
            "Vulkan buffer binding limits; fix: align the offset to {} bytes and bind at most {maximum}",
            alignment.max(BINDING_ALIGNMENT)
        ));
    }
    Ok(())
}

/// Refuses a pipeline layout whose descriptors, summed over its sets, exceed a per-stage or a
/// per-layout limit, though each set alone may be supported.
pub(super) fn layout_totals(
    sets: &[&[BindingLayout]],
    limits: &vk::PhysicalDeviceLimits,
) -> Result<(), String> {
    if sets.len() > limits.max_bound_descriptor_sets as usize {
        return Err("Vulkan pipeline set limit; fix: reduce the number of bind groups".into());
    }
    // Uniform buffers, storage buffers, sampled images, samplers.
    let mut stages = [[0u32; 4]; 2];
    let mut layout = [0u32; 4];
    for entry in sets.iter().flat_map(|s| s.iter()) {
        let class = match entry.kind {
            BindingKind::Uniform => 0,
            BindingKind::StorageRead | BindingKind::StorageReadWrite => 1,
            BindingKind::Texture
            | BindingKind::DepthTexture
            | BindingKind::TextureArray
            | BindingKind::TextureUnfilterable
            | BindingKind::TextureUint
            | BindingKind::StorageTextureWriteRgba16Float
            | BindingKind::StorageTextureWriteR32Float
            | BindingKind::StorageTextureWriteRgba8Unorm => 2,
            BindingKind::Sampler | BindingKind::ComparisonSampler => 3,
        };
        layout[class] += 1;
        for (stage, counts) in [Stages::Vertex, Stages::Fragment]
            .into_iter()
            .zip(&mut stages)
        {
            if entry.visibility == stage || entry.visibility == Stages::VertexFragment {
                counts[class] += 1;
            }
        }
    }
    let per_stage = [
        limits.max_per_stage_descriptor_uniform_buffers,
        limits.max_per_stage_descriptor_storage_buffers,
        limits.max_per_stage_descriptor_sampled_images,
        limits.max_per_stage_descriptor_samplers,
    ];
    let per_layout = [
        limits.max_descriptor_set_uniform_buffers,
        limits.max_descriptor_set_storage_buffers,
        limits.max_descriptor_set_sampled_images,
        limits.max_descriptor_set_samplers,
    ];
    let over_stage = stages.iter().any(|counts| {
        counts.iter().zip(per_stage).any(|(n, max)| *n > max)
            || counts.iter().sum::<u32>() > limits.max_per_stage_resources
    });
    if over_stage || layout.iter().zip(per_layout).any(|(n, max)| *n > max) {
        return Err("Vulkan pipeline layout descriptor limit; fix: spread bindings over fewer stages or use fewer".into());
    }
    Ok(())
}

pub(super) fn minimums(entries: &[&ShaderEntryReflection]) -> Minimums {
    let mut minimums = Minimums::new();
    for b in entries.iter().flat_map(|e| &e.bindings) {
        if b.min_binding_size != 0 {
            let size = minimums.entry((b.group, b.binding)).or_default();
            *size = (*size).max(b.min_binding_size);
        }
    }
    minimums
}

/// The alignment of a vertex attribute's address: its component size.
fn vertex_alignment(format: VertexFormat) -> u64 {
    if format == VertexFormat::Unorm8x4 {
        1
    } else {
        4
    }
}

pub(super) fn vertex_width(format: VertexFormat) -> u64 {
    match format {
        VertexFormat::Float32 | VertexFormat::Uint32 | VertexFormat::Unorm8x4 => 4,
        VertexFormat::Float32x2 => 8,
        VertexFormat::Float32x3 => 12,
        VertexFormat::Float32x4 => 16,
    }
}

impl<'a> Preflight<'a> {
    pub fn new<M: Mode>(device: &'a GraphicsQueue<M>, frame: &'a Frame) -> Self {
        Self {
            cx: &device.cx,
            formats: &device.formats,
            surfaces: &device.surfaces,
            offscreen: &device.offscreen,
            live: &device.objects,
            shaders: &device.shaders,
            frame,
            caps: device.capabilities(),
            modules: BTreeMap::new(),
            samplers: BTreeMap::new(),
            minimums: BTreeMap::new(),
            buffer_sizes: BTreeMap::new(),
            pass: Pass::default(),
        }
    }

    fn live(&self, kind: Kind, index: u32) -> Option<&'a Object> {
        self.live.get(&(kind as u32, index))
    }

    fn shader(&self, index: u32) -> Option<&'a Shader> {
        match (
            self.modules.get(&index),
            self.live(Kind::ShaderModule, index),
        ) {
            (Some(key), _) => self.shaders.get(key).map(Rc::as_ref),
            (None, Some(Object::ShaderModule(s))) => Some(s),
            _ => None,
        }
    }

    /// The sampler's comparison and linear filtering.
    fn sampler(&self, index: u32) -> (bool, bool) {
        self.samplers.get(&index).copied().unwrap_or_else(|| {
            match self.live(Kind::Sampler, index) {
                Some(Object::Sampler(s)) => (s.compare, s.linear),
                _ => (false, false),
            }
        })
    }

    fn buffer_size(&self, index: u32) -> Option<u64> {
        self.buffer_sizes.get(&index).copied().or_else(|| {
            match self.live.get(&(Kind::Buffer as u32, index)) {
                Some(Object::Buffer(b)) => Some(b.size),
                _ => None,
            }
        })
    }

    fn pipeline_minimums(&self, index: u32) -> Option<&Minimums> {
        match (
            self.minimums.get(&index),
            self.live(Kind::RenderPipeline, index),
        ) {
            (Some(m), _) => Some(m),
            (None, Some(Object::RenderPipeline(p))) => Some(&p.minimums),
            _ => None,
        }
    }

    /// The native check of one command. A bind group and a draw, which a run of draws
    /// repeats, are answered here, where the caller's loop takes them in; `other` answers
    /// the rest.
    #[inline(always)]
    pub fn command(&mut self, c: &Command, view: ValidationView<'_, '_>) -> Result<(), String> {
        use Command::*;
        match c {
            SetBindGroup(slot, h) => {
                if *slot >= self.cx.properties.limits.max_bound_descriptor_sets {
                    return Err(
                        "Vulkan bind group slot limit; fix: use a slot inside the device limit"
                            .into(),
                    );
                }
                if self.pass.groups.set(*slot, (h.index, h.generation)) {
                    self.rebound(Rebound::Group);
                }
                Ok(())
            }
            Draw(..) | DrawIndexed(..) | DrawIndirect(..) | DrawIndexedIndirect(..) => {
                let result = self.draw(c, &view);
                #[cfg(test)]
                tests::compare_with_the_whole_check(self, c, &view, &result);
                result
            }
            _ => self.other(c, view),
        }
    }

    fn other(&mut self, c: &Command, view: ValidationView<'_, '_>) -> Result<(), String> {
        use Command::*;
        let limits = &self.cx.properties.limits;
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
                    "Vulkan compute/mip-view/buffer-readback is not yet enabled; fix: use exact-gpu-wgpu"
                        .into(),
                );
            }
            CreateTexture(_, d) | CreateMipTexture(_, d, _)
                if d.usage.contains(TextureUsage::STORAGE_BINDING) =>
            {
                return Err(
                    "Vulkan STORAGE_BINDING texture is not yet enabled; fix: use exact-gpu-wgpu"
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
                    "Vulkan compute binding layout is not yet enabled; fix: use exact-gpu-wgpu"
                        .into(),
                );
            }
            CreateShaderModule(..) => {
                return Err("Vulkan source shader refused; fix: run the Vulkan shader bake".into());
            }
            Present {
                target: PresentTarget::Surface { surface, texture },
            } => {
                let d = view.texture(texture)?;
                let fits = |src: Size, dst: Size| {
                    src.width > 0
                        && src.height > 0
                        && src.width <= dst.width
                        && src.height <= dst.height
                };
                let matches = match self.surfaces.get(&surface.0) {
                    Some(s) => fits(d.size, s.size) && d.format == s.format,
                    None => {
                        self.offscreen
                            .get(&surface.0)
                            .is_some_and(|&dst| fits(d.size, dst))
                            && d.format == Format::Rgba8Unorm
                    }
                };
                if !matches {
                    return Err("Vulkan surface format or extent differs; fix: present a matching texture or resize the surface".into());
                }
            }
            Present {
                target: PresentTarget::CompletedImage(_),
            } => {
                return Err(
                    "Vulkan external presentation unavailable; fix: use an offscreen texture"
                        .into(),
                );
            }
            CreateBakedShaderModule(h, key, _) => {
                if !self.shaders.contains_key(key) {
                    return Err("unknown Vulkan shader key; fix: register the baked shader before creating its module".into());
                }
                self.modules.insert(h.index, *key);
            }
            CreateBuffer(h, d) => {
                let size = d
                    .size
                    .checked_next_multiple_of(4)
                    .filter(|&s| s <= self.cx.max_buffer_size)
                    .ok_or("Vulkan buffer limit; fix: reduce buffer size")?;
                self.buffer_sizes.insert(h.index, size);
            }
            CreateTexture(_, d) => self.texture(d, 1)?,
            CreateMipTexture(_, d, levels) => self.texture(d, *levels)?,
            CreateSampler(h, d) | CreateAnisotropicSampler(h, d, _) => {
                let linear = [d.min, d.mag, d.mipmap].contains(&Filter::Linear);
                self.samplers.insert(h.index, (d.compare.is_some(), linear));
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
                            binding(kind, offset, size, limits)?
                        }
                        BindingResource::Texture(v) => {
                            let desc = view.attachment(&v)?;
                            if desc.samples != SampleCount::One
                                || (desc.format == Format::Depth32Float)
                                    != (kind == BindingKind::DepthTexture)
                            {
                                return Err("Vulkan sampled image kind mismatch; fix: use a single-sample view of the declared kind".into());
                            }
                        }
                        BindingResource::Sampler(s) => {
                            if self.sampler(s.index).0 != (kind == BindingKind::ComparisonSampler) {
                                return Err("Vulkan sampler kind mismatch; fix: match sampler comparison to the layout".into());
                            }
                        }
                    }
                }
            }
            CreatePipelineLayout(_, groups) => {
                let sets = groups
                    .iter()
                    .map(|g| view.bindings(g))
                    .collect::<Result<Vec<_>, _>>()?;
                layout_totals(&sets, limits)?
            }
            CreateRenderPipeline(h, d) => {
                let minimums = self.pipeline(d, &view)?;
                self.minimums.insert(h.index, minimums);
            }
            BeginRenderPass(desc) => {
                let first = desc
                    .colors
                    .first()
                    .map(|a| a.view)
                    .or_else(|| desc.depth.as_ref().map(|a| a.view))
                    .ok_or("empty render pass; fix: attach color or depth")?;
                let attachment = view.attachment(&first)?;
                let size = attachment.size;
                if desc.colors.len() > limits.max_color_attachments as usize
                    || size.width > limits.max_framebuffer_width
                    || size.height > limits.max_framebuffer_height
                {
                    return Err(
                        "Vulkan render pass limit; fix: reduce the attachment count or dimensions"
                            .into(),
                    );
                }
                self.pass = Pass {
                    size: (size.width, size.height),
                    samples: Some(attachment.samples),
                    ..Pass::default()
                };
            }
            SetPipeline(h) => {
                if self.pass.pipeline.replace(h.index) != Some(h.index) {
                    self.rebound(Rebound::Pipeline);
                }
            }
            SetVertexBuffer(slot, h, offset, size) => {
                if *slot >= limits.max_vertex_input_bindings {
                    return Err(
                        "Vulkan vertex buffer slot limit; fix: use a slot inside the device limit"
                            .into(),
                    );
                }
                let same = self
                    .pass
                    .vertices
                    .get(*slot)
                    .is_some_and(|b| (b.buffer, b.offset, b.size) == (h.index, *offset, *size));
                if !same {
                    let whole = *offset == 0 && self.buffer_size(h.index) == Some(*size);
                    let bound = Bound {
                        buffer: h.index,
                        size: *size,
                        offset: *offset,
                        whole,
                    };
                    self.pass.vertices.set(*slot, bound);
                    self.rebound(Rebound::Vertices);
                }
            }
            SetIndexBuffer(_, format, _, size) => self.pass.index = Some((*format, *size)),
            SetScissor(s) => {
                let (width, height) = self.pass.size;
                if s.x.checked_add(s.width).is_none_or(|x| x > width)
                    || s.y.checked_add(s.height).is_none_or(|y| y > height)
                {
                    return Err(
                        "Vulkan scissor exceeds attachments; fix: clip to render area".into(),
                    );
                }
            }
            SetViewport(v) => {
                let (x, y, w, h) = (v.x.value(), v.y.value(), v.width.value(), v.height.value());
                let [lower, upper] = limits.viewport_bounds_range;
                if w > limits.max_viewport_dimensions[0] as f32
                    || h > limits.max_viewport_dimensions[1] as f32
                    || x < lower
                    || y < lower
                    || x + w > upper
                    || y + h > upper
                {
                    return Err("Vulkan viewport limit; fix: reduce viewport bounds".into());
                }
            }
            WriteTexture(h, area, ..) | WriteTextureMip(h, area, ..) => {
                let format = view.texture(h)?.format;
                let size = Size {
                    width: area.width,
                    height: area.height,
                };
                footprint(size, format, self.cx.max_buffer_size)?;
            }
            ReadTexture { texture, .. } => {
                let d = view.texture(texture)?;
                footprint(d.size, d.format, self.cx.max_buffer_size)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn texture(&self, d: &TextureDesc, levels: u32) -> Result<(), String> {
        let usage = cv::texture_usage(d, self.cx.platform().is_some());
        let format = cv::format(d.format);
        let limits = self.formats.images.get(&(format, usage)).ok_or(
            "Vulkan image format and usage unsupported; fix: choose another format or usage",
        )?;
        if d.size.width > limits.max_extent.width
            || d.size.height > limits.max_extent.height
            || levels > limits.max_mip_levels
            || d.layers.max(1) > limits.max_array_layers
            || !limits.sample_counts.contains(cv::samples(d.samples))
        {
            return Err(
                "Vulkan image limit exceeded; fix: lower dimensions, layers, mips or samples"
                    .into(),
            );
        }
        // Texel bytes over every level, layer and sample, before any allocation padding.
        let layers = u64::from(d.layers.max(1)) * u64::from(cv::samples(d.samples).as_raw());
        let bytes = (0..levels.min(32)).try_fold(0u64, |sum, level| {
            let (w, h) = (
                (d.size.width >> level).max(1),
                (d.size.height >> level).max(1),
            );
            d.format
                .row_bytes(w)
                .checked_mul(u64::from(d.format.block_rows(h)) * layers)
                .and_then(|n| n.checked_add(sum))
        });
        if bytes.is_none_or(|n| n > limits.max_resource_size) {
            return Err(format!(
                "Vulkan image exceeds maxResourceSize ({} bytes); fix: lower dimensions, layers, mips or samples",
                limits.max_resource_size
            ));
        }
        if d.usage.contains(TextureUsage::RENDER_ATTACHMENT)
            && !self
                .framebuffer_samples(format)
                .contains(cv::samples(d.samples))
        {
            return Err("Vulkan framebuffer sample count unsupported for this attachment; fix: use a sample count in the device's framebuffer limits".into());
        }
        if d.samples != SampleCount::One && !d.usage.contains(TextureUsage::RENDER_ATTACHMENT) {
            return Err("multisampled image needs attachment usage; fix: use one sample or declare RENDER_ATTACHMENT".into());
        }
        Ok(())
    }

    fn framebuffer_samples(&self, format: vk::Format) -> vk::SampleCountFlags {
        let limits = &self.cx.properties.limits;
        if format == vk::Format::D32_SFLOAT {
            limits.framebuffer_depth_sample_counts
        } else {
            limits.framebuffer_color_sample_counts
        }
    }

    /// Refuses a target, depth or vertex format without the feature its role needs, and a
    /// sample count outside the framebuffer limits, before any render pass or pipeline exists.
    fn pipeline_formats(&self, desc: &PipelineDesc) -> Result<(), String> {
        use vk::FormatFeatureFlags as F;
        let samples = cv::samples(desc.samples);
        let targets = desc.targets.iter().map(|t| {
            let needs = if t.blend.is_some() {
                F::COLOR_ATTACHMENT | F::COLOR_ATTACHMENT_BLEND
            } else {
                F::COLOR_ATTACHMENT
            };
            (t.format, needs)
        });
        let depth = desc
            .depth
            .iter()
            .map(|d| (d.format, F::DEPTH_STENCIL_ATTACHMENT));
        for (format, needs) in targets.chain(depth) {
            let native = cv::format(format);
            if !self.formats.optimal(native).contains(needs) {
                return Err(format!(
                    "Vulkan format {format:?} lacks {needs:?}; fix: choose another target format or drop blending"
                ));
            }
            if !self.framebuffer_samples(native).contains(samples) {
                return Err("Vulkan framebuffer sample count unsupported for this pipeline; fix: use a sample count in the device's framebuffer limits".into());
            }
        }
        for vertex in &desc.vertices {
            for a in &vertex.attributes {
                let align = vertex_alignment(a.format);
                if !self.formats.features[&cv::vertex(a.format)]
                    .buffer_features
                    .contains(F::VERTEX_BUFFER)
                {
                    return Err(format!(
                        "Vulkan vertex format {:?} unsupported; fix: choose another attribute format",
                        a.format
                    ));
                }
                if a.offset % align != 0 || vertex.stride % align != 0 {
                    return Err(format!(
                        "Vulkan vertex attribute address unaligned; fix: align offset and stride to {align} bytes"
                    ));
                }
            }
        }
        Ok(())
    }

    fn pipeline(
        &self,
        desc: &PipelineDesc,
        view: &ValidationView<'_, '_>,
    ) -> Result<Minimums, String> {
        let limits = self.cx.properties.limits;
        self.pipeline_formats(desc)?;
        let shader = self
            .shader(desc.shader.index)
            .ok_or("unknown Vulkan shader module; fix: create it from a registered shader")?;
        if shader
            .artifact
            .vertex_layouts
            .binary_search(&vertex_layouts_digest(&desc.vertices))
            .is_err()
        {
            return Err(
                "missing Vulkan vertex layout; fix: bake this shader with its vertex layout".into(),
            );
        }
        if desc.targets.len() > limits.max_color_attachments as usize
            || desc.vertices.len() > limits.max_vertex_input_bindings as usize
        {
            return Err("Vulkan pipeline attachment or vertex binding count exceeded".into());
        }
        if !self.cx.profile.independent_blend
            && desc
                .targets
                .windows(2)
                .any(|w| w[0].blend != w[1].blend || w[0].write_mask != w[1].write_mask)
        {
            return Err("Vulkan independent blending unavailable; fix: use the same blend and mask for every target".into());
        }
        let groups = view.layout(&desc.layout)?;
        let mut entries = Vec::new();
        let mut stages = Vec::new();
        for (stage, range) in [
            (Stages::Vertex, Some(desc.vertex_entry)),
            (Stages::Fragment, desc.fragment_entry),
        ] {
            let Some(range) = range else { continue };
            let name = arena(self.frame, range)?;
            if name.contains(&0) {
                return Err("Vulkan entry contains a null byte".into());
            }
            let reflected = &shader.artifact.reflection.entries;
            let position = reflected
                .iter()
                .position(|e| e.stage == stage && e.name.as_bytes() == name)
                .ok_or(
                    "Vulkan shader entry mismatch; fix: name a baked entry of the correct stage",
                )?;
            let entry = &reflected[position];
            stages.push(&shader.artifact.interfaces[position]);
            for b in &entry.bindings {
                let found = match groups.get(b.group as usize) {
                    Some(g) => view.bindings(g)?.iter().find(|e| e.binding == b.binding),
                    None => None,
                };
                if !found.is_some_and(|e| {
                    e.kind == b.kind
                        && (e.visibility == stage || e.visibility == Stages::VertexFragment)
                }) {
                    return Err("Vulkan shader binding mismatch; fix: match the reflected slot, type and stage".into());
                }
            }
            entries.push(entry);
        }
        let l = &self.cx.properties.limits;
        let bounds = [
            l.max_vertex_output_components,
            l.max_fragment_input_components,
            l.max_fragment_output_attachments,
        ];
        stages[0].pair(stages.get(1).copied(), bounds, desc.targets.len())?;
        let mut locations = std::collections::BTreeSet::new();
        for vertex in &desc.vertices {
            if vertex.stride > u64::from(limits.max_vertex_input_binding_stride) {
                return Err("Vulkan vertex stride limit; fix: reduce stride".into());
            }
            for a in &vertex.attributes {
                if a.offset > u64::from(limits.max_vertex_input_attribute_offset)
                    || a.location >= limits.max_vertex_input_attributes
                    || !locations.insert(a.location)
                {
                    return Err("Vulkan vertex attribute limit or duplicate location; fix: use distinct supported locations and offsets".into());
                }
            }
        }
        if entries[0]
            .vertex_inputs
            .iter()
            .any(|location| !locations.contains(location))
        {
            return Err(
                "missing Vulkan vertex attribute; fix: supply every reflected location".into(),
            );
        }
        Ok(minimums(&entries))
    }

    /// The checks a draw shares with every other draw of the same pipeline, groups and vertex
    /// slices, and the counts those slices hold.
    fn bound(
        &self,
        pipeline: &PipelineDesc,
        view: &ValidationView<'_, '_>,
    ) -> Result<Checked, String> {
        if self.pass.samples != Some(pipeline.samples) {
            return Err(
                "Vulkan pass sample count mismatch; fix: match samples to the pipeline".into(),
            );
        }
        let index = self.pass.pipeline.ok_or("validated pipeline")?;
        for (&(group, slot), &minimum) in self.pipeline_minimums(index).into_iter().flatten() {
            let size = view.group(group)?.iter().find_map(|b| match b.resource {
                BindingResource::Buffer(_, _, size) if b.binding == slot => Some(size),
                _ => None,
            });
            if size.is_none_or(|size| size < minimum) {
                return Err(
                    "Vulkan shader buffer binding too small; fix: bind the reflected minimum bytes"
                        .into(),
                );
            }
        }
        self.sampling(pipeline, view)?;
        let mut held = [u64::MAX; 2];
        for (slot, vertex) in pipeline.vertices.iter().enumerate() {
            let bound = self.pass.vertices.get(slot as u32);
            for a in &vertex.attributes {
                if bound.is_some_and(|b| b.offset % vertex_alignment(a.format) != 0) {
                    return Err("Vulkan vertex buffer offset unaligned for its attribute; fix: align the offset to the component size".into());
                }
            }
            // An element's attribute ends at its index times the stride, plus the
            // attribute's offset and width, which the slice must reach.
            let size = bound.map_or(0, |b| b.size);
            let held = &mut held[usize::from(vertex.step == VertexStep::Instance)];
            for a in &vertex.attributes {
                let count = match size.checked_sub(a.offset + vertex_width(a.format)) {
                    None => 0,
                    Some(_) if vertex.stride == 0 => u64::MAX,
                    Some(room) => (room / vertex.stride).saturating_add(1),
                };
                *held = (*held).min(count);
            }
        }
        Ok(Checked {
            slices: [false; 2],
            held,
        })
    }

    /// Only a sized binding with robustBufferAccess2 keeps a GPU-selected fetch inside a
    /// partial slice: robustBufferAccess may return any bytes of the buffer.
    fn slices(&mut self, pipeline: &PipelineDesc, indirect: bool) -> Result<(), String> {
        let checked = self
            .pass
            .checked
            .expect("a draw checks what is bound first");
        if checked.slices[usize::from(indirect)] {
            return Ok(());
        }
        let strict = self.cx.profile.vertex_binding != Path::Legacy && self.cx.profile.robustness2;
        for (slot, vertex) in pipeline.vertices.iter().enumerate() {
            if (indirect || vertex.step == VertexStep::Vertex)
                && !vertex.attributes.is_empty()
                && !strict
                && !self
                    .pass
                    .vertices
                    .get(slot as u32)
                    .expect("validated vertex buffer")
                    .whole
            {
                return Err("Vulkan GPU-selected vertices need the whole buffer bound without a sized binding and robustBufferAccess2; fix: bind the whole buffer or use direct spans".into());
            }
        }
        if let Some(checked) = &mut self.pass.checked {
            checked.slices[usize::from(indirect)] = true;
        }
        Ok(())
    }

    /// Forgets what was checked when a pipeline, group or vertex slice is bound anew.
    fn rebound(&mut self, _what: Rebound) {
        #[cfg(test)]
        if tests::keeps(self.cx, _what) {
            return;
        }
        self.pass.checked = None;
    }

    #[inline(always)]
    fn draw(&mut self, c: &Command, view: &ValidationView<'_, '_>) -> Result<(), String> {
        use Command::*;
        let (_, pipeline) = view.drawing();
        let checked = match self.pass.checked {
            Some(checked) => checked,
            None => {
                let checked = self.bound(pipeline, view)?;
                self.pass.checked = Some(checked);
                checked
            }
        };
        let (span, instances, indexed) = match c {
            Draw(s, i) => (s, i, false),
            DrawIndexed(s, _, i) => (s, i, true),
            DrawIndexedIndirect(..)
                if !(self.cx.profile.maintenance5 && self.cx.profile.robustness2) =>
            {
                return Err("Vulkan indexed indirect requires sized robust index fetch (maintenance5 and robustness2); fix: use DrawIndexed".into());
            }
            DrawIndexedIndirect(..) => {
                self.index_values()?;
                return self.slices(pipeline, true);
            }
            DrawIndirect(..) => return self.slices(pipeline, true),
            _ => unreachable!("draw commands only"),
        };
        if instances.start != 0 && !self.caps.contains(Capabilities::BASE_INSTANCE) {
            return Err("ungranted BaseInstance; fix: use first instance zero".into());
        }
        if indexed {
            self.index_values()?;
            let (format, size) = self.pass.index.ok_or("validated index buffer")?;
            let width = match format {
                IndexFormat::Uint16 => 2,
                IndexFormat::Uint32 => 4,
            };
            if u64::from(span.end) * width > size {
                return Err(
                    "Vulkan index count exceeds the bound slice; fix: use a smaller span".into(),
                );
            }
        }
        if span.start < span.end && instances.start < instances.end {
            if indexed {
                self.slices(pipeline, false)?;
            }
            // An indexed draw's vertices are GPU data, which the slices check covers.
            let [vertices, held] = checked.held;
            if (!indexed && u64::from(span.end) > vertices) || u64::from(instances.end) > held {
                return Err(
                    "Vulkan draw exceeds a bound vertex slice; fix: use a smaller span".into(),
                );
            }
        }
        Ok(())
    }
}

/// What a pass command bound anew.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Rebound {
    Pipeline,
    Group,
    Vertices,
}

impl Preflight<'_> {
    /// Without `fullDrawIndexUint32` a 32-bit index above 2^24 - 1 is out of range, and the
    /// values are GPU data no preflight reads.
    fn index_values(&self) -> Result<(), String> {
        if self
            .pass
            .index
            .is_some_and(|(f, _)| f == IndexFormat::Uint32)
            && !self.cx.profile.full_draw_index
        {
            return Err(
                "Vulkan 32-bit index values need fullDrawIndexUint32; fix: use Uint16 indices"
                    .into(),
            );
        }
        Ok(())
    }

    /// Refuses a draw that can sample a format without linear filtering through a linear
    /// sampler; the pairing is the shader's, so every pair the bound groups allow is checked.
    fn sampling(
        &self,
        pipeline: &PipelineDesc,
        view: &ValidationView<'_, '_>,
    ) -> Result<(), String> {
        let groups = view.layout(&pipeline.layout)?.len() as u32;
        let (mut linear, mut unfiltered) = (false, None);
        for slot in 0..groups {
            for b in view.group(slot)? {
                match b.resource {
                    BindingResource::Sampler(s) => linear |= self.sampler(s.index).1,
                    BindingResource::Texture(v) => {
                        let format = view.attachment(&v)?.format;
                        if !self
                            .formats
                            .optimal(cv::format(format))
                            .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR)
                        {
                            unfiltered = Some(format);
                        }
                    }
                    BindingResource::Buffer(..) => {}
                }
            }
        }
        match unfiltered {
            Some(format) if linear => Err(format!(
                "Vulkan linear filtering of {format:?} unavailable; fix: use a nearest sampler with this texture"
            )),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
pub(super) use tests::held_to_the_whole_check;
#[cfg(test)]
#[path = "../tests/support/preflight_tests.rs"]
mod tests;
