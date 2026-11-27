use super::*;
const CHUNK: usize = 1 << 20;
const RUN: usize = 2 * CHUNK;

/// Completed chunks are budgeted by the last accepted upload shape, not by age.
#[derive(Default)]
pub(super) struct Belt(BTreeMap<usize, Bucket>);

#[derive(Default)]
struct Bucket {
    free: Vec<Chunk>,
    quota: usize,
}

impl Belt {
    #[cfg(all(test, target_os = "macos", debug_assertions))]
    pub fn largest_request(&self) -> Option<usize> {
        self.0.keys().next_back().copied()
    }

    pub fn submitted(&mut self, transfers: &mut Transfers) {
        if transfers.chunks.is_empty() {
            return;
        }
        for bucket in self.0.values_mut() {
            bucket.quota = 0;
        }
        for (size, used) in std::mem::take(&mut transfers.borrowed) {
            if used != 0 {
                let bucket = self.0.get_mut(&size).expect("borrowed bucket");
                bucket.free.truncate(bucket.free.len() - used);
            }
        }
        for chunk in &transfers.chunks {
            self.0.entry(chunk.requested).or_default().quota += 3;
        }
        self.0.retain(|_, bucket| {
            bucket.free.truncate(bucket.quota);
            bucket.quota != 0
        });
    }
    pub fn recycle(&mut self, chunks: Vec<Chunk>) {
        for chunk in chunks {
            if let Some(bucket) = self.0.get_mut(&chunk.requested)
                && bucket.free.len() < bucket.quota
            {
                bucket.free.push(chunk);
            }
        }
    }
}
#[derive(Clone)]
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
    pub fn finish(&self) -> Result<ReplyBody, String> {
        let (width, height, format) = (self.width, self.height, self.format);
        Ok(ReplyBody::Readback {
            id: self.id,
            width,
            height,
            format,
            bytes: ffi::read(
                &self.buffer,
                (width * format.bytes_per_pixel()) as usize,
                self.pitch,
                height as usize,
            )?,
        })
    }
}
#[derive(Default)]
pub(super) struct Transfers {
    pub chunks: Vec<Chunk>,
    cursor: usize,
    borrowed: BTreeMap<usize, usize>,
    pub reads: Vec<Readback>,
    pub skipped: Vec<SurfaceId>,
    pub acquired: Vec<SurfaceId>,
    pub snapshots: Vec<(SurfaceId, Obj<dyn MTLTexture>)>,
}

#[derive(Default)]
struct Blit<'a>(Option<ffi::Encoding<'a, dyn MTLBlitCommandEncoder>>);

impl<'a> Blit<'a> {
    fn end(&mut self) {
        if let Some(b) = self.0.take() {
            b.end();
        }
    }
    fn get(
        &mut self,
        scope: &'a ffi::EncoderScope<'a>,
        count: &mut MetalCounters,
    ) -> Result<&ProtocolObject<dyn MTLBlitCommandEncoder>, String> {
        if self.0.is_none() {
            self.0 = Some(
                scope.open(
                    scope
                        .cmd
                        .blitCommandEncoder()
                        .ok_or("Metal blit encoder allocation failed")?,
                ),
            );
            count.encoders_opened(1);
        }
        Ok(self.0.as_deref().unwrap())
    }
}

impl Transfers {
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
        let used = self.borrowed.entry(requested).or_default();
        let buf = device.belt.0.get(&requested).and_then(|bucket| {
            let at = bucket.free.len().checked_sub(*used + 1)?;
            *used += 1;
            Some(bucket.free[at].clone())
        });
        let buf = match buf {
            Some(buf) => buf,
            None => {
                device.count.staging_allocations(1);
                Chunk {
                    buffer: shared(&device.raw, requested)?,
                    requested,
                }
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
        scope: &ffi::EncoderScope<'_>,
        frame: &Frame,
    ) -> Result<(), String> {
        #[cfg(debug_assertions)]
        let initial_encoders = device.count.encoders_opened;
        let mut last_texture_writes = None;
        let mut blit = Blit::default();
        let mut surfaces = Vec::new();
        let mut iter = frame.commands.iter();
        while let Some(c) = iter.next() {
            let r = Resources {
                live: &device.resources,
                staged,
            };
            match c {
                Command::BeginRenderPass(pass) => {
                    blit.end();
                    let commands = iter.as_slice();
                    let end = commands
                        .iter()
                        .position(|c| matches!(c, Command::EndRenderPass))
                        .expect("validated pass");
                    render::render(scope, pass, &commands[..end], &r, &mut device.count)?;
                    iter.nth(end);
                }
                Command::CreateTexture(h, _) | Command::CreateMipTexture(h, _, _) => {
                    let t = r.texture(h.index);
                    if !t.desc.usage.contains(TextureUsage::TRANSIENT) {
                        if t.desc.samples != SampleCount::One {
                            blit.end();
                            clear_multisample(scope, t, &mut device.count)?;
                        } else {
                            let blit = blit.get(scope, &mut device.count)?;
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
                    for (i, run) in data.chunks(RUN).enumerate() {
                        let (src, start) = self.reserve(device, run.len(), 4)?;
                        ffi::write(&src, start, run)?;
                        ffi::copy_buffer(
                            blit.get(scope, &mut device.count)?,
                            &src,
                            start,
                            &dst,
                            *offset as usize + i * RUN,
                            run.len(),
                        );
                    }
                    device.count.upload_bytes_logical(data.len() as u64);
                }
                Command::WriteTexture(h, rect, bytes, source_pitch, layer)
                | Command::WriteTextureMip(h, rect, bytes, source_pitch, layer, _) => {
                    let t = r.texture(h.index);
                    let raw = t.raw.clone();
                    let row = rect.width as usize * t.desc.format.bytes_per_pixel() as usize;
                    let pitch = row.next_multiple_of(256);
                    let data = arena(frame, *bytes)?;
                    let level = if let Command::WriteTextureMip(_, _, _, _, _, level) = c {
                        *level
                    } else {
                        0
                    };
                    let height = rect.height as usize;
                    let rows = RUN / pitch;
                    for first in (0..height).step_by(rows) {
                        let count = rows.min(height - first);
                        let (buffer, offset) = self.reserve(device, pitch * count, 256)?;
                        for y in 0..count {
                            let source = (first + y) * *source_pitch as usize;
                            ffi::write(&buffer, offset + y * pitch, &data[source..source + row])?;
                        }
                        ffi::TextureCopy {
                            buffer: &buffer,
                            offset,
                            pitch,
                            texture: &raw,
                            rect: Rect {
                                y: rect.y + first as u32,
                                height: count as u32,
                                ..*rect
                            },
                            layer: *layer,
                            level,
                        }
                        .encode(blit.get(scope, &mut device.count)?, false);
                    }
                    device
                        .count
                        .upload_bytes_logical((row * rect.height as usize) as u64);
                }
                Command::Present {
                    target: PresentTarget::Surface { surface, texture },
                } if device.layers.contains_key(surface) => {
                    let source = r.texture(texture.index);
                    let at = frame.commands.len() - iter.len();
                    let image = if !device.layers[surface].drawable_known_missing()
                        && last_texture_writes
                            .get_or_insert_with(|| {
                                device.count.present_scan_commands(iter.len() as u64);
                                last_writes(iter.as_slice(), at, &r)
                            })
                            .get(&Retained::as_ptr(&source.raw))
                            .is_some_and(|last| *last >= at)
                    {
                        let snapshot = match &device.layers[surface].snapshot {
                            Some(image) => image.clone(),
                            None => {
                                let image = ffi::texture(&device.raw, &source.desc, 1)
                                    .ok_or("Metal present snapshot unavailable; fix: reduce surface extent")?;
                                device.count.allocations(1);
                                self.snapshots.push((*surface, image.clone()));
                                image
                            }
                        };
                        ffi::copy_image(
                            blit.get(scope, &mut device.count)?,
                            &source.raw,
                            &snapshot,
                        );
                        snapshot
                    } else {
                        source.raw.clone()
                    };
                    surfaces.push((*surface, image));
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
                    .encode(blit.get(scope, &mut device.count)?, true);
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
        blit.end();
        let mut drawables = Vec::new();
        for (id, src) in surfaces {
            let surface = &device.layers[&id];
            self.acquired.push(id);
            #[cfg(debug_assertions)]
            device
                .frame_record
                .encoders_before_first_drawable
                .get_or_insert(device.count.encoders_opened - initial_encoders);
            if let Some((drawable, dst)) = surface.acquire()?
                && std::ptr::eq(
                    &*ffi::texture_device(&dst)
                        .ok_or("Metal drawable texture device unavailable")?,
                    &*device.raw,
                )
            {
                ffi::copy_image(blit.get(scope, &mut device.count)?, &src, &dst);
                drawables.push((id, drawable));
            } else {
                self.skipped.push(id);
            }
        }
        blit.end();
        for (id, drawable) in drawables {
            device.layers[&id].present(scope.cmd, &drawable);
            device.count.presents(1);
        }
        Ok(())
    }
}
type TextureWrites = BTreeMap<*const ProtocolObject<dyn MTLTexture>, usize>;

fn last_writes(commands: &[Command], start: usize, r: &Resources<'_>) -> TextureWrites {
    let mut last = TextureWrites::new();
    for (i, command) in commands.iter().enumerate() {
        let mut written = |texture| {
            last.insert(texture, start + i);
        };
        match command {
            Command::WriteTexture(texture, ..)
            | Command::WriteTextureMip(texture, _, _, _, _, 0) => {
                written(Retained::as_ptr(&r.texture(texture.index).raw));
            }
            Command::BeginRenderPass(pass) => {
                for color in &pass.colors {
                    written(Retained::as_ptr(r.view(color.view.index)));
                    if let Some(resolve) = color.resolve {
                        written(Retained::as_ptr(r.view(resolve.index)));
                    }
                }
            }
            _ => {}
        }
    }
    last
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
    scope: &ffi::EncoderScope<'_>,
    t: &TextureData,
    count: &mut MetalCounters,
) -> Result<(), String> {
    let pass = ffi::pass_descriptor()?;
    if t.desc.format == Format::Depth32Float {
        let a = ffi::pass_depth(&pass)?;
        a.setTexture(Some(&t.raw));
        a.setLoadAction(MTLLoadAction::Clear);
        a.setClearDepth(0.);
        a.setStoreAction(MTLStoreAction::Store);
    } else {
        let a = ffi::pass_color(&pass, 0)?;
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
    scope
        .open(
            scope
                .cmd
                .renderCommandEncoderWithDescriptor(&pass)
                .ok_or("Metal clear encoder allocation failed")?,
        )
        .end();
    count.encoders_opened(1);
    Ok(())
}
