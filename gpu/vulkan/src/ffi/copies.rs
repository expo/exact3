use super::*;
use crate::profile::Path;

impl Encoder {
    pub fn copy_buffer(&self, src: &Buffer, dst: &Buffer, regions: &[vk::BufferCopy]) {
        let (src, dst) = (src.raw(), dst.raw());
        let raw = &self.cx.raw;
        // SAFETY: The belt and destination are different buffers with validated transfer ranges.
        unsafe {
            if self.cx.profile.copies == Path::Legacy {
                raw.cmd_copy_buffer(self.cmd, src, dst, regions);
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
