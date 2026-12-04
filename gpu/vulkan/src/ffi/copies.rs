use super::*;
use crate::profile::Path;

impl Encoder {
    pub fn copy_buffer(&self, src: &Buffer, dst: &Buffer, regions: &[vk::BufferCopy]) {
        native!(self.cx, Copy);
        let (src, dst) = (src.raw(), dst.raw());
        let raw = &self.cx.raw;
        // SAFETY: The belt and destination are different buffers with validated transfer ranges.
        unsafe {
            if self.cx.profile.copies == Path::Legacy {
                raw.cmd_copy_buffer(self.cmd, src, dst, regions);
            } else if regions.len() <= 16 {
                let mut stack = [vk::BufferCopy2::default(); 16];
                for (dst_r, r) in stack.iter_mut().zip(regions) {
                    *dst_r = vk::BufferCopy2::default()
                        .src_offset(r.src_offset)
                        .dst_offset(r.dst_offset)
                        .size(r.size);
                }
                let info = vk::CopyBufferInfo2::default()
                    .src_buffer(src)
                    .dst_buffer(dst)
                    .regions(&stack[..regions.len()]);
                if let Some(ext) = &self.cx.extensions.copies {
                    ext.cmd_copy_buffer2(self.cmd, &info);
                } else {
                    raw.cmd_copy_buffer2(self.cmd, &info);
                }
            } else {
                let regions: Vec<_> = regions
                    .iter()
                    .map(|r| {
                        vk::BufferCopy2::default()
                            .src_offset(r.src_offset)
                            .dst_offset(r.dst_offset)
                            .size(r.size)
                    })
                    .collect();
                let info = vk::CopyBufferInfo2::default()
                    .src_buffer(src)
                    .dst_buffer(dst)
                    .regions(&regions);
                if let Some(ext) = &self.cx.extensions.copies {
                    ext.cmd_copy_buffer2(self.cmd, &info);
                } else {
                    raw.cmd_copy_buffer2(self.cmd, &info);
                }
            }
        }
        #[cfg(test)]
        self.cx
            .trace
            .borrow_mut()
            .buffer_copy_bytes
            .extend(regions.iter().map(|r| r.size));
    }

    pub fn write_image(&self, src: &Buffer, dst: &Image, region: vk::BufferImageCopy) {
        native!(self.cx, Copy);
        let (src, dst) = (src.raw(), dst.raw());
        let layout = vk::ImageLayout::TRANSFER_DST_OPTIMAL;
        let raw = &self.cx.raw;
        // SAFETY: The subresource is a transfer destination and the belt span covers its rows.
        unsafe {
            if self.cx.profile.copies == Path::Legacy {
                raw.cmd_copy_buffer_to_image(self.cmd, src, dst, layout, &[region]);
            } else {
                let regions = [region2(region)];
                let info = vk::CopyBufferToImageInfo2::default()
                    .src_buffer(src)
                    .dst_image(dst)
                    .dst_image_layout(layout)
                    .regions(&regions);
                if let Some(ext) = &self.cx.extensions.copies {
                    ext.cmd_copy_buffer_to_image2(self.cmd, &info);
                } else {
                    raw.cmd_copy_buffer_to_image2(self.cmd, &info);
                }
            }
        }
    }

    pub fn read_image(&self, src: vk::Image, dst: &Buffer, region: vk::BufferImageCopy) {
        native!(self.cx, Copy);
        let dst = dst.raw();
        let layout = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
        let raw = &self.cx.raw;
        // SAFETY: The subresource is a transfer source and the readback buffer covers its rows.
        unsafe {
            if self.cx.profile.copies == Path::Legacy {
                raw.cmd_copy_image_to_buffer(self.cmd, src, layout, dst, &[region]);
            } else {
                let regions = [region2(region)];
                let info = vk::CopyImageToBufferInfo2::default()
                    .src_image(src)
                    .src_image_layout(layout)
                    .dst_buffer(dst)
                    .regions(&regions);
                if let Some(ext) = &self.cx.extensions.copies {
                    ext.cmd_copy_image_to_buffer2(self.cmd, &info);
                } else {
                    raw.cmd_copy_image_to_buffer2(self.cmd, &info);
                }
            }
        }
    }
}

impl Encoder {
    /// Converts the host's RGBA8 target into the window's BGRA8 image at the same extent.
    pub fn blit_window(
        &self,
        src: vk::Image,
        dst: vk::Image,
        layers: vk::ImageSubresourceLayers,
        size: exact_gpu_device::Size,
    ) {
        let offsets = [
            vk::Offset3D::default(),
            vk::Offset3D {
                x: size.width as i32,
                y: size.height as i32,
                z: 1,
            },
        ];
        let region = vk::ImageBlit::default()
            .src_subresource(layers)
            .src_offsets(offsets)
            .dst_subresource(layers)
            .dst_offsets(offsets);
        native!(self.cx, Copy);
        // SAFETY: Attachment checked the blit format features. Preflight matched the source
        // extent, and the tracker transitioned the source and acquired image for transfer.
        unsafe {
            self.cx.raw.cmd_blit_image(
                self.cmd,
                src,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                dst,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
                vk::Filter::NEAREST,
            );
        }
    }

    pub fn copy_image(&self, src: vk::Image, dst: vk::Image, region: vk::ImageCopy) {
        native!(self.cx, Copy);
        let (from, to) = (
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let raw = &self.cx.raw;
        // SAFETY: Shared validation checks two distinct single-sample, single-layer images
        // of one format and a region inside both; the tracker put each in its transfer layout.
        unsafe {
            if self.cx.profile.copies == Path::Legacy {
                raw.cmd_copy_image(self.cmd, src, from, dst, to, &[region]);
            } else {
                let regions = [vk::ImageCopy2::default()
                    .src_subresource(region.src_subresource)
                    .src_offset(region.src_offset)
                    .dst_subresource(region.dst_subresource)
                    .dst_offset(region.dst_offset)
                    .extent(region.extent)];
                let info = vk::CopyImageInfo2::default()
                    .src_image(src)
                    .src_image_layout(from)
                    .dst_image(dst)
                    .dst_image_layout(to)
                    .regions(&regions);
                if let Some(ext) = &self.cx.extensions.copies {
                    ext.cmd_copy_image2(self.cmd, &info);
                } else {
                    raw.cmd_copy_image2(self.cmd, &info);
                }
            }
        }
    }

    pub fn draw(&self, vertices: &exact_gpu_device::Span, instances: &exact_gpu_device::Span) {
        native!(self.cx, Draw);
        // SAFETY: A compatible graphics pipeline and its checked resources are bound.
        unsafe {
            self.cx.raw.cmd_draw(
                self.cmd,
                vertices.end - vertices.start,
                instances.end - instances.start,
                vertices.start,
                instances.start,
            );
        }
    }

    pub fn draw_indexed(
        &self,
        indices: &exact_gpu_device::Span,
        base: i32,
        instances: &exact_gpu_device::Span,
    ) {
        native!(self.cx, DrawIndexed);
        // SAFETY: The index span fits the bound range and vertex fetch uses device robustness.
        unsafe {
            self.cx.raw.cmd_draw_indexed(
                self.cmd,
                indices.end - indices.start,
                instances.end - instances.start,
                indices.start,
                base,
                instances.start,
            );
        }
    }

    pub fn draw_indirect(&self, buffer: &Buffer, offset: u64, indexed: bool) {
        native!(self.cx, DrawIndirect);
        // SAFETY: The aligned argument fits the buffer. Indexed indirect requires sized robust indices.
        unsafe {
            if indexed {
                self.cx
                    .raw
                    .cmd_draw_indexed_indirect(self.cmd, buffer.raw(), offset, 1, 20);
            } else {
                self.cx
                    .raw
                    .cmd_draw_indirect(self.cmd, buffer.raw(), offset, 1, 16);
            }
        }
    }

    pub fn push_fragment_constants(&self, layout: vk::PipelineLayout, bytes: &[u8]) {
        // SAFETY: Push stage and byte range match the bound pre-rotation pipeline layout.
        unsafe {
            self.cx.raw.cmd_push_constants(
                self.cmd,
                layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                bytes,
            );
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

fn region2(r: vk::BufferImageCopy) -> vk::BufferImageCopy2<'static> {
    vk::BufferImageCopy2::default()
        .buffer_offset(r.buffer_offset)
        .buffer_row_length(r.buffer_row_length)
        .buffer_image_height(r.buffer_image_height)
        .image_subresource(r.image_subresource)
        .image_offset(r.image_offset)
        .image_extent(r.image_extent)
}
