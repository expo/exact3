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
    pub transfers: Transfers,
    pub present_held: Vec<ffi::PresentTransient>,
}

fn drawer_for<'a>(
    encoder: &ffi::Encoder,
    slot: &'a mut Option<ffi::PresentDrawer>,
) -> ffi::Result<&'a mut ffi::PresentDrawer> {
    if slot.is_none() {
        *slot = Some(ffi::PresentDrawer::new(&encoder.cx)?);
    }
    Ok(slot.as_mut().unwrap())
}

impl<'a> Recording<'a> {
    pub fn new(hazards: &'a Hazards, pictures: &'a BTreeMap<u32, present::Picture>) -> Self {
        Self {
            access: Accesses::new(hazards),
            transfers: Transfers::default(),
            pictures,
            present_held: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        encoder: &ffi::Encoder,
        frame: &Frame,
        r: &Resources<'_>,
        belt: &mut Belt,
        passes: &mut legacy::Passes<'_>,
        present_drawer: &mut Option<ffi::PresentDrawer>,
        #[cfg(feature = "borrowed-presentation")] mut borrowed: Option<(
            ffi::borrowed::Target,
            &preflight::Formats,
        )>,
        mut timestamps: Option<&mut timestamps::Submission>,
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
                    if texture.desc.usage.contains(TextureUsage::TRANSIENT) {
                        self.access.initialize_transient_image(h.index, texture);
                    } else {
                        self.access
                            .initialize_image(h.index, texture, TRANSFER_WRITE);
                        self.access.flush(encoder, count);
                        if texture.desc.format.is_compressed() {
                            self.zero_compressed_image(encoder, texture, belt, count)
                                .map_err(fail)?;
                        } else {
                            encoder.zero_image(
                                texture.raw.allocated(),
                                texture.range(0, texture.levels, 0, texture.desc.layers.max(1)),
                            );
                        }
                    }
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
                    let align = texture.desc.format.bytes_per_block() as usize;
                    let row = texture.desc.format.row_bytes(area.width) as usize;
                    let len = row * texture.desc.format.block_rows(area.height) as usize;
                    let span = self
                        .transfers
                        .reserve(&encoder.cx, belt, len, align.max(4), count)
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
                        texture.raw.allocated(),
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
                    self.transfers.reads.push(Read::Texture {
                        slice: span,
                        id: *into,
                        size,
                        format,
                    });
                }
                ReadBuffer {
                    buffer,
                    offset,
                    size,
                    into,
                } => {
                    let src = r.buffer(buffer.index);
                    let len = *size as usize;
                    let span = self
                        .transfers
                        .reserve(&encoder.cx, belt, len, 4, count)
                        .map_err(fail)?;
                    self.transfers.prepare(span, encoder, count);
                    self.access.buffer(buffer.index, src, TRANSFER_READ, false);
                    self.access.flush(encoder, count);
                    encoder.copy_buffer(
                        src,
                        self.transfers.buffer(span),
                        &[vk::BufferCopy {
                            src_offset: *offset,
                            dst_offset: span.offset as u64,
                            size: *size,
                        }],
                    );
                    count.buffer_copies(1);
                    self.transfers.reads.push(Read::Buffer {
                        slice: span,
                        id: *into,
                    });
                }
                BeginComputePass(desc) => {
                    let rest = &frame.commands[i + 1..];
                    let slot = timestamps
                        .as_deref_mut()
                        .and_then(|ts| ts.begin_pass(encoder, desc.pass));
                    let n = compute::pass(encoder, &mut self.access, r, desc, rest, count)
                        .map_err(fail)?;
                    if let Some(ts) = timestamps.as_deref() {
                        ts.end_pass(encoder, slot);
                    }
                    i += n + 1;
                }
                BeginRenderPass(desc) => {
                    let rest = &frame.commands[i + 1..];
                    let slot = timestamps
                        .as_deref_mut()
                        .and_then(|ts| ts.begin_pass(encoder, desc.pass));
                    let n = render::pass(encoder, &mut self.access, r, desc, rest, passes, count)
                        .map_err(fail)?;
                    if let Some(ts) = timestamps.as_deref() {
                        ts.end_pass(encoder, slot);
                    }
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
                        let needs_draw = picture.rotation != ffi::PresentRotation::Deg0
                            || src.desc.size != picture.extent;
                        if needs_draw {
                            let dst_view = picture.view.ok_or_else(|| {
                                fail(ffi::Error::from(String::from("Vulkan present draw requires COLOR_ATTACHMENT swapchain view; fix: attach a color-attachable surface")))
                            })?;
                            self.access.image(
                                texture.index,
                                src,
                                range,
                                Layout::SHADER_READ_ONLY_OPTIMAL,
                                SAMPLED,
                                false,
                            );
                            self.access.swap_image(
                                surface.0,
                                picture,
                                Layout::COLOR_ATTACHMENT_OPTIMAL,
                                COLOR,
                                true,
                            );
                            self.access.flush(encoder, count);
                            let drawer =
                                drawer_for(encoder, present_drawer).map_err(|e| fail(e.into()))?;
                            let lease = drawer
                                .draw(
                                    encoder,
                                    src.raw.raw(),
                                    crate::convert::format(src.desc.format),
                                    dst_view,
                                    crate::convert::format(picture.format),
                                    picture.extent,
                                    picture.rotation,
                                )
                                .map_err(|e| fail(e.into()))?;
                            self.present_held.push(lease);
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
                    #[cfg(feature = "borrowed-presentation")]
                    if let Some((target, formats)) = borrowed.take() {
                        let format = crate::convert::format(image.desc.format);
                        if !formats
                            .optimal(format)
                            .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR)
                        {
                            return Err(fail(ffi::Error::from(String::from(
                                "borrowed presentation requires a filterable source; fix: use RGBA8",
                            ))));
                        }
                        let drawer =
                            drawer_for(encoder, present_drawer).map_err(|e| fail(e.into()))?;
                        let barriers = target
                            .draw(
                                encoder,
                                drawer,
                                image.raw.raw(),
                                format,
                                &mut self.present_held,
                            )
                            .map_err(|e| fail(e.into()))?;
                        count.barrier_calls(barriers);
                    }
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
                self.transfers.reads.push(Read::Texture {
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

    /// Initializes every mip level and array layer of a block-compressed texture
    /// using valid block-buffer copies instead of `vkCmdClearColorImage`, which
    /// Vulkan forbids for compressed formats (LLP 1226.001 D1).
    fn zero_compressed_image(
        &mut self,
        encoder: &ffi::Encoder,
        texture: &resources::Texture,
        belt: &mut Belt,
        count: &mut Counters,
    ) -> Result<(), ffi::Error> {
        let block = zero_compressed_block(texture.desc.format);
        let format = texture.desc.format;
        let align = (format.bytes_per_block() as usize).max(4);
        let layers = texture.desc.layers.max(1);
        for mip in 0..texture.levels {
            let mw = (texture.desc.size.width >> mip).max(1);
            let mh = (texture.desc.size.height >> mip).max(1);
            let row = format.row_bytes(mw) as usize;
            let len = row * format.block_rows(mh) as usize;
            let span = self
                .transfers
                .reserve(&encoder.cx, belt, len, align, count)?;
            for dst in self.transfers.write(span).chunks_exact_mut(16) {
                dst.copy_from_slice(block);
            }
            self.transfers.prepare(span, encoder, count);
            let area = Rect {
                x: 0,
                y: 0,
                width: mw,
                height: mh,
            };
            for layer in 0..layers {
                encoder.write_image(
                    self.transfers.buffer(span),
                    texture.raw.allocated(),
                    copy(texture, span.offset, &area, layer, mip),
                );
            }
        }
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

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Work {
    None,
    Surfaces,
    NativePresent { tail: usize },
    Commands,
}

impl Work {
    pub(super) fn records_after_skipped_acquires(&self, frame: &Frame) -> bool {
        match *self {
            Self::NativePresent { tail } => frame.commands[tail..].iter().any(records_commands),
            Self::Commands => true,
            Self::Surfaces | Self::None => false,
        }
    }
}

pub(super) fn classify<'a>(
    commands: impl Iterator<Item = &'a Command>,
    native: impl Fn(SurfaceId) -> bool,
) -> Work {
    let mut work = Work::None;
    for (index, command) in commands.enumerate() {
        match command {
            Command::Present {
                target: PresentTarget::Surface { surface, .. },
            } => {
                if native(*surface) {
                    return Work::NativePresent { tail: index + 1 };
                }
                work = Work::Surfaces;
            }
            command if records_commands(command) => return Work::Commands,
            _ => {}
        }
    }
    work
}

fn records_commands(command: &Command) -> bool {
    match command {
        Command::Present {
            target: PresentTarget::Surface { .. },
        } => false,
        Command::WriteBuffer { bytes, .. } => bytes.length != 0,
        Command::CreateTexture(_, d) | Command::CreateMipTexture(_, d, _) => {
            !d.usage.contains(TextureUsage::TRANSIENT)
        }
        Command::CreateBuffer(..)
        | Command::WriteTexture(..)
        | Command::WriteTextureMip(..)
        | Command::BeginRenderPass(..)
        | Command::BeginComputePass(..)
        | Command::ReadTexture { .. }
        | Command::ReadBuffer { .. }
        | Command::CopyTexture { .. }
        | Command::Present { .. } => true,
        _ => false,
    }
}

/// Returns a valid 16-byte transparent-black block for compressed image
/// zero-initialization via `vkCmdCopyBufferToImage` (LLP 1226.001 D1).
pub(crate) fn zero_compressed_block(format: Format) -> &'static [u8; 16] {
    /// Valid 2D LDR ASTC void-extent block decoding to transparent black `[0, 0, 0, 0]`.
    const ASTC_ZERO_BLOCK: [u8; 16] = [
        0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    /// Valid BC7 mode 6 block decoding to transparent black `[0, 0, 0, 0]`.
    const BC7_ZERO_BLOCK: [u8; 16] = [0xC0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    match format {
        Format::Bc7RgbaUnorm | Format::Bc7RgbaUnormSrgb => &BC7_ZERO_BLOCK,
        _ => &ASTC_ZERO_BLOCK,
    }
}

#[cfg(test)]
mod compressed_zero_init_tests {
    use super::*;

    #[test]
    fn compressed_formats_select_valid_block_buffer_zero_blocks() {
        assert!(Format::Astc4x4Unorm.is_compressed());
        assert!(Format::Astc4x4UnormSrgb.is_compressed());
        assert!(Format::Astc8x8Unorm.is_compressed());
        assert!(Format::Bc7RgbaUnorm.is_compressed());
        assert!(!Format::Rgba8Unorm.is_compressed());
        assert_eq!(
            zero_compressed_block(Format::Astc4x4Unorm),
            &[
                0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0
            ]
        );
        assert_eq!(
            zero_compressed_block(Format::Bc7RgbaUnorm),
            &[0xC0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }
}
