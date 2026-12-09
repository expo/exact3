//! Command-buffer barrier, clear, render-pass, and graphics state binding calls.
use super::*;

impl Encoder {
    pub fn barrier(
        &self,
        buffers: &[vk::BufferMemoryBarrier2<'_>],
        images: &[vk::ImageMemoryBarrier2<'_>],
    ) -> u64 {
        if self.cx.profile.barriers == Path::Legacy {
            return self.legacy_barriers(buffers, images);
        }
        #[cfg(test)]
        let (buffers, images) = &self.cx.trace.borrow_mut().barriers(buffers, images);
        native!(self.cx, Barrier);
        let info = vk::DependencyInfo::default()
            .buffer_memory_barriers(buffers)
            .image_memory_barriers(images);
        // SAFETY: Barriers are outside rendering, from tracked scopes on the only queue family.
        unsafe {
            if let Some(ext) = &self.cx.extensions.sync {
                ext.cmd_pipeline_barrier2(self.cmd, &info);
            } else {
                self.cx.raw.cmd_pipeline_barrier2(self.cmd, &info);
            }
        }
        1
    }

    pub fn zero_buffer(&self, buffer: &Buffer) {
        native!(self.cx, Clear);
        // SAFETY: The entire buffer is aligned to four bytes and has transfer-destination usage.
        unsafe {
            self.cx
                .raw
                .cmd_fill_buffer(self.cmd, buffer.raw(), 0, vk::WHOLE_SIZE, 0)
        };
    }

    pub fn zero_image(&self, image: &Image, range: vk::ImageSubresourceRange) {
        let target = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
        native!(self.cx, Clear);
        // SAFETY: The range is allocated and tracked as a transfer destination. The aspect determines the clear command.
        unsafe {
            if range.aspect_mask == vk::ImageAspectFlags::DEPTH {
                self.cx.raw.cmd_clear_depth_stencil_image(
                    self.cmd,
                    image.raw(),
                    target,
                    &vk::ClearDepthStencilValue::default(),
                    &[range],
                );
            } else {
                self.cx.raw.cmd_clear_color_image(
                    self.cmd,
                    image.raw(),
                    target,
                    &vk::ClearColorValue { uint32: [0; 4] },
                    &[range],
                );
            }
        }
    }

    pub fn start_pass(&self, info: &vk::RenderingInfo<'_>) {
        #[cfg(test)]
        if self.cx.trace.borrow().seed == crate::trace::Seed::ObjectPerPass {
            drop(self.cx.sampler(&vk::SamplerCreateInfo::default()));
        }
        native!(self.cx, BeginPass);
        // SAFETY: Attachment layouts and hazards were resolved before starting dynamic rendering.
        unsafe {
            if let Some(ext) = &self.cx.extensions.rendering {
                ext.cmd_begin_rendering(self.cmd, info);
            } else {
                self.cx.raw.cmd_begin_rendering(self.cmd, info);
            }
        }
    }

    pub fn start_legacy_pass(&self, info: &vk::RenderPassBeginInfo<'_>) {
        native!(self.cx, BeginPass);
        // SAFETY: A compatible framebuffer and its attachment views remain live through execution.
        unsafe {
            self.cx
                .raw
                .cmd_begin_render_pass(self.cmd, info, vk::SubpassContents::INLINE)
        };
    }

    pub fn end_pass(&self) {
        native!(self.cx, EndPass);
        // SAFETY: The validated pass started rendering on this command buffer.
        unsafe {
            if self.cx.profile.rendering == Path::Legacy {
                self.cx.raw.cmd_end_render_pass(self.cmd);
            } else if let Some(ext) = &self.cx.extensions.rendering {
                ext.cmd_end_rendering(self.cmd);
            } else {
                self.cx.raw.cmd_end_rendering(self.cmd);
            }
        }
    }

    pub fn viewport(&self, v: vk::Viewport) {
        native!(self.cx, Viewport);
        // SAFETY: The viewport was checked against the device limits before encoding.
        unsafe { self.cx.raw.cmd_set_viewport(self.cmd, 0, &[v]) };
    }

    pub fn blend_constants(&self, v: [f32; 4]) {
        native!(self.cx, BlendConstants);
        // SAFETY: The bound pipeline declares blend constants dynamic and each channel was
        // checked finite.
        unsafe { self.cx.raw.cmd_set_blend_constants(self.cmd, &v) };
    }

    pub fn scissor(&self, v: vk::Rect2D) {
        native!(self.cx, Scissor);
        // SAFETY: The rectangle was checked against the active render area before encoding.
        unsafe { self.cx.raw.cmd_set_scissor(self.cmd, 0, &[v]) };
    }

    pub fn bind_pipeline(&self, pipeline: vk::Pipeline) {
        native!(self.cx, BindPipeline);
        // SAFETY: The staged pipeline is live and compatible with this graphics pass.
        unsafe {
            self.cx
                .raw
                .cmd_bind_pipeline(self.cmd, vk::PipelineBindPoint::GRAPHICS, pipeline)
        };
    }

    pub fn bind_set(&self, layout: vk::PipelineLayout, slot: u32, set: vk::DescriptorSet) {
        native!(self.cx, BindSets);
        // SAFETY: Preflight matched the set with the pipeline layout at this slot.
        unsafe {
            self.cx.raw.cmd_bind_descriptor_sets(
                self.cmd,
                vk::PipelineBindPoint::GRAPHICS,
                layout,
                slot,
                &[set],
                &[],
            );
        }
    }

    pub fn bind_vertex(&self, slot: u32, b: &Buffer, offset: u64, size: u64) {
        native!(self.cx, BindVertex);
        // SAFETY: Preflight checked the slot and range, and any use of an unsized binding.
        unsafe {
            if self.cx.profile.vertex_binding == Path::Legacy {
                self.cx
                    .raw
                    .cmd_bind_vertex_buffers(self.cmd, slot, &[b.raw()], &[offset]);
            } else if let Some(ext) = &self.cx.extensions.vertices {
                ext.cmd_bind_vertex_buffers2(
                    self.cmd,
                    slot,
                    &[b.raw()],
                    &[offset],
                    Some(&[size]),
                    None,
                );
            } else {
                self.cx.raw.cmd_bind_vertex_buffers2(
                    self.cmd,
                    slot,
                    &[b.raw()],
                    &[offset],
                    Some(&[size]),
                    None,
                );
            }
        }
    }

    pub fn bind_index(&self, b: &Buffer, kind: vk::IndexType, offset: u64, size: u64) {
        #[cfg(test)]
        crate::model::index(kind);
        native!(self.cx, BindIndex);
        // SAFETY: Direct index spans are checked. Indirect indexed draws require sized, robust index access.
        unsafe {
            if let Some(ext) = &self.cx.extensions.indices {
                ext.cmd_bind_index_buffer2(self.cmd, b.raw(), offset, size, kind);
            } else {
                self.cx
                    .raw
                    .cmd_bind_index_buffer(self.cmd, b.raw(), offset, kind);
            }
        }
    }
}
