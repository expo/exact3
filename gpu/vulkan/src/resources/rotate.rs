//! Lazily instantiated pre-rotation pipeline, sampler, and per-texture descriptor cache.
use super::*;
use crate::{
    convert as cv,
    profile::Path,
    rotation::{FRAG_WORDS, VERT_WORDS},
};
use std::collections::BTreeMap;

struct FormatPipeline {
    pipeline: ffi::Owned<vk::Pipeline>,
    pass: Option<ffi::Owned<vk::RenderPass>>,
}

/// Executor-owned pre-rotation shaders, layouts, sampler, and per-format pipelines.
pub(crate) struct RotateKit {
    by_format: BTreeMap<vk::Format, FormatPipeline>,
    pub pipeline_layout: ffi::Owned<vk::PipelineLayout>,
    set_layout: ffi::Owned<vk::DescriptorSetLayout>,
    pub sampler: ffi::Owned<vk::Sampler>,
    _vert: ffi::Owned<vk::ShaderModule>,
    _frag: ffi::Owned<vk::ShaderModule>,
}

/// Per-texture cached view and descriptor set for the pre-rotation shader.
pub(crate) struct Sampled {
    _pool: ffi::Owned<vk::DescriptorPool>,
    _view: ffi::Owned<vk::ImageView>,
    pub set: vk::DescriptorSet,
}

impl RotateKit {
    pub fn ensure<'a>(
        kit: &'a mut Option<Self>,
        cx: &Rc<ffi::Context>,
        format: Format,
        counters: &mut Counters,
    ) -> Result<&'a Self, ffi::Error> {
        let vk_format = cv::format(format);
        if kit.is_none() {
            *kit = Some(Self::open(cx)?);
        }
        let this = kit.as_mut().unwrap();
        if !this.by_format.contains_key(&vk_format) {
            let entry = this.compile_format(cx, vk_format, counters)?;
            this.by_format.insert(vk_format, entry);
        }
        Ok(kit.as_ref().unwrap())
    }

    pub fn format(
        &self,
        format: Format,
    ) -> (vk::Pipeline, vk::PipelineLayout, Option<vk::RenderPass>) {
        let vk_format = cv::format(format);
        let entry = &self.by_format[&vk_format];
        (
            entry.pipeline.raw,
            self.pipeline_layout.raw,
            entry.pass.as_ref().map(|p| p.raw),
        )
    }

    pub fn pass(&self, format: Format) -> Option<vk::RenderPass> {
        let vk_format = cv::format(format);
        self.by_format
            .get(&vk_format)
            .and_then(|entry| entry.pass.as_ref())
            .map(|pass| pass.raw)
    }

    fn open(cx: &Rc<ffi::Context>) -> Result<Self, ffi::Error> {
        let vert = cx.shader(&vk::ShaderModuleCreateInfo::default().code(VERT_WORDS))?;
        let frag = cx.shader(&vk::ShaderModuleCreateInfo::default().code(FRAG_WORDS))?;
        let sampler = cx.sampler(
            &vk::SamplerCreateInfo::default()
                .min_filter(vk::Filter::NEAREST)
                .mag_filter(vk::Filter::NEAREST)
                .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
        )?;
        let binding = vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT);
        let set_layout = cx.set_layout(
            &vk::DescriptorSetLayoutCreateInfo::default().bindings(std::slice::from_ref(&binding)),
        )?;
        let push = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(24);
        let pipeline_layout = cx.pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(std::slice::from_ref(&set_layout.raw))
                .push_constant_ranges(std::slice::from_ref(&push)),
        )?;
        Ok(Self {
            by_format: BTreeMap::new(),
            pipeline_layout,
            set_layout,
            sampler,
            _vert: vert,
            _frag: frag,
        })
    }

    fn compile_format(
        &self,
        cx: &Rc<ffi::Context>,
        vk_format: vk::Format,
        counters: &mut Counters,
    ) -> Result<FormatPipeline, ffi::Error> {
        let pass = if cx.profile.rendering == Path::Legacy {
            let att = vk::AttachmentDescription::default()
                .format(vk_format)
                .samples(vk::SampleCountFlags::TYPE_1)
                .load_op(vk::AttachmentLoadOp::DONT_CARE)
                .store_op(vk::AttachmentStoreOp::STORE)
                .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
                .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
                .initial_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .final_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
            let color_ref = vk::AttachmentReference {
                attachment: 0,
                layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            };
            let pass = cx.render_pass(
                std::slice::from_ref(&att),
                std::slice::from_ref(&color_ref),
                &[],
                None,
            )?;
            counters.render_passes(1);
            Some(pass)
        } else {
            None
        };
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(self._vert.raw)
                .name(c"main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(self._frag.raw)
                .name(c"main"),
        ];
        let vertex = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);
        let sample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let depth = vk::PipelineDepthStencilStateCreateInfo::default();
        let blend_att = vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA);
        let blend = vk::PipelineColorBlendStateCreateInfo::default()
            .attachments(std::slice::from_ref(&blend_att));
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(std::slice::from_ref(&vk_format));
        let mut info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&sample)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.pipeline_layout.raw);
        info = if let Some(pass) = &pass {
            info.render_pass(pass.raw)
        } else {
            info.push_next(&mut rendering)
        };
        let pipeline = cx.create_rotate_pipeline(&info)?;
        counters.pipelines(1);
        Ok(FormatPipeline { pipeline, pass })
    }
}

impl Texture {
    /// Returns (and caches) a sampled descriptor set pointing to this upright offscreen texture.
    pub(crate) fn rotate_set(
        &self,
        cx: &Rc<ffi::Context>,
        kit: &RotateKit,
        counters: &mut Counters,
    ) -> Result<vk::DescriptorSet, ffi::Error> {
        if let Some(cached) = self.rotate.borrow().as_ref() {
            return Ok(cached.set);
        }
        let view = cx.view(
            &vk::ImageViewCreateInfo::default()
                .view_type(vk::ImageViewType::TYPE_2D)
                .image(self.raw.raw())
                .format(cv::format(self.desc.format))
                .subresource_range(self.range(0, 1, 0, 1)),
        )?;
        counters.views(1);
        let pool_size = vk::DescriptorPoolSize {
            ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
        };
        let pool = cx.descriptor_pool(
            &vk::DescriptorPoolCreateInfo::default()
                .max_sets(1)
                .pool_sizes(std::slice::from_ref(&pool_size)),
        )?;
        let image_info = vk::DescriptorImageInfo {
            sampler: kit.sampler.raw,
            image_view: view.raw,
            image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        };
        let set = cx.descriptor_set(
            pool.raw,
            kit.set_layout.raw,
            &[(
                0,
                vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                ffi::Descriptor::Image(image_info),
            )],
        )?;
        *self.rotate.borrow_mut() = Some(Sampled {
            _pool: pool,
            _view: view,
            set,
        });
        Ok(set)
    }
}
