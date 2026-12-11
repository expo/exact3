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
    #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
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
    #[cfg(debug_assertions)]
    pub fn idle_bytes(&self) -> u64 {
        let chunks = self.0.values().flat_map(|b| &b.free);
        chunks.map(|c| crate::memory::size(&*c.buffer)).sum()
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
pub(super) enum PendingReadback {
    Texture(Readback),
    Buffer(BufferReadback),
}
impl PendingReadback {
    pub fn finish(&self) -> Result<ReplyBody, String> {
        match self {
            Self::Texture(r) => r.finish(),
            Self::Buffer(b) => b.finish(),
        }
    }
    #[cfg(debug_assertions)]
    pub fn buffer(&self) -> &Obj<dyn MTLBuffer> {
        match self {
            Self::Texture(r) => &r.buffer,
            Self::Buffer(b) => &b.buffer,
        }
    }
}
pub(super) struct BufferReadback {
    pub buffer: Obj<dyn MTLBuffer>,
    pub len: usize,
    pub id: ReadbackId,
}
impl BufferReadback {
    pub fn finish(&self) -> Result<ReplyBody, String> {
        Ok(ReplyBody::BufferReadback {
            id: self.id,
            bytes: ffi::read_bytes(&self.buffer, self.len)?,
        })
    }
}
#[cfg(exact_world_snapshot)]
pub(super) struct PresentSnapshotReadback {
    pub buffer: Obj<dyn MTLBuffer>,
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub sink: std::sync::Arc<surface::SnapshotSink>,
}

#[cfg(exact_world_snapshot)]
impl PresentSnapshotReadback {
    pub fn finish(&self) {
        if let Ok(bytes) = ffi::read(
            &self.buffer,
            (self.width as usize) * 4,
            self.pitch,
            self.height as usize,
        ) {
            self.sink.publish(self.width, self.height, bytes);
        }
    }
}

#[derive(Default)]
pub(super) struct Transfers {
    pub chunks: Vec<Chunk>,
    cursor: usize,
    borrowed: BTreeMap<usize, usize>,
    pub indirect_scratch: Vec<Obj<dyn MTLBuffer>>,
    pub indirect_cursor: usize,
    pub reads: Vec<PendingReadback>,
    #[cfg(exact_world_snapshot)]
    pub present_snapshots: Vec<PresentSnapshotReadback>,
    pub skipped: Vec<SurfaceId>,
    pub acquired: Vec<(SurfaceId, bool)>,
    pub ticket: Option<feedback::Ticket>,
    pub snapshots: Vec<(SurfaceId, Obj<dyn MTLTexture>)>,
    pub timestamps: Option<timestamps::Submission>,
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
    /// The upload chunks, indirect scratch buffers, and readback buffers this submission holds.
    #[cfg(debug_assertions)]
    pub fn held_bytes(&self) -> u64 {
        let chunks = self.chunks.iter().map(|c| &c.buffer);
        let buffers = chunks
            .chain(self.indirect_scratch.iter())
            .chain(self.reads.iter().map(|r| r.buffer()));
        buffers.map(|b| crate::memory::size(&**b)).sum()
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
        // Committed with the frame: a frame that fails to encode leaves it.
        let mut discarded = if device.discarded.is_empty() {
            std::collections::BTreeSet::new()
        } else {
            device.discarded.clone()
        };
        let zeros = device.zeros.clone();
        let mut surfaces = Vec::new();
        let mut picture = None;
        let mut iter = frame.commands.iter();
        while let Some(c) = iter.next() {
            let r = Resources {
                live: &device.resources,
                staged,
            };
            match c {
                Command::BeginRenderPass(pass) => {
                    if !discarded.is_empty() {
                        for a in &pass.colors {
                            if a.load == ColorLoad::Load {
                                let vd = r.view_data(a.view.index);
                                let t = r.texture(vd.texture);
                                define(
                                    &mut discarded,
                                    vd.texture,
                                    t,
                                    vd.base_mip,
                                    1,
                                    &mut blit,
                                    scope,
                                    &zeros,
                                    &mut device.count,
                                )?;
                            }
                        }
                        if let Some(a) = &pass.depth
                            && matches!(a.load, DepthLoad::Load)
                        {
                            let vd = r.view_data(a.view.index);
                            let t = r.texture(vd.texture);
                            define(
                                &mut discarded,
                                vd.texture,
                                t,
                                vd.base_mip,
                                1,
                                &mut blit,
                                scope,
                                &zeros,
                                &mut device.count,
                            )?;
                        }
                        for h in &pass.reads {
                            let t = r.texture(h.index);
                            define(
                                &mut discarded,
                                h.index,
                                t,
                                0,
                                t.levels,
                                &mut blit,
                                scope,
                                &zeros,
                                &mut device.count,
                            )?;
                        }
                    }
                    blit.end();
                    let commands = iter.as_slice();
                    let end = commands
                        .iter()
                        .position(|c| matches!(c, Command::EndRenderPass))
                        .expect("validated pass");
                    let commands = &commands[..end];
                    let clamped_spec =
                        indirect::prepare_pass(device, self, scope, commands, staged)?;
                    #[cfg(all(
                        test,
                        any(target_os = "macos", target_env = "sim"),
                        debug_assertions
                    ))]
                    let no_depth =
                        (device.seed != tests::Seed::NilDepthState).then_some(&*device.no_depth);
                    #[cfg(not(all(
                        test,
                        any(target_os = "macos", target_env = "sim"),
                        debug_assertions
                    )))]
                    let no_depth = Some(&*device.no_depth);
                    let r = Resources {
                        live: &device.resources,
                        staged,
                    };
                    let clamped =
                        clamped_spec.map(|(buf_idx, base_offset, count)| indirect::PassIndirect {
                            buffer: &self.indirect_scratch[buf_idx],
                            base_offset,
                            count,
                        });
                    let sample = self
                        .timestamps
                        .as_mut()
                        .and_then(|sub| sub.attach_pass(pass.pass));
                    render::render(
                        scope,
                        pass,
                        commands,
                        &r,
                        render::PassContext {
                            no_depth,
                            sample,
                            indirect: clamped,
                        },
                        &mut device.count,
                    )?;
                    iter.nth(end);
                    let stores = pass.colors.iter().map(|a| (a.view, a.store, a.resolve));
                    let depth = pass.depth.iter().map(|a| (a.view, a.store, None));
                    for (view, store, resolve) in stores.chain(depth) {
                        let vd = r.view_data(view.index);
                        let key = (vd.texture, vd.base_mip);
                        let ordinary = !vd.transient;
                        #[cfg(all(
                            test,
                            any(target_os = "macos", target_env = "sim"),
                            debug_assertions
                        ))]
                        let ordinary = ordinary && device.seed != tests::Seed::KeepDiscarded;
                        if store == Store::Discard && resolve.is_none() && ordinary {
                            discarded.insert(key);
                        } else if !discarded.is_empty() {
                            discarded.remove(&key);
                        }
                        if let Some(h) = resolve
                            && !discarded.is_empty()
                        {
                            let rd = r.view_data(h.index);
                            discarded.remove(&(rd.texture, rd.base_mip));
                        }
                    }
                }
                Command::BeginComputePass(pass) => {
                    if !discarded.is_empty() {
                        for view in pass.reads.iter().chain(&pass.writes) {
                            let vd = r.view_data(view.index);
                            let t = r.texture(vd.texture);
                            define(
                                &mut discarded,
                                vd.texture,
                                t,
                                vd.base_mip,
                                vd.mip_count,
                                &mut blit,
                                scope,
                                &zeros,
                                &mut device.count,
                            )?;
                        }
                    }
                    blit.end();
                    let commands = iter.as_slice();
                    let end = commands
                        .iter()
                        .position(|c| matches!(c, Command::EndComputePass))
                        .expect("validated compute pass");
                    let commands = &commands[..end];
                    let sample = self
                        .timestamps
                        .as_mut()
                        .and_then(|sub| sub.attach_pass(pass.pass));
                    compute::compute(scope, commands, &r, sample, &mut device.count)?;
                    iter.nth(end);
                }
                Command::CreateTexture(h, _) | Command::CreateMipTexture(h, _, _) => {
                    let t = r.texture(h.index);
                    if !discarded.is_empty() {
                        discarded.retain(|&(tex, _)| tex != h.index);
                    }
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
                    let level = if let Command::WriteTextureMip(_, _, _, _, _, level) = c {
                        *level
                    } else {
                        0
                    };
                    let t = r.texture(h.index);
                    define(
                        &mut discarded,
                        h.index,
                        t,
                        level,
                        1,
                        &mut blit,
                        scope,
                        &zeros,
                        &mut device.count,
                    )?;
                    let raw = t.raw.clone();
                    let (_, bh) = t.desc.format.block_size();
                    let row = t.desc.format.row_bytes(rect.width) as usize;
                    let pitch = row.next_multiple_of(256);
                    let data = arena(frame, *bytes)?;
                    let block_rows = t.desc.format.block_rows(rect.height) as usize;
                    let rows = (RUN / pitch).max(1);
                    for first in (0..block_rows).step_by(rows) {
                        let count = rows.min(block_rows - first);
                        let (buffer, offset) = self.reserve(device, pitch * count, 256)?;
                        for y in 0..count {
                            let source = (first + y) * *source_pitch as usize;
                            ffi::write(&buffer, offset + y * pitch, &data[source..source + row])?;
                        }
                        let y_off = (first * bh as usize) as u32;
                        let h_px = (rect.height - y_off).min((count * bh as usize) as u32);
                        ffi::TextureCopy {
                            buffer: &buffer,
                            offset,
                            pitch,
                            texture: &raw,
                            rect: Rect {
                                y: rect.y + y_off,
                                height: h_px,
                                ..*rect
                            },
                            layer: *layer,
                            level,
                        }
                        .encode(blit.get(scope, &mut device.count)?, false);
                    }
                    device.count.upload_bytes_logical((row * block_rows) as u64);
                }
                Command::Present {
                    target: PresentTarget::Surface { surface, texture },
                } if device.layers.contains_key(surface) => {
                    picture = Some(*surface);
                    let source = r.texture(texture.index);
                    define(
                        &mut discarded,
                        texture.index,
                        source,
                        0,
                        1,
                        &mut blit,
                        scope,
                        &zeros,
                        &mut device.count,
                    )?;
                    let at = frame.commands.len() - iter.len();
                    // A picture converted into the layer's format is read by a
                    // kernel, so from the surface's snapshot, which it may read.
                    let layer_cfg = device.layers[surface].config_size();
                    let converts = device.layers[surface].format() != source.desc.format;
                    let scales = source.desc.size.width != layer_cfg.0
                        || source.desc.size.height != layer_cfg.1;
                    let missing = device.layers[surface].drawable_known_missing();
                    let image = if !missing
                        && (converts
                            || scales
                            || last_texture_writes
                                .get_or_insert_with(|| {
                                    device.count.present_scan_commands(iter.len() as u64);
                                    last_writes(iter.as_slice(), at, &r)
                                })
                                .get(&texture.index)
                                .is_some_and(|last| *last >= at))
                    {
                        #[cfg(all(
                            test,
                            any(target_os = "macos", target_env = "sim"),
                            debug_assertions
                        ))]
                        let any_format = device.seed == tests::Seed::SnapshotAnyFormat;
                        #[cfg(not(all(
                            test,
                            any(target_os = "macos", target_env = "sim"),
                            debug_assertions
                        )))]
                        let any_format = false;
                        // A snapshot serves a source of its own format, readable
                        // by the conversion where the present converts.
                        let fits = |image: &&Obj<dyn MTLTexture>| {
                            any_format
                                || (image.pixelFormat() == source.raw.pixelFormat()
                                    && image.width() == source.raw.width()
                                    && image.height() == source.raw.height()
                                    && (!(converts || scales)
                                        || image.usage().contains(MTLTextureUsage::ShaderRead)))
                        };
                        let snapshot = match device.layers[surface].snapshot.as_ref().filter(fits) {
                            Some(image) => image.clone(),
                            None => {
                                let mut desc = source.desc.clone();
                                if converts || scales {
                                    desc.usage = desc.usage | TextureUsage::TEXTURE_BINDING;
                                }
                                let image = ffi::texture(&device.raw, &desc, 1)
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
                    surfaces.push((*surface, image, missing));
                }
                Command::Present { .. } => picture = None,
                Command::CopyTexture {
                    source,
                    region,
                    target,
                    x,
                    y,
                } => {
                    // A discarded target is zeroed too: the copy leaves the
                    // rest of it as the reference does.
                    for h in [source, target] {
                        let t = r.texture(h.index);
                        define(
                            &mut discarded,
                            h.index,
                            t,
                            0,
                            1,
                            &mut blit,
                            scope,
                            &zeros,
                            &mut device.count,
                        )?;
                    }
                    ffi::copy_region(
                        blit.get(scope, &mut device.count)?,
                        &r.texture(source.index).raw,
                        region,
                        &r.texture(target.index).raw,
                        [*x, *y],
                    )
                }
                Command::ReadTexture { texture, into } => {
                    let t = r.texture(texture.index);
                    define(
                        &mut discarded,
                        texture.index,
                        t,
                        0,
                        1,
                        &mut blit,
                        scope,
                        &zeros,
                        &mut device.count,
                    )?;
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
                    self.reads.push(PendingReadback::Texture(Readback {
                        buffer,
                        width,
                        height,
                        format: t.desc.format,
                        id: *into,
                        pitch,
                    }));
                }
                Command::ReadBuffer {
                    buffer,
                    offset,
                    size,
                    into,
                } => {
                    let len = *size as usize;
                    device.count.allocations(1);
                    let staging = shared(&device.raw, len)?;
                    ffi::copy_buffer(
                        blit.get(scope, &mut device.count)?,
                        r.buffer(buffer.index),
                        *offset as usize,
                        &staging,
                        0,
                        len,
                    );
                    self.reads.push(PendingReadback::Buffer(BufferReadback {
                        buffer: staging,
                        len,
                        id: *into,
                    }));
                }
                _ => {}
            }
        }
        // Drawable acquisition follows every offscreen encoder, even for interleaved presents.
        blit.end();
        let mut drawables = Vec::new();
        #[cfg(exact_world_snapshot)]
        let mut offscreen_presents: Vec<SurfaceId> = Vec::new();
        for (id, src, missing) in surfaces {
            let surface = device.layers.get_mut(&id).expect("attached surface");
            #[cfg(debug_assertions)]
            device
                .frame_record
                .encoders_before_first_drawable
                .get_or_insert(device.count.encoders_opened - initial_encoders);

            #[cfg(exact_world_snapshot)]
            let offscreen_probe = surface
                .snapshot_sink
                .as_ref()
                .is_some_and(|s| s.is_offscreen_probe());

            #[cfg(exact_world_snapshot)]
            if !missing && offscreen_probe {
                let (cfg_w, cfg_h) = surface.config_size();
                let format = surface.format();
                let need_alloc = surface.offscreen_target.as_ref().is_none_or(|t| {
                    t.width() != cfg_w as usize
                        || t.height() != cfg_h as usize
                        || t.pixelFormat() != pixel_format(format)
                });
                if need_alloc {
                    let desc = TextureDesc {
                        size: Size {
                            width: cfg_w.max(1),
                            height: cfg_h.max(1),
                        },
                        format,
                        usage: TextureUsage::RENDER_ATTACHMENT
                            | TextureUsage::COPY_DST
                            | TextureUsage::COPY_SRC
                            | TextureUsage::STORAGE_BINDING,
                        samples: SampleCount::One,
                        layers: 0,
                    };
                    let tex = ffi::texture(&device.raw, &desc, 1)
                        .ok_or("offscreen snapshot target allocation failed")?;
                    device.count.allocations(1);
                    surface.offscreen_target = Some(tex);
                }
                let dst = surface
                    .offscreen_target
                    .as_ref()
                    .expect("allocated offscreen target")
                    .clone();
                let same_size = src.width() == dst.width() && src.height() == dst.height();
                if same_size && src.pixelFormat() == dst.pixelFormat() {
                    ffi::copy_image(blit.get(scope, &mut device.count)?, &src, &dst);
                } else if !same_size {
                    blit.end();
                    if device.scaler.is_none() {
                        device.scaler = ffi::native("make the present scaler", || {
                            ffi::bilinear_scale(&device.raw)
                        })?;
                    }
                    let scaler = device
                        .scaler
                        .as_deref()
                        .ok_or("no present scaler; fix: present at drawable extent")?;
                    ffi::scale_image(scaler, scope.cmd, &src, &dst);
                    device.count.encoders_opened(1);
                } else {
                    blit.end();
                    let conversion = device
                        .conversion
                        .as_deref()
                        .ok_or("no present conversion; fix: attach the layer as a window")?;
                    ffi::convert_image(conversion, scope.cmd, &src, &dst);
                    device.count.encoders_opened(1);
                }
                if let Some(sink) = surface.snapshot_sink.clone() {
                    self.capture_present_snapshot(
                        (&device.raw, &mut device.count),
                        &mut blit,
                        scope,
                        &dst,
                        sink,
                    )?;
                }
                self.acquired.push((id, true));
                offscreen_presents.push(id);
                continue;
            }

            if !missing
                && let Some((drawable, dst)) = surface.acquire()?
                && std::ptr::eq(
                    &*ffi::texture_device(&dst)
                        .ok_or("Metal drawable texture device unavailable")?,
                    &*device.raw,
                )
            {
                let (read, format) = (surface.read, surface.format());
                #[cfg(exact_world_snapshot)]
                let snap_sink = surface
                    .snapshot_sink
                    .as_ref()
                    .filter(|s| s.is_enabled())
                    .cloned();
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                let seed = device.seed;
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                let read_first = read.filter(|_| seed == tests::Seed::ReadsBeforePicture);
                #[cfg(not(all(
                    test,
                    any(target_os = "macos", target_env = "sim"),
                    debug_assertions
                )))]
                let read_first = None;
                if let Some(into) = read_first {
                    self.read_drawable(
                        (&device.raw, &mut device.count),
                        &mut blit,
                        scope,
                        &dst,
                        format,
                        into,
                    )?;
                }
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                let skips = seed == tests::Seed::SkipsConversion;
                #[cfg(not(all(
                    test,
                    any(target_os = "macos", target_env = "sim"),
                    debug_assertions
                )))]
                let skips = false;
                let same_size = src.width() == dst.width() && src.height() == dst.height();
                if same_size && src.pixelFormat() == dst.pixelFormat() {
                    ffi::copy_image(blit.get(scope, &mut device.count)?, &src, &dst);
                } else if !same_size {
                    blit.end();
                    if device.scaler.is_none() {
                        device.scaler = ffi::native("make the present scaler", || {
                            ffi::bilinear_scale(&device.raw)
                        })?;
                    }
                    let scaler = device
                        .scaler
                        .as_deref()
                        .ok_or("no present scaler; fix: present at drawable extent")?;
                    ffi::scale_image(scaler, scope.cmd, &src, &dst);
                    device.count.encoders_opened(1);
                } else if skips {
                } else {
                    blit.end();
                    let conversion = device
                        .conversion
                        .as_deref()
                        .ok_or("no present conversion; fix: attach the layer as a window")?;
                    ffi::convert_image(conversion, scope.cmd, &src, &dst);
                    device.count.encoders_opened(1);
                }
                if let Some(into) = read.filter(|_| read_first.is_none()) {
                    self.read_drawable(
                        (&device.raw, &mut device.count),
                        &mut blit,
                        scope,
                        &dst,
                        format,
                        into,
                    )?;
                }
                #[cfg(exact_world_snapshot)]
                if let Some(sink) = snap_sink {
                    self.capture_present_snapshot(
                        (&device.raw, &mut device.count),
                        &mut blit,
                        scope,
                        &dst,
                        sink,
                    )?;
                }
                self.acquired.push((id, true));
                drawables.push((id, drawable));
            } else {
                self.acquired.push((id, false));
                self.skipped.push(id);
            }
        }
        blit.end();
        for (id, drawable) in drawables {
            let ticket = if picture == Some(id) {
                Some(self.ticket.insert(device.feedback.ticket()).callback())
            } else {
                None
            };
            device.layers[&id].present(scope.cmd, &drawable, device.submitting, ticket);
            device.count.presents(1);
        }
        #[cfg(exact_world_snapshot)]
        for id in offscreen_presents {
            if picture == Some(id) {
                let cb = self.ticket.insert(device.feedback.ticket()).callback();
                ffi::on_completed(scope.cmd, move |ok| {
                    if ok {
                        cb(Some(objc2_quartz_core::CACurrentMediaTime()));
                    } else {
                        cb(Some(0.0));
                    }
                });
            }
            device.count.presents(1);
        }
        device.discarded = discarded;
        Ok(())
    }
}
impl Transfers {
    /// Reads a drawable back as it stands at this point of the frame.
    fn read_drawable<'a>(
        &mut self,
        (raw, count): (&ProtocolObject<dyn MTLDevice>, &mut MetalCounters),
        blit: &mut Blit<'a>,
        scope: &'a ffi::EncoderScope<'a>,
        dst: &ProtocolObject<dyn MTLTexture>,
        format: Format,
        into: ReadbackId,
    ) -> Result<(), String> {
        let (width, height) = (dst.width() as u32, dst.height() as u32);
        let pitch = (width as usize * format.bytes_per_pixel() as usize).next_multiple_of(256);
        count.allocations(1);
        let buffer = shared(raw, pitch * height as usize)?;
        ffi::TextureCopy {
            buffer: &buffer,
            offset: 0,
            pitch,
            texture: dst,
            rect: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            layer: 0,
            level: 0,
        }
        .encode(blit.get(scope, count)?, true);
        self.reads.push(PendingReadback::Texture(Readback {
            buffer,
            width,
            height,
            format,
            id: into,
            pitch,
        }));
        Ok(())
    }

    #[cfg(exact_world_snapshot)]
    fn capture_present_snapshot<'a>(
        &mut self,
        (raw, count): (&ProtocolObject<dyn MTLDevice>, &mut MetalCounters),
        blit: &mut Blit<'a>,
        scope: &'a ffi::EncoderScope<'a>,
        dst: &ProtocolObject<dyn MTLTexture>,
        sink: std::sync::Arc<surface::SnapshotSink>,
    ) -> Result<(), String> {
        let (width, height) = (dst.width() as u32, dst.height() as u32);
        if width == 0 || height == 0 {
            return Ok(());
        }
        let pitch = (width as usize * 4).next_multiple_of(256);
        count.allocations(1);
        let buffer = shared(raw, pitch * height as usize)?;
        ffi::TextureCopy {
            buffer: &buffer,
            offset: 0,
            pitch,
            texture: dst,
            rect: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            layer: 0,
            level: 0,
        }
        .encode(blit.get(scope, count)?, true);
        self.present_snapshots.push(PresentSnapshotReadback {
            buffer,
            width,
            height,
            pitch,
            sink,
        });
        Ok(())
    }
}
type TextureWrites = BTreeMap<u32, usize>;

fn last_writes(commands: &[Command], start: usize, r: &Resources<'_>) -> TextureWrites {
    let mut last = TextureWrites::new();
    for (i, command) in commands.iter().enumerate() {
        let mut written = |texture: u32| {
            last.insert(texture, start + i);
        };
        match command {
            Command::WriteTexture(texture, ..)
            | Command::WriteTextureMip(texture, _, _, _, _, 0)
            | Command::CopyTexture {
                target: texture, ..
            } => {
                written(texture.index);
            }
            Command::BeginRenderPass(pass) => {
                for color in &pass.colors {
                    let vd = r.view_data(color.view.index);
                    if vd.base_mip == 0 {
                        written(vd.texture);
                    }
                    if let Some(resolve) = color.resolve {
                        let rd = r.view_data(resolve.index);
                        if rd.base_mip == 0 {
                            written(rd.texture);
                        }
                    }
                }
            }
            Command::BeginComputePass(pass) => {
                for view in &pass.writes {
                    let vd = r.view_data(view.index);
                    if vd.base_mip == 0 {
                        written(vd.texture);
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
/// Zeroes any mip levels in `[base_mip .. base_mip + mip_count)` of texture `tex_id`
/// that a discarding store left undefined.
#[allow(clippy::too_many_arguments)]
fn define<'a>(
    discarded: &mut std::collections::BTreeSet<(u32, u32)>,
    tex_id: u32,
    t: &TextureData,
    base_mip: u32,
    mip_count: u32,
    blit: &mut Blit<'a>,
    scope: &'a ffi::EncoderScope<'a>,
    zeros: &ProtocolObject<dyn MTLBuffer>,
    count: &mut MetalCounters,
) -> Result<(), String> {
    if discarded.is_empty() {
        return Ok(());
    }
    let end_mip = base_mip.saturating_add(mip_count).min(t.levels);
    for level in base_mip..end_mip {
        if !discarded.remove(&(tex_id, level)) {
            continue;
        }
        if t.desc.samples != SampleCount::One {
            blit.end();
            clear_multisample(scope, t, count)?;
        } else {
            clear_texture_mip(blit.get(scope, count)?, zeros, t, level);
        }
    }
    Ok(())
}
fn clear_texture(
    blit: &ProtocolObject<dyn MTLBlitCommandEncoder>,
    zeros: &ProtocolObject<dyn MTLBuffer>,
    t: &TextureData,
) {
    for level in 0..t.levels {
        clear_texture_mip(blit, zeros, t, level);
    }
}
fn clear_texture_mip(
    blit: &ProtocolObject<dyn MTLBlitCommandEncoder>,
    zeros: &ProtocolObject<dyn MTLBuffer>,
    t: &TextureData,
    level: u32,
) {
    let (_, bh) = t.desc.format.block_size();
    let width = (t.desc.size.width >> level).max(1);
    let height = (t.desc.size.height >> level).max(1);
    let pitch = (t.desc.format.row_bytes(width) as usize).next_multiple_of(256);
    let block_rows = t.desc.format.block_rows(height) as usize;
    let rows = (zeros.length() / pitch).max(1);
    for layer in 0..t.desc.layers.max(1) {
        for first in (0..block_rows).step_by(rows) {
            let count = rows.min(block_rows - first);
            let y = (first * bh as usize) as u32;
            let rect = Rect {
                x: 0,
                y,
                width,
                height: (height - y).min((count * bh as usize) as u32),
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
