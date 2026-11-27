use super::*;
const CHUNK: usize = 1 << 20;

/// Keep enough free storage for three submissions at the current upload size.
#[derive(Default)]
pub(super) struct Belt {
    free: Vec<Chunk>,
    chunks: usize,
    max_size: usize,
}
impl Belt {
    pub fn submitted(&mut self, transfers: &Transfers) {
        if transfers.chunks.is_empty() {
            return;
        }
        self.chunks = transfers.chunks.len() * 3;
        self.max_size = transfers
            .chunks
            .iter()
            .map(|b| b.buffer.length())
            .max()
            .unwrap();
        self.free.retain(|b| b.buffer.length() <= self.max_size);
        self.free.truncate(self.chunks);
    }
    pub fn recycle(&mut self, buffers: Vec<Chunk>) {
        self.free.extend(
            buffers
                .into_iter()
                .filter(|b| b.buffer.length() <= self.max_size)
                .take(self.chunks.saturating_sub(self.free.len())),
        );
    }
}
pub(super) struct Chunk {
    buffer: Obj<dyn MTLBuffer>,
    requested: usize,
}
pub(super) struct Readback {
    pub buffer: Obj<dyn MTLBuffer>,
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub id: ReadbackId,
    pub pitch: usize,
}
impl Readback {
    pub fn finish(self) -> ReplyBody {
        let Self {
            width,
            height,
            format,
            ..
        } = self;
        ReplyBody::Readback {
            id: self.id,
            width,
            height,
            format,
            bytes: ffi::read(
                &self.buffer,
                (width * format.bytes_per_pixel()) as usize,
                self.pitch,
                height as usize,
            ),
        }
    }
}
#[derive(Default)]
pub(super) struct Transfers {
    pub chunks: Vec<Chunk>,
    cursor: usize,
    pub reads: Vec<Readback>,
    pub skipped: Vec<SurfaceId>,
    blit: Option<Obj<dyn MTLBlitCommandEncoder>>,
}
impl Transfers {
    pub fn end_blit(&mut self) {
        if let Some(b) = self.blit.take() {
            b.endEncoding();
        }
    }
    fn blit(
        &mut self,
        cmd: &ProtocolObject<dyn MTLCommandBuffer>,
        count: &mut MetalCounters,
    ) -> Result<&ProtocolObject<dyn MTLBlitCommandEncoder>, String> {
        if self.blit.is_none() {
            self.blit = Some(
                cmd.blitCommandEncoder()
                    .ok_or("Metal blit encoder allocation failed")?,
            );
            count.encoders_opened(1);
        }
        Ok(self.blit.as_deref().unwrap())
    }
    fn reserve(
        &mut self,
        device: &mut MetalDevice,
        len: usize,
        alignment: usize,
    ) -> Result<(Obj<dyn MTLBuffer>, usize), String> {
        let requested = CHUNK.max(len);
        let start = self.cursor.next_multiple_of(alignment);
        if let Some(b) = self.chunks.last()
            && start + len <= b.buffer.length()
        {
            self.cursor = start + len;
            return Ok((b.buffer.clone(), start));
        }
        let buf = if let Some(i) = device
            .belt
            .free
            .iter()
            .position(|b| b.requested == requested)
        {
            device.belt.free.swap_remove(i)
        } else {
            device.count.staging_allocations(1);
            Chunk {
                buffer: shared(&device.raw, requested)?,
                requested,
            }
        };
        self.cursor = len;
        let buffer = buf.buffer.clone();
        self.chunks.push(buf);
        Ok((buffer, 0))
    }
    pub fn encode(
        &mut self,
        device: &mut MetalDevice,
        staged: &Map,
        cmd: &ProtocolObject<dyn MTLCommandBuffer>,
        frame: &Frame,
    ) -> Result<(), String> {
        #[cfg(debug_assertions)]
        let initial_encoders = device.count.encoders_opened;
        let mut surfaces = Vec::new();
        let mut iter = frame.commands.iter();
        while let Some(c) = iter.next() {
            let r = Resources {
                live: &device.resources,
                staged,
            };
            match c {
                Command::BeginRenderPass(pass) => {
                    self.end_blit();
                    let commands = iter.as_slice();
                    let end = commands
                        .iter()
                        .position(|c| matches!(c, Command::EndRenderPass))
                        .expect("validated pass");
                    render::render(cmd, pass, &commands[..end], &r, &mut device.count)?;
                    iter.nth(end);
                }
                Command::CreateTexture(h, _) | Command::CreateMipTexture(h, _, _) => {
                    let t = r.texture(h.index);
                    if !t.desc.usage.contains(TextureUsage::TRANSIENT) {
                        if t.desc.samples != SampleCount::One {
                            self.end_blit();
                            clear_multisample(cmd, t, &mut device.count)?;
                        } else {
                            let blit = self.blit(cmd, &mut device.count)?;
                            clear_texture(blit, &device.zeros, t);
                        }
                    }
                }
                Command::WriteBuffer {
                    buffer,
                    offset,
                    bytes,
                } if bytes.length > 0 => {
                    let dst = r.buffer(buffer.index).clone();
                    let data = arena(frame, *bytes)?;
                    let (src, start) = self.reserve(device, data.len(), 4)?;
                    ffi::write(&src, start, data);
                    ffi::copy_buffer(
                        self.blit(cmd, &mut device.count)?,
                        &src,
                        start,
                        &dst,
                        *offset as usize,
                        data.len(),
                    );
                    device.count.upload_bytes_logical(data.len() as u64);
                }
                Command::WriteTexture(h, rect, bytes, source_pitch, layer)
                | Command::WriteTextureMip(h, rect, bytes, source_pitch, layer, _) => {
                    let t = r.texture(h.index);
                    let raw = t.raw.clone();
                    let row = rect.width as usize * t.desc.format.bytes_per_pixel() as usize;
                    let pitch = row.next_multiple_of(256);
                    let (buffer, offset) =
                        self.reserve(device, pitch * rect.height as usize, 256)?;
                    let data = arena(frame, *bytes)?;
                    for y in 0..rect.height as usize {
                        let start = y * (*source_pitch as usize);
                        ffi::write(&buffer, offset + y * pitch, &data[start..start + row]);
                    }
                    let level = if let Command::WriteTextureMip(_, _, _, _, _, level) = c {
                        *level
                    } else {
                        0
                    };
                    ffi::TextureCopy {
                        buffer: &buffer,
                        offset,
                        pitch,
                        texture: &raw,
                        rect: rect.clone(),
                        layer: *layer,
                        level,
                    }
                    .encode(self.blit(cmd, &mut device.count)?, false);
                    device
                        .count
                        .upload_bytes_logical((row * rect.height as usize) as u64);
                }
                Command::Present {
                    target: PresentTarget::Surface { surface, texture },
                } if device.layers.contains_key(surface) => {
                    surfaces.push((*surface, r.texture(texture.index).raw.clone()));
                }
                Command::ReadTexture { texture, into } => {
                    let t = r.texture(texture.index);
                    let Size { width, height } = t.desc.size;
                    let pitch = (width as usize * t.desc.format.bytes_per_pixel() as usize)
                        .next_multiple_of(256);
                    device.count.allocations(1);
                    let buffer = shared(&device.raw, pitch * height as usize)?;
                    ffi::TextureCopy {
                        buffer: &buffer,
                        offset: 0,
                        pitch,
                        texture: &t.raw,
                        rect: Rect {
                            x: 0,
                            y: 0,
                            width,
                            height,
                        },
                        layer: 0,
                        level: 0,
                    }
                    .encode(self.blit(cmd, &mut device.count)?, true);
                    self.reads.push(Readback {
                        buffer,
                        width,
                        height,
                        format: t.desc.format,
                        id: *into,
                        pitch,
                    });
                }
                _ => {}
            }
        }
        // Drawable acquisition follows every offscreen encoder, even for interleaved presents.
        self.end_blit();
        let mut drawables = Vec::new();
        for (id, src) in surfaces {
            let surface = device.layers.get_mut(&id).expect("attached layer");
            #[cfg(debug_assertions)]
            device
                .frame_record
                .encoders_before_first_drawable
                .get_or_insert(device.count.encoders_opened - initial_encoders);
            if let Some((drawable, dst)) = surface.acquire()
                && std::ptr::eq(&*dst.device(), &*device.raw)
            {
                ffi::blit_drawable(self.blit(cmd, &mut device.count)?, &src, &dst);
                drawables.push((id, drawable));
            } else {
                self.skipped.push(id);
            }
        }
        self.end_blit();
        for (id, drawable) in drawables {
            device.layers[&id].present(cmd, &drawable);
            device.count.presents(1);
        }
        Ok(())
    }
}
pub(super) fn shared(
    device: &ProtocolObject<dyn MTLDevice>,
    bytes: usize,
) -> Result<Obj<dyn MTLBuffer>, String> {
    if bytes > device.maxBufferLength() {
        return Err("staging range exceeds Metal buffer limit".into());
    }
    device
        .newBufferWithLength_options(bytes, MTLResourceOptions::StorageModeShared)
        .ok_or_else(|| "Metal staging allocation failed".into())
}
fn clear_texture(
    blit: &ProtocolObject<dyn MTLBlitCommandEncoder>,
    zeros: &ProtocolObject<dyn MTLBuffer>,
    t: &TextureData,
) {
    for level in 0..t.levels {
        let width = (t.desc.size.width >> level).max(1);
        let height = (t.desc.size.height >> level).max(1);
        let pitch =
            (width as usize * t.desc.format.bytes_per_pixel() as usize).next_multiple_of(256);
        let rows = zeros.length() / pitch;
        for layer in 0..t.desc.layers.max(1) {
            for y in (0..height).step_by(rows) {
                let rect = Rect {
                    x: 0,
                    y,
                    width,
                    height: (height - y).min(rows as u32),
                };
                ffi::TextureCopy {
                    buffer: zeros,
                    offset: 0,
                    pitch,
                    texture: &t.raw,
                    rect,
                    layer,
                    level,
                }
                .encode(blit, false);
            }
        }
    }
}
fn clear_multisample(
    cmd: &ProtocolObject<dyn MTLCommandBuffer>,
    t: &TextureData,
    count: &mut MetalCounters,
) -> Result<(), String> {
    let pass = MTLRenderPassDescriptor::new();
    if t.desc.format == Format::Depth32Float {
        let a = pass.depthAttachment();
        a.setTexture(Some(&t.raw));
        a.setLoadAction(MTLLoadAction::Clear);
        a.setClearDepth(0.);
        a.setStoreAction(MTLStoreAction::Store);
    } else {
        let a = ffi::pass_color(&pass, 0);
        a.setTexture(Some(&t.raw));
        a.setLoadAction(MTLLoadAction::Clear);
        a.setClearColor(MTLClearColor {
            red: 0.,
            green: 0.,
            blue: 0.,
            alpha: 0.,
        });
        a.setStoreAction(MTLStoreAction::Store);
    }
    cmd.renderCommandEncoderWithDescriptor(&pass)
        .ok_or("Metal clear encoder allocation failed")?
        .endEncoding();
    count.encoders_opened(1);
    Ok(())
}
