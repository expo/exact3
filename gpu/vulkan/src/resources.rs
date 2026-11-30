use crate::{
    convert as cv, ffi,
    hazards::{Access, Scope, Stage, shader_stages},
    *,
};
use ash::vk;
use std::ffi::CString;

pub(super) type Objects = BTreeMap<(u32, u32), Object>;

pub(super) struct Resources<'a> {
    pub live: &'a Objects,
    pub staged: &'a Objects,
}

impl Resources<'_> {
    pub fn get(&self, kind: Kind, index: u32) -> Option<&Object> {
        let key = (kind as u32, index);
        self.staged.get(&key).or_else(|| self.live.get(&key))
    }
}

macro_rules! resources {
    ($($kind:ident ($name:ident, $ty:ty)),+ $(,)?) => {
        pub(super) enum Object { $($kind(Rc<$ty>)),+ }
        impl Resources<'_> {$(
            pub fn $name(&self, index: u32) -> &Rc<$ty> {
                let object = self.get(Kind::$kind, index).expect("validated resource");
                let Object::$kind(value) = object else { unreachable!("validated resource kind") };
                value
            }
        )+}
    };
}
resources! {
    Buffer(buffer, ffi::Buffer),
    Texture(texture, Texture),
    TextureView(view, View),
    Sampler(sampler, Sampler),
    ShaderModule(shader, Shader),
    BindGroupLayout(group_layout, GroupLayout),
    BindGroup(group, Group),
    PipelineLayout(pipeline_layout, PipelineLayout),
    RenderPipeline(pipeline, Pipeline),
}

pub(super) struct Shader {
    pub artifact: BakedVulkanShader,
    /// The module of each reflected entry, in the reflection's order.
    pub modules: Vec<ffi::Owned<vk::ShaderModule>>,
}

pub(super) struct Texture {
    pub raw: ffi::Image,
    pub desc: TextureDesc,
    pub levels: u32,
}

impl Texture {
    pub fn range(
        &self,
        mip: u32,
        levels: u32,
        layer: u32,
        layers: u32,
    ) -> vk::ImageSubresourceRange {
        vk::ImageSubresourceRange::default()
            .aspect_mask(if self.desc.format == Format::Depth32Float {
                vk::ImageAspectFlags::DEPTH
            } else {
                vk::ImageAspectFlags::COLOR
            })
            .base_mip_level(mip)
            .level_count(levels)
            .base_array_layer(layer)
            .layer_count(layers)
    }

    pub fn new(cx: &Rc<ffi::Context>, desc: &TextureDesc, levels: u32) -> Result<Self, ffi::Error> {
        let usage = cv::texture_usage(desc, cx.platform().is_some());
        let format = cv::format(desc.format);
        let samples = cv::samples(desc.samples);
        let layers = desc.layers.max(1);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(extent(desc.size))
            .mip_levels(levels)
            .array_layers(layers)
            .samples(samples)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        Ok(Self {
            raw: cx.image(&info)?,
            desc: desc.clone(),
            levels,
        })
    }
}

pub(super) fn extent(size: Size) -> vk::Extent3D {
    vk::Extent3D {
        width: size.width,
        height: size.height,
        depth: 1,
    }
}

pub(super) struct View {
    /// The executor's own identity for the view, never reused on the device; a driver may
    /// give separately created views one handle value.
    pub id: legacy::ViewId,
    sampled: Option<ffi::Owned<vk::ImageView>>,
    attachment: Option<ffi::Owned<vk::ImageView>>,
    pub desc: TextureDesc,
    #[cfg(all(test, feature = "surface-tests"))]
    _retained: Option<Rc<Texture>>,
    pub texture_index: u32,
}

impl View {
    fn new(
        cx: &Rc<ffi::Context>,
        texture: Rc<Texture>,
        texture_index: u32,
        id: legacy::ViewId,
        counters: &mut Counters,
    ) -> Result<Self, ffi::Error> {
        let usage = texture.desc.usage;
        let layers = texture.desc.layers;
        let create = |levels, counters: &mut Counters| {
            let info = vk::ImageViewCreateInfo::default()
                .view_type(if layers == 0 {
                    vk::ImageViewType::TYPE_2D
                } else {
                    vk::ImageViewType::TYPE_2D_ARRAY
                })
                .image(texture.raw.raw())
                .format(cv::format(texture.desc.format))
                .subresource_range(texture.range(0, levels, 0, layers.max(1)));
            let view = cx.view(&info)?;
            counters.views(1);
            Ok::<_, ffi::Error>(view)
        };
        let sampled = usage
            .contains(TextureUsage::TEXTURE_BINDING)
            .then(|| create(texture.levels, counters))
            .transpose()?;
        let attachment = (usage.contains(TextureUsage::RENDER_ATTACHMENT)
            && (sampled.is_none() || texture.levels > 1))
            .then(|| create(1, counters))
            .transpose()?;
        Ok(Self {
            id,
            sampled,
            attachment,
            desc: texture.desc.clone(),
            #[cfg(all(test, feature = "surface-tests"))]
            _retained: (cx.trace.borrow().seed == crate::trace::Seed::RetainTexture)
                .then_some(texture),
            texture_index,
        })
    }

    pub fn attachment(&self) -> vk::ImageView {
        self.attachment
            .as_ref()
            .or(self.sampled.as_ref())
            .expect("attachment or shared view")
            .raw
    }
}

pub(super) struct Sampler {
    raw: ffi::Owned<vk::Sampler>,
    pub compare: bool,
    /// Linear filtering at any level.
    pub linear: bool,
}

impl Sampler {
    fn new(cx: &Rc<ffi::Context>, d: &SamplerDesc) -> Result<Self, ffi::Error> {
        let address = cv::address(d.address);
        let info = vk::SamplerCreateInfo::default()
            .min_filter(cv::filter(d.min))
            .mag_filter(cv::filter(d.mag))
            .mipmap_mode(cv::mipmap(d.mipmap))
            .max_lod(32.)
            .address_mode_u(address)
            .address_mode_v(address)
            .address_mode_w(address)
            .compare_enable(d.compare.is_some())
            .compare_op(cv::compare(d.compare.unwrap_or(Compare::Never)));
        Ok(Self {
            raw: cx.sampler(&info)?,
            compare: d.compare.is_some(),
            linear: [d.min, d.mag, d.mipmap].contains(&Filter::Linear),
        })
    }
}

pub(super) struct GroupLayout {
    raw: ffi::Owned<vk::DescriptorSetLayout>,
    entries: BTreeMap<u32, BindingLayout>,
}

impl GroupLayout {
    fn new(cx: &Rc<ffi::Context>, entries: &[BindingLayout]) -> Result<Self, ffi::Error> {
        let slots: Vec<_> = entries
            .iter()
            .map(|e| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(e.binding)
                    .descriptor_type(cv::binding(e.kind))
                    .descriptor_count(1)
                    .stage_flags(cv::stages(e.visibility))
            })
            .collect();
        let raw = cx.set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&slots))?;
        Ok(Self {
            raw,
            entries: entries.iter().map(|e| (e.binding, e.clone())).collect(),
        })
    }
}

pub(super) struct SampledImage {
    pub texture: u32,
    pub stages: Stage,
    #[cfg(test)]
    pub format: Format,
    #[cfg(all(test, feature = "surface-tests"))]
    _retained: Option<Rc<View>>,
}

pub(super) struct Group {
    _pool: ffi::Owned<vk::DescriptorPool>,
    pub set: vk::DescriptorSet,
    pub buffers: Vec<(u32, Scope)>,
    pub images: Vec<SampledImage>,
    #[cfg(test)]
    pub linear_sampler: bool,
    #[cfg(all(test, feature = "surface-tests"))]
    _retained_buffers: Vec<Rc<ffi::Buffer>>,
}

impl Group {
    fn new(
        cx: &Rc<ffi::Context>,
        layout: &GroupLayout,
        entries: &[Binding],
        r: &Resources<'_>,
    ) -> Result<Self, ffi::Error> {
        let mut slots = Vec::with_capacity(entries.len());
        let mut counts = BTreeMap::new();
        let mut buffers = Vec::new();
        let mut images = Vec::new();
        #[cfg(test)]
        let mut linear_sampler = false;
        #[cfg(all(test, feature = "surface-tests"))]
        let mut retained_buffers = Vec::new();
        for entry in entries {
            let binding = &layout.entries[&entry.binding];
            let kind = binding.kind;
            let stages = shader_stages(binding.visibility);
            let descriptor_type = cv::binding(kind);
            *counts.entry(descriptor_type.as_raw()).or_insert(0) += 1;
            let descriptor = match entry.resource {
                BindingResource::Buffer(h, offset, size) => {
                    let b = r.buffer(h.index);
                    let info = vk::DescriptorBufferInfo::default()
                        .buffer(b.raw())
                        .offset(offset)
                        .range(size);
                    let access = if kind == BindingKind::Uniform {
                        Access::UNIFORM_READ
                    } else {
                        Access::SHADER_STORAGE_READ
                    };
                    buffers.push((h.index, Scope(stages, access)));
                    #[cfg(all(test, feature = "surface-tests"))]
                    if cx.trace.borrow().seed == crate::trace::Seed::RetainBinding {
                        retained_buffers.push(b.clone());
                    }
                    ffi::Descriptor::Buffer(info)
                }
                BindingResource::Texture(h) => {
                    let view = r.view(h.index);
                    let info = vk::DescriptorImageInfo::default()
                        .image_view(view.sampled.as_ref().expect("validated sampled view").raw)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                    images.push(SampledImage {
                        texture: view.texture_index,
                        stages,
                        #[cfg(test)]
                        format: view.desc.format,
                        #[cfg(all(test, feature = "surface-tests"))]
                        _retained: (cx.trace.borrow().seed == crate::trace::Seed::RetainView)
                            .then(|| view.clone()),
                    });
                    ffi::Descriptor::Image(info)
                }
                BindingResource::Sampler(h) => {
                    let sampler = r.sampler(h.index);
                    #[cfg(test)]
                    {
                        linear_sampler |= sampler.linear;
                    }
                    ffi::Descriptor::Image(
                        vk::DescriptorImageInfo::default().sampler(sampler.raw.raw),
                    )
                }
            };
            slots.push((entry.binding, descriptor_type, descriptor));
        }
        let counts: Vec<_> = counts
            .into_iter()
            .map(|(ty, count)| vk::DescriptorPoolSize {
                ty: vk::DescriptorType::from_raw(ty),
                descriptor_count: count,
            })
            .collect();
        let pool = cx.descriptor_pool(
            &vk::DescriptorPoolCreateInfo::default()
                .max_sets(1)
                .pool_sizes(&counts),
        )?;
        let set = cx.descriptor_set(pool.raw, layout.raw.raw, &slots)?;
        Ok(Self {
            _pool: pool,
            set,
            buffers,
            images,
            #[cfg(test)]
            linear_sampler,
            #[cfg(all(test, feature = "surface-tests"))]
            _retained_buffers: retained_buffers,
        })
    }
}

pub(super) struct PipelineLayout {
    pub raw: ffi::Owned<vk::PipelineLayout>,
    groups: Vec<Rc<GroupLayout>>,
}

impl PipelineLayout {
    fn new(cx: &Rc<ffi::Context>, groups: Vec<Rc<GroupLayout>>) -> Result<Self, ffi::Error> {
        let handles: Vec<_> = groups.iter().map(|g| g.raw.raw).collect();
        let raw =
            cx.pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&handles))?;
        Ok(Self { raw, groups })
    }
}

pub(super) struct Pipeline {
    pub raw: ffi::Owned<vk::Pipeline>,
    pub layout: Rc<PipelineLayout>,
    pub minimums: BTreeMap<(u32, u32), u64>,
    /// Whether a target's blend reads the pass's blend constant.
    pub constant: bool,
}

impl Pipeline {
    fn new(
        cx: &Rc<ffi::Context>,
        frame: &Frame,
        desc: &PipelineDesc,
        shader: &Shader,
        layout: Rc<PipelineLayout>,
        pass: Option<vk::RenderPass>,
    ) -> Result<Self, ffi::Error> {
        let mut entries = Vec::new();
        let mut modules = Vec::new();
        let mut names = Vec::new();
        for (stage, range) in [
            (Stages::Vertex, Some(desc.vertex_entry)),
            (Stages::Fragment, desc.fragment_entry),
        ] {
            let Some(range) = range else { continue };
            let name = arena(frame, range)?;
            let reflected = &shader.artifact.reflection.entries;
            let index = reflected
                .iter()
                .position(|e| e.stage == stage && e.name.as_bytes() == name)
                .expect("preflight matched the entry");
            entries.push(&reflected[index]);
            modules.push(shader.modules[index].raw);
            names.push(CString::new(name).expect("preflight refused a null byte"));
        }
        let minimums = crate::preflight::minimums(&entries);
        let stages: Vec<_> = entries
            .iter()
            .zip(modules.into_iter().zip(&names))
            .map(|(entry, (module, name))| {
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(cv::stages(entry.stage))
                    .module(module)
                    .name(name)
            })
            .collect();
        let mut bindings = Vec::new();
        let mut attributes = Vec::new();
        for (slot, vertex) in desc.vertices.iter().enumerate() {
            bindings.push(vk::VertexInputBindingDescription {
                binding: slot as u32,
                stride: vertex.stride as u32,
                input_rate: cv::step(vertex.step),
            });
            for a in &vertex.attributes {
                attributes.push(vk::VertexInputAttributeDescription {
                    location: a.location,
                    binding: slot as u32,
                    format: cv::vertex(a.format),
                    offset: a.offset as u32,
                });
            }
        }
        let vertex = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(cv::topology(desc.topology))
            .primitive_restart_enable(desc.strip_index.is_some());
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let mut raster = vk::PipelineRasterizationStateCreateInfo::default()
            .cull_mode(cv::cull(desc.cull))
            .front_face(cv::front(desc.front))
            .line_width(1.);
        let mut depth = vk::PipelineDepthStencilStateCreateInfo::default();
        if let Some(d) = &desc.depth {
            depth = depth
                .depth_test_enable(d.write || d.compare != Compare::Always)
                .depth_write_enable(d.write)
                .depth_compare_op(cv::compare(d.compare));
            raster = raster
                .depth_bias_enable(d.bias_constant != 0 || d.bias_slope.value() != 0.)
                .depth_bias_constant_factor(d.bias_constant as f32)
                .depth_bias_slope_factor(d.bias_slope.value());
        }
        let sample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(cv::samples(desc.samples));
        let blends: Vec<_> = desc
            .targets
            .iter()
            .map(|t| {
                let mut flags = vk::PipelineColorBlendAttachmentState::default()
                    .color_write_mask(vk::ColorComponentFlags::from_raw(t.write_mask));
                if let Some(b) = &t.blend {
                    flags = flags
                        .blend_enable(true)
                        .src_color_blend_factor(cv::factor(b.color.src))
                        .dst_color_blend_factor(cv::factor(b.color.dst))
                        .color_blend_op(cv::operation(b.color.operation))
                        .src_alpha_blend_factor(cv::factor(b.alpha.src))
                        .dst_alpha_blend_factor(cv::factor(b.alpha.dst))
                        .alpha_blend_op(cv::operation(b.alpha.operation));
                }
                flags
            })
            .collect();
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
        // Only a pipeline that reads the blend constant takes it as dynamic state.
        let constant = desc
            .targets
            .iter()
            .any(|t| t.blend.as_ref().is_some_and(BlendState::reads_constant));
        let states = [
            vk::DynamicState::VIEWPORT,
            vk::DynamicState::SCISSOR,
            vk::DynamicState::BLEND_CONSTANTS,
        ];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default()
            .dynamic_states(&states[..2 + usize::from(constant)]);
        let formats: Vec<_> = desc.targets.iter().map(|t| cv::format(t.format)).collect();
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&formats)
            .depth_attachment_format(
                desc.depth
                    .as_ref()
                    .map_or(vk::Format::UNDEFINED, |d| cv::format(d.format)),
            );
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&sample)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(layout.raw.raw);
        #[cfg(test)]
        crate::model::pipeline(
            &info,
            &formats,
            desc.depth.as_ref().map(|d| cv::format(d.format)),
        );
        let info = if let Some(pass) = pass {
            info.render_pass(pass)
        } else {
            info.push_next(&mut rendering)
        };
        Ok(Self {
            raw: cx.pipeline(info)?,
            layout,
            minimums,
            constant,
        })
    }

    pub fn groups(&self) -> usize {
        self.layout.groups.len()
    }
}

impl VulkanDevice {
    /// Makes this frame's objects. A failure names its command; nothing is kept from it.
    pub(super) fn stage(
        &mut self,
        frame: &Frame,
        pass_delta: &mut legacy::Cache,
    ) -> Result<Objects, (u32, ffi::Error)> {
        let mut passes = legacy::Passes {
            live: &self.passes,
            pending: pass_delta,
        };
        use Command::*;
        let mut staged = Objects::new();
        for (i, c) in frame.commands.iter().enumerate() {
            let Some((kind, id)) = create_key(c) else {
                continue;
            };
            let fail = |e: ffi::Error| (i as u32, e);
            let r = Resources {
                live: &self.objects,
                staged: &staged,
            };
            let cx = &self.cx;
            let object = match c {
                CreateBuffer(_, d) => {
                    let size = d.size.next_multiple_of(4);
                    Object::Buffer(Rc::new(
                        cx.buffer(size, cv::buffer_usage(d), false).map_err(fail)?,
                    ))
                }
                CreateTexture(_, d) => {
                    Object::Texture(Rc::new(Texture::new(cx, d, 1).map_err(fail)?))
                }
                CreateMipTexture(_, d, levels) => {
                    Object::Texture(Rc::new(Texture::new(cx, d, *levels).map_err(fail)?))
                }
                CreateTextureView(_, h) => {
                    self.view_ids += 1;
                    #[cfg(test)]
                    if self.cx.trace.borrow().seed == crate::trace::Seed::AliasedViews {
                        self.view_ids = u64::from(h.index);
                    }
                    let texture = r.texture(h.index).clone();
                    let view = View::new(cx, texture, h.index, self.view_ids, &mut self.counters);
                    Object::TextureView(Rc::new(view.map_err(fail)?))
                }
                CreateSampler(_, d) => Object::Sampler(Rc::new(Sampler::new(cx, d).map_err(fail)?)),
                CreateBakedShaderModule(_, key, _) => {
                    Object::ShaderModule(self.shaders[key].clone())
                }
                CreateBindGroupLayout(_, entries) => {
                    Object::BindGroupLayout(Rc::new(GroupLayout::new(cx, entries).map_err(fail)?))
                }
                CreateBindGroup(_, layout, entries) => Object::BindGroup(Rc::new(
                    Group::new(cx, r.group_layout(layout.index), entries, &r).map_err(fail)?,
                )),
                CreatePipelineLayout(_, groups) => Object::PipelineLayout(Rc::new(
                    PipelineLayout::new(
                        cx,
                        groups
                            .iter()
                            .map(|h| r.group_layout(h.index).clone())
                            .collect(),
                    )
                    .map_err(fail)?,
                )),
                CreateRenderPipeline(_, d) => {
                    let pass = (cx.profile.rendering == Path::Legacy)
                        .then(|| passes.pass(cx, legacy::PassKey::pipeline(d), &mut self.counters))
                        .transpose()
                        .map_err(|e| fail(e.into()))?;
                    let pipeline = Pipeline::new(
                        cx,
                        frame,
                        d,
                        r.shader(d.shader.index),
                        r.pipeline_layout(d.layout.index).clone(),
                        pass,
                    )
                    .map_err(fail)?;
                    self.counters.pipelines(1);
                    Object::RenderPipeline(Rc::new(pipeline))
                }
                _ => unreachable!("only creation commands have a key"),
            };
            self.counters.resources(1);
            staged.insert((kind as u32, id), object);
        }
        Ok(staged)
    }
}
