use crate::{
    ffi,
    hazards::*,
    resources::{Resources, Texture, extent},
    transfer::{Belt, Read, Span, Transfers},
    *,
};
use ash::vk;

const COPY_REGIONS: usize = 256;
/// LLP 1187 D2: an upload is copied in runs of at most 2 MiB.
pub(super) const UPLOAD_RUN: usize = 2 << 20;

pub(super) struct Recording<'a> {
    pub access: Accesses<'a>,
    pictures: &'a BTreeMap<u32, present::Picture>,
    rotate_kit: Option<&'a resources::rotate::RotateKit>,
    pub transfers: Transfers,
}

impl<'a> Recording<'a> {
    pub fn new(
        hazards: &'a Hazards,
        pictures: &'a BTreeMap<u32, present::Picture>,
        rotate_kit: Option<&'a resources::rotate::RotateKit>,
    ) -> Self {
        Self {
            access: Accesses::new(hazards),
            transfers: Transfers::default(),
            pictures,
            rotate_kit,
        }
    }

    pub fn run(
        &mut self,
        encoder: &ffi::Encoder,
        frame: &Frame,
        r: &Resources<'_>,
        belt: &mut Belt,
        passes: &mut legacy::Passes<'_>,
        count: &mut Counters,
    ) -> Result<(), (u32, ffi::Error)> {
        use Command::*;
        let mut i = 0;
        while let Some(c) = frame.commands.get(i) {
            let fail = |e: ffi::Error| (i as u32, e);
            match c {
                CreateBuffer(h, _) => {
                    let buffer = r.buffer(h.index);
                    self.access.buffer(h.index, buffer, TRANSFER_WRITE, true);
                    self.access.flush(encoder, count);
                    encoder.zero_buffer(buffer);
                }
                CreateTexture(h, _) | CreateMipTexture(h, ..) => {
                    let texture = r.texture(h.index);
                    self.access
                        .initialize_image(h.index, texture, TRANSFER_WRITE);
                    self.access.flush(encoder, count);
                    encoder.zero_image(
                        &texture.raw,
                        texture.range(0, texture.levels, 0, texture.desc.layers.max(1)),
                    );
                }
                WriteBuffer { buffer, .. } => {
                    let used = self.write_run(
                        encoder,
                        frame,
                        i,
                        (buffer.index, r.buffer(buffer.index)),
                        belt,
                        count,
                    )?;
                    i += used;
                    continue;
                }
                WriteTexture(h, area, bytes, pitch, layer)
                | WriteTextureMip(h, area, bytes, pitch, layer, _) => {
                    let mip = if let WriteTextureMip(.., mip) = c {
                        *mip
                    } else {
                        0
                    };
                    let texture = r.texture(h.index);
                    let range = texture.range(mip, 1, *layer, 1);
                    self.access.define(encoder, count, h.index, texture, range);
                    let pixel = texture.desc.format.bytes_per_pixel() as usize;
                    let row = area.width as usize * pixel;
                    let len = row * area.height as usize;
                    let span = self
                        .transfers
                        .reserve(&encoder.cx, belt, len, pixel.max(4), count)
                        .map_err(fail)?;
                    let data = arena(frame, *bytes).map_err(|e| fail(e.into()))?;
                    for (y, dst) in self.transfers.write(span).chunks_exact_mut(row).enumerate() {
                        let offset = y * *pitch as usize;
                        dst.copy_from_slice(&data[offset..offset + row]);
                    }
                    self.transfers.prepare(span, encoder, count);
                    self.access.image(
                        h.index,
                        texture,
                        range,
                        Layout::TRANSFER_DST_OPTIMAL,
                        TRANSFER_WRITE,
                        true,
                    );
                    self.access.flush(encoder, count);
                    encoder.write_image(
                        self.transfers.buffer(span),
                        &texture.raw,
                        copy(texture, span.offset, area, *layer, mip),
                    );
                    count.upload_bytes(len as u64);
                }
                CopyTexture {
                    source,
                    region: area,
                    target,
                    x,
                    y,
                } => {
                    let (from, to) = (r.texture(source.index), r.texture(target.index));
                    let (a, b) = (from.range(0, 1, 0, 1), to.range(0, 1, 0, 1));
                    self.access.define(encoder, count, source.index, from, a);
                    self.access.define(encoder, count, target.index, to, b);
                    self.access.image(
                        source.index,
                        from,
                        a,
                        Layout::TRANSFER_SRC_OPTIMAL,
                        TRANSFER_READ,
                        false,
                    );
                    self.access.image(
                        target.index,
                        to,
                        b,
                        Layout::TRANSFER_DST_OPTIMAL,
                        TRANSFER_WRITE,
                        true,
                    );
                    self.access.flush(encoder, count);
                    let layers = |range: vk::ImageSubresourceRange| {
                        vk::ImageSubresourceLayers::default()
                            .aspect_mask(range.aspect_mask)
                            .mip_level(0)
                            .base_array_layer(0)
                            .layer_count(1)
                    };
                    let offset = |x: u32, y: u32| vk::Offset3D {
                        x: x as i32,
                        y: y as i32,
                        z: 0,
                    };
                    encoder.copy_image(
                        from.raw.raw(),
                        to.raw.raw(),
                        vk::ImageCopy::default()
                            .src_subresource(layers(a))
                            .src_offset(offset(area.x, area.y))
                            .dst_subresource(layers(b))
                            .dst_offset(offset(*x, *y))
                            .extent(vk::Extent3D {
                                width: area.width,
                                height: area.height,
                                depth: 1,
                            }),
                    );
                }
                ReadTexture { texture: h, into } => {
                    let texture = r.texture(h.index);
                    self.access
                        .define(encoder, count, h.index, texture, texture.range(0, 1, 0, 1));
                    let size = texture.desc.size;
                    let format = texture.desc.format;
                    let pixel = format.bytes_per_pixel() as usize;
                    let len = size.width as usize * size.height as usize * pixel;
                    let span = self
                        .transfers
                        .reserve(&encoder.cx, belt, len, pixel.max(4), count)
                        .map_err(fail)?;
                    self.transfers.prepare(span, encoder, count);
                    let area = Rect {
                        x: 0,
                        y: 0,
                        width: size.width,
                        height: size.height,
                    };
                    self.access.image(
                        h.index,
                        texture,
                        texture.range(0, 1, 0, 1),
                        Layout::TRANSFER_SRC_OPTIMAL,
                        TRANSFER_READ,
                        false,
                    );
                    self.access.flush(encoder, count);
                    encoder.read_image(
                        texture.raw.raw(),
                        self.transfers.buffer(span),
                        copy(texture, span.offset, &area, 0, 0),
                    );
                    self.transfers.reads.push(Read {
                        slice: span,
                        id: *into,
                        size,
                        format,
                    });
                }
                BeginRenderPass(desc) => {
                    let rest = &frame.commands[i + 1..];
                    let n = render::pass(encoder, &mut self.access, r, desc, rest, passes, count)
                        .map_err(fail)?;
                    i += n + 1;
                }
                Present {
                    target: PresentTarget::Surface { surface, texture },
                } => {
                    if let Some(picture) = self.pictures.get(&surface.0) {
                        let src = r.texture(texture.index);
                        let range = src.range(0, 1, 0, 1);
                        self.access
                            .define(encoder, count, texture.index, src, range);
                        if picture.rotation.is_rotated() {
                            let kit = self.rotate_kit.expect("rotate kit prepared");
                            let set = src.rotate_set(&encoder.cx, kit, count).map_err(fail)?;
                            self.access.image(
                                texture.index,
                                src,
                                range,
                                Layout::SHADER_READ_ONLY_OPTIMAL,
                                Scope(Stage::FRAGMENT_SHADER, Access::SHADER_SAMPLED_READ),
                                false,
                            );
                            self.access.swap_image(
                                surface.0,
                                picture,
                                Layout::COLOR_ATTACHMENT_OPTIMAL,
                                Scope(
                                    Stage::COLOR_ATTACHMENT_OUTPUT,
                                    Access::COLOR_ATTACHMENT_WRITE,
                                ),
                                true,
                            );
                            self.access.flush(encoder, count);
                            let area = vk::Rect2D {
                                offset: vk::Offset2D { x: 0, y: 0 },
                                extent: vk::Extent2D {
                                    width: picture.chain_extent.width,
                                    height: picture.chain_extent.height,
                                },
                            };
                            let (pipeline, pipeline_layout, legacy_pass) =
                                kit.format(picture.format);
                            if let Some(pass) = legacy_pass {
                                encoder.start_legacy_pass(
                                    &vk::RenderPassBeginInfo::default()
                                        .render_pass(pass)
                                        .framebuffer(picture.framebuffer)
                                        .render_area(area),
                                );
                            } else {
                                let attachment = vk::RenderingAttachmentInfo::default()
                                    .image_view(picture.view)
                                    .image_layout(Layout::COLOR_ATTACHMENT_OPTIMAL)
                                    .load_op(vk::AttachmentLoadOp::DONT_CARE)
                                    .store_op(vk::AttachmentStoreOp::STORE);
                                encoder.start_pass(
                                    &vk::RenderingInfo::default()
                                        .render_area(area)
                                        .layer_count(1)
                                        .color_attachments(std::slice::from_ref(&attachment)),
                                );
                            }
                            count.passes(1);
                            encoder.bind_pipeline(pipeline);
                            encoder.bind_set(pipeline_layout, 0, set);
                            encoder.viewport(vk::Viewport {
                                x: 0.,
                                y: 0.,
                                width: picture.chain_extent.width as f32,
                                height: picture.chain_extent.height as f32,
                                min_depth: 0.,
                                max_depth: 1.,
                            });
                            encoder.scissor(area);
                            encoder.push_fragment_constants(
                                pipeline_layout,
                                &picture.rotation.push_bytes(),
                            );
                            encoder.draw(
                                &exact_gpu_device::Span { start: 0, end: 3 },
                                &exact_gpu_device::Span { start: 0, end: 1 },
                            );
                            count.draws(1);
                            count.draw_vertices(3);
                            count.draw_instances(1);
                            encoder.end_pass();
                        } else {
                            self.access.image(
                                texture.index,
                                src,
                                range,
                                Layout::TRANSFER_SRC_OPTIMAL,
                                TRANSFER_READ,
                                false,
                            );
                            self.access.swap_image(
                                surface.0,
                                picture,
                                Layout::TRANSFER_DST_OPTIMAL,
                                TRANSFER_WRITE,
                                true,
                            );
                            self.access.flush(encoder, count);
                            let layers = vk::ImageSubresourceLayers::default()
                                .aspect_mask(vk::ImageAspectFlags::COLOR)
                                .layer_count(1);
                            if src.desc.format != picture.format {
                                encoder.blit_window(
                                    src.raw.raw(),
                                    picture.image,
                                    layers,
                                    src.desc.size,
                                );
                            } else {
                                encoder.copy_image(
                                    src.raw.raw(),
                                    picture.image,
                                    vk::ImageCopy::default()
                                        .src_subresource(layers)
                                        .dst_subresource(layers)
                                        .extent(extent(src.desc.size)),
                                );
                            }
                        }
                    }
                }
                Present {
                    target: PresentTarget::SharedTexture(h),
                } => {
                    let image = r.texture(h.index);
                    let range = image.range(0, image.levels, 0, 1);
                    self.access.define(encoder, count, h.index, image, range);
                    self.access.image(
                        h.index,
                        image,
                        range,
                        Layout::SHADER_READ_ONLY_OPTIMAL,
                        SAMPLED,
                        false,
                    );
                    self.access.flush(encoder, count);
                }
                _ => {}
            }
            i += 1;
        }
        for (&id, picture) in self.pictures {
            if let Some((into, size, format)) = picture.readback {
                let layers = vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .layer_count(1);
                let span = self
                    .transfers
                    .reserve(
                        &encoder.cx,
                        belt,
                        size.width as usize * size.height as usize * 4,
                        4,
                        count,
                    )
                    .map_err(|e| (picture.command, e))?;
                self.transfers.prepare(span, encoder, count);
                self.access.swap_image(
                    id,
                    picture,
                    Layout::TRANSFER_SRC_OPTIMAL,
                    TRANSFER_READ,
                    false,
                );
                self.access.flush(encoder, count);
                encoder.read_image(
                    picture.image,
                    self.transfers.buffer(span),
                    vk::BufferImageCopy::default()
                        .buffer_offset(span.offset as u64)
                        .image_subresource(layers)
                        .image_extent(extent(size)),
                );
                self.transfers.reads.push(Read {
                    slice: span,
                    id: into,
                    size,
                    format,
                });
            }
            self.access.swap_image(
                id,
                picture,
                Layout::PRESENT_SRC_KHR,
                Scope(Stage::BOTTOM_OF_PIPE, Access::NONE),
                false,
            );
        }
        self.access.host_reads(self.transfers.read_chunks());
        self.access.flush(encoder, count);
        Ok(())
    }

    fn write_run(
        &mut self,
        encoder: &ffi::Encoder,
        frame: &Frame,
        first: usize,
        (id, dst): (u32, &ffi::Buffer),
        belt: &mut Belt,
        count: &mut Counters,
    ) -> Result<usize, (u32, ffi::Error)> {
        let mut ranges = BTreeMap::<u64, u64>::new();
        let mut regions = Vec::new();
        let mut source: Option<Span> = None;
        let mut used = 0;
        for (i, command) in frame.commands[first..].iter().enumerate() {
            let Command::WriteBuffer {
                buffer,
                offset,
                bytes,
            } = command
            else {
                break;
            };
            if buffer.index != id {
                break;
            }
            used += 1;
            if bytes.length == 0 {
                continue;
            }
            let fail = |e: ffi::Error| ((first + i) as u32, e);
            let data = arena(frame, *bytes).map_err(|e| fail(e.into()))?;
            let run = UPLOAD_RUN;
            #[cfg(test)]
            let run = match encoder.cx.trace.borrow().seed {
                crate::trace::Seed::LongCopy => usize::MAX,
                _ => run,
            };
            for (k, piece) in data.chunks(run).enumerate() {
                let at = *offset + (k * UPLOAD_RUN) as u64;
                let span = self
                    .transfers
                    .reserve(&encoder.cx, belt, piece.len(), 4, count)
                    .map_err(fail)?;
                self.transfers.write(span).copy_from_slice(piece);
                let end = at + piece.len() as u64;
                let overlaps = ranges
                    .range(..end)
                    .next_back()
                    .is_some_and(|(_, &prior_end)| prior_end > at);
                if let Some(prior) = source
                    && (prior.chunk != span.chunk || overlaps || regions.len() == COPY_REGIONS)
                {
                    self.copy_run(encoder, id, dst, prior, &regions, count);
                    ranges.clear();
                    regions.clear();
                }
                source = Some(span);
                ranges.insert(at, end);
                regions.push(vk::BufferCopy {
                    src_offset: span.offset as u64,
                    dst_offset: at,
                    size: piece.len() as u64,
                });
            }
            count.upload_bytes(data.len() as u64);
        }
        if let Some(span) = source {
            self.copy_run(encoder, id, dst, span, &regions, count);
        }
        Ok(used)
    }

    fn copy_run(
        &mut self,
        encoder: &ffi::Encoder,
        id: u32,
        dst: &ffi::Buffer,
        source: Span,
        regions: &[vk::BufferCopy],
        count: &mut Counters,
    ) {
        self.transfers.prepare(source, encoder, count);
        self.access.buffer(id, dst, TRANSFER_WRITE, true);
        self.access.flush(encoder, count);
        encoder.copy_buffer(self.transfers.buffer(source), dst, regions);
        count.buffer_copies(1);
    }
}

fn copy(
    texture: &Texture,
    offset: usize,
    area: &Rect,
    layer: u32,
    mip: u32,
) -> vk::BufferImageCopy {
    vk::BufferImageCopy::default()
        .buffer_offset(offset as u64)
        .image_extent(extent(Size {
            width: area.width,
            height: area.height,
        }))
        .image_offset(vk::Offset3D {
            x: area.x as i32,
            y: area.y as i32,
            z: 0,
        })
        .image_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(texture.range(mip, 1, layer, 1).aspect_mask)
                .mip_level(mip)
                .base_array_layer(layer)
                .layer_count(1),
        )
}

pub(super) fn has_work(frame: &Frame, surface: bool) -> bool {
    frame.commands.iter().any(|c| match c {
        Command::WriteBuffer { bytes, .. } => bytes.length != 0,
        Command::Present {
            target: PresentTarget::Surface { .. },
        } => surface,
        Command::CreateBuffer(..)
        | Command::CreateTexture(..)
        | Command::CreateMipTexture(..)
        | Command::WriteTexture(..)
        | Command::WriteTextureMip(..)
        | Command::BeginRenderPass(..)
        | Command::ReadTexture { .. }
        | Command::CopyTexture { .. }
        | Command::Present { .. } => true,
        _ => false,
    })
}
