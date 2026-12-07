//! A frame's work recorded into one command list (LLP 1187 D4.1), with the barriers the state
//! tracker derives for it recorded at their transition points, and its uploads staged in runs
//! of at most 2 MiB (LLP 1187 D2, uploads).
use crate::{
    D3d12Device, convert,
    ffi::{self, Encoder, Place, Transition},
    objects::{Group, Named, Object, Objects, Pipeline, Texture, find},
    states::{self, Plan, Point, Res},
};
use exact_gpu_device::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
use windows::Win32::{
    Foundation::RECT,
    Graphics::{
        Direct3D12::*,
        Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT},
    },
};

/// Every upload chunk's size, and so the longest run one copy reads.
pub(crate) const RUN: u64 = 2 << 20;

type Failed = (u32, &'static str, ffi::Error);

/// A copy into a readback buffer, delivered after its submission completes.
pub(crate) struct Readback {
    pub buffer: Rc<ffi::Resource>,
    id: ReadbackId,
    size: Size,
    format: Format,
    pitch: u32,
}

impl Readback {
    pub fn read(&self, cx: &ffi::Context) -> ffi::Result<ReplyBody> {
        let row = (self.size.width * self.format.bytes_per_pixel()) as usize;
        let rows = self.size.height as usize;
        let pitch = self.pitch as usize;
        let raw = cx.read(&self.buffer, pitch * (rows - 1) + row)?;
        let mut bytes = Vec::with_capacity(row * rows);
        for r in 0..rows {
            bytes.extend_from_slice(&raw[r * pitch..r * pitch + row]);
        }
        Ok(ReplyBody::Readback {
            id: self.id,
            width: self.size.width,
            height: self.size.height,
            format: self.format,
            bytes,
        })
    }
}

/// Idle upload chunks, each `RUN` bytes. A chunk returns only after the fence value of its
/// submission; at most three times the chunks of the last accepted upload frame stay idle.
#[derive(Default)]
pub(crate) struct Belt {
    pub idle: Vec<Rc<ffi::Resource>>,
    quota: usize,
}

impl Belt {
    /// Takes back chunks whose submission completed, or that a refused frame took.
    pub fn give(&mut self, chunks: Vec<Rc<ffi::Resource>>) {
        self.idle.extend(chunks);
        self.idle.truncate(self.quota);
    }

    /// Sets the quota from an accepted frame's chunk count; a frame without uploads keeps it.
    pub fn accepted(&mut self, chunks: usize) {
        if chunks != 0 {
            self.quota = 3 * chunks;
            self.idle.truncate(self.quota);
        }
    }
}

/// A native view's 32-bit length. Buffers are at most 2 GiB (preflight), so every bound
/// range fits.
fn length(n: u64, i: u32) -> Result<u32, Failed> {
    u32::try_from(n).map_err(|_| {
        (
            i,
            "view length",
            ffi::Error::from(windows::Win32::Foundation::E_INVALIDARG),
        )
    })
}

/// Whether a frame records anything. Creation alone records nothing: a committed resource is
/// zeroed when it is made.
pub(crate) fn has_work(frame: &Frame) -> bool {
    frame.commands.iter().any(|c| match c {
        Command::WriteBuffer { bytes, .. } => bytes.length != 0,
        Command::WriteTexture(..)
        | Command::WriteTextureMip(..)
        | Command::BeginRenderPass(..)
        | Command::ReadTexture { .. }
        | Command::CopyTexture { .. }
        | Command::Present { .. } => true,
        _ => false,
    })
}

/// What a pass has bound and not yet applied.
#[derive(Default)]
struct Bound {
    pipeline: Option<Rc<Pipeline>>,
    groups: BTreeMap<u32, Rc<Group>>,
    groups_dirty: bool,
    vertices: BTreeMap<u32, D3D12_VERTEX_BUFFER_VIEW>,
    vertices_dirty: bool,
}

struct Recorder<'a> {
    device: &'a mut D3d12Device,
    enc: &'a Encoder,
    frame: &'a Frame,
    staged: &'a Objects,
    plan: &'a Plan,
    /// The surfaces this frame acquired a back buffer of.
    acquired: &'a BTreeSet<u32>,
    /// The next batch of `plan` to record.
    next: usize,
    /// The frame's upload chunks, the last being filled, and its bytes used.
    chunks: Vec<Rc<ffi::Resource>>,
    used: u64,
}

pub(crate) type Recorded = (Plan, Vec<Rc<ffi::Resource>>, Vec<Readback>);

/// Records the frame into `enc`. Nothing it changes on the device is published unless the
/// caller submits: the plan's texture states are returned to commit, and the chunks and
/// readbacks travel with the submission.
pub(crate) fn record(
    device: &mut D3d12Device,
    enc: &Encoder,
    frame: &Frame,
    staged: &Objects,
    acquired: &BTreeSet<u32>,
) -> Result<Recorded, Failed> {
    let named = Named {
        staged,
        live: &device.objects,
        acquired,
    };
    let plan = states::plan(frame, &named, &device.states, device.rule());
    enc.begin(device.cx()).map_err(|e| (0, "command list", e))?;
    let mut r = Recorder {
        device,
        enc,
        frame,
        staged,
        plan: &plan,
        acquired,
        next: 0,
        chunks: vec![],
        used: 0,
    };
    let result = r.commands().and_then(|readbacks| {
        #[cfg(test)]
        enc.mark("end".into());
        r.flush(Point::End);
        debug_assert_eq!(r.next, plan.batches.len(), "every batch recorded");
        enc.close(r.device.cx()).map_err(|e| (0, "close", e))?;
        Ok(readbacks)
    });
    let chunks = std::mem::take(&mut r.chunks);
    match result {
        Ok(readbacks) => Ok((plan, chunks, readbacks)),
        Err(e) => {
            r.device.belt.give(chunks);
            Err(e)
        }
    }
}

impl Recorder<'_> {
    fn object(&self, kind: Kind, index: u32) -> &Object {
        find(self.staged, &self.device.objects, kind, index)
    }
    fn texture(&self, index: u32) -> Rc<Texture> {
        match self.object(Kind::Texture, index) {
            Object::Texture(t) => t.clone(),
            _ => unreachable!("validated texture"),
        }
    }
    fn buffer(&self, index: u32) -> Rc<ffi::Resource> {
        match self.object(Kind::Buffer, index) {
            Object::Buffer(b) => b.clone(),
            _ => unreachable!("validated buffer"),
        }
    }
    fn view(&self, index: u32) -> Rc<crate::objects::View> {
        match self.object(Kind::TextureView, index) {
            Object::View(v) => v.clone(),
            _ => unreachable!("validated view"),
        }
    }

    /// Records the plan's batch at `point`, if it has one, in one barrier call.
    fn flush(&mut self, point: Point) {
        let Some((at, barriers)) = self.plan.batches.get(self.next) else {
            return;
        };
        if *at != point {
            return;
        }
        self.next += 1;
        let raws: Vec<_> = barriers.iter().map(|b| self.native(b.res)).collect();
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut transitions: Vec<_> = barriers
            .iter()
            .zip(&raws)
            .map(|(b, raw)| Transition {
                resource: raw,
                subresource: b.sub,
                before: b.before,
                after: b.after,
            })
            .collect();
        #[cfg(test)]
        if self.device.seed == crate::tests::Seed::ReorderedBatches {
            transitions.reverse();
        }
        self.device.counters.barriers(transitions.len() as u64);
        self.device.counters.barrier_calls(1);
        self.enc.barriers(&transitions);
    }

    fn native(&self, res: Res) -> ID3D12Resource {
        match res {
            Res::Buffer(index) => self.buffer(index).raw.clone(),
            Res::Texture(index) => self.texture(index).resource.raw.clone(),
            Res::Surface(id) => self.device.back_buffer(id),
        }
    }

    /// Reserves `len` bytes at `align` in the frame's last chunk, or at the start of a new
    /// one: an idle chunk whose submission completed, else one made.
    fn reserve(&mut self, len: u64, align: u64) -> Result<(Rc<ffi::Resource>, u64), Failed> {
        let at = self.used.next_multiple_of(align);
        if let Some(chunk) = self.chunks.last()
            && at + len <= chunk.size
        {
            self.used = at + len;
            self.device.counters.upload_reserved(len);
            return Ok((chunk.clone(), at));
        }
        #[cfg(test)]
        if matches!(
            self.device.seed,
            crate::tests::Seed::FailReservation | crate::tests::Seed::ForgetAcquisition
        ) {
            return Err((
                0,
                "upload chunk",
                ffi::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY),
            ));
        }
        let chunk = match self.device.belt.idle.pop() {
            Some(chunk) => chunk,
            None => {
                #[cfg(test)]
                let size = match self.device.seed {
                    crate::tests::Seed::LongRuns => len.max(RUN),
                    _ => RUN,
                };
                #[cfg(not(test))]
                let size = RUN;
                let made = self
                    .device
                    .cx()
                    .buffer(size, ffi::Memory::Upload)
                    .map_err(|e| (0, "upload chunk", e))?;
                self.device.counters.upload_chunks(1);
                Rc::new(made)
            }
        };
        self.chunks.push(chunk.clone());
        self.used = len;
        self.device.counters.upload_reserved(len);
        Ok((chunk, 0))
    }

    /// The bytes a run may take at `align`: what the last chunk has left, or a whole chunk.
    fn room(&self, align: u64) -> u64 {
        let left = self.chunks.last().map_or(0, |c| {
            c.size.saturating_sub(self.used.next_multiple_of(align))
        });
        if left == 0 { RUN } else { left }
    }

    /// Copies `data` into `target` at `offset` in runs of at most one chunk each.
    fn write_buffer(
        &mut self,
        target: &ffi::Resource,
        offset: u64,
        data: &[u8],
    ) -> Result<(), Failed> {
        let mut done = 0;
        while done < data.len() {
            #[cfg(test)]
            let room = match self.device.seed {
                crate::tests::Seed::LongRuns => data.len() as u64,
                _ => self.room(16),
            };
            #[cfg(not(test))]
            let room = self.room(16);
            let take = (data.len() - done).min(room as usize);
            let (chunk, at) = self.reserve(take as u64, 16)?;
            self.device
                .cx()
                .upload(&chunk, at, &data[done..done + take]);
            self.enc
                .copy_buffer(target, offset + done as u64, &chunk, at, take as u64);
            self.device.counters.upload_bytes(take as u64);
            self.device.counters.upload_runs(1);
            done += take;
        }
        Ok(())
    }

    /// Copies a texture region in bands of rows, each band one run in one chunk at the
    /// placement alignment, each row at the pitch alignment.
    fn write_texture(
        &mut self,
        texture: &Texture,
        subresource: u32,
        region: &Rect,
        data: &[u8],
        source_pitch: usize,
    ) -> Result<(), Failed> {
        let (bw, bh) = texture.desc.format.block_size();
        let width = texture.desc.format.row_bytes(region.width) as usize;
        let pitch = (width as u32).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let align = u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT);
        let total_rows = texture.desc.format.block_rows(region.height);
        let mut row = 0;
        while row < total_rows {
            let fits = match self.room(align) / u64::from(pitch) {
                0 => RUN / u64::from(pitch),
                fits => fits,
            };
            let rows = (fits as u32).max(1).min(total_rows - row);
            let (chunk, at) = self.reserve(u64::from(pitch) * u64::from(rows), align)?;
            for r in 0..rows as usize {
                let from = (row as usize + r) * source_pitch;
                let place = at + (r * pitch as usize) as u64;
                self.device
                    .cx()
                    .upload(&chunk, place, &data[from..from + width]);
            }
            let (mut footprint, _) = self.device.cx().footprint(&texture.native, subresource);
            footprint.Offset = at;
            footprint.Footprint.Width = region.width.next_multiple_of(bw);
            footprint.Footprint.Height =
                (rows * bh).min(region.height.next_multiple_of(bh) - row * bh);
            footprint.Footprint.Depth = 1;
            footprint.Footprint.RowPitch = pitch;
            self.enc.copy_texture(
                Place::Subresource(&texture.resource.raw, subresource),
                region.x,
                region.y + row * bh,
                Place::Footprint(&chunk.raw, footprint),
                None,
            );
            self.device
                .counters
                .upload_bytes((width * rows as usize) as u64);
            self.device.counters.upload_runs(1);
            row += rows;
        }
        Ok(())
    }

    fn commands(&mut self) -> Result<Vec<Readback>, Failed> {
        let mut readbacks = Vec::new();
        let mut pass: Option<(PassDesc, Size)> = None;
        let mut bound = Bound::default();
        let frame = self.frame;
        for (i, c) in frame.commands.iter().enumerate() {
            let i = i as u32;
            #[cfg(test)]
            {
                self.enc.mark(format!("before {i}"));
                let next_pass = frame.commands.get(i as usize + 2);
                if self.device.seed == crate::tests::Seed::EarlyBatches
                    && matches!(c, Command::Draw(..))
                    && matches!(next_pass, Some(Command::BeginRenderPass(_)))
                {
                    self.flush(Point::Before(i + 2));
                }
            }
            self.flush(Point::Before(i));
            match c {
                Command::WriteBuffer {
                    buffer,
                    offset,
                    bytes,
                } if bytes.length != 0 => {
                    let data = arena(frame, *bytes).expect("validated range");
                    let target = self.buffer(buffer.index);
                    self.write_buffer(&target, *offset, data)?;
                }
                Command::WriteTexture(h, region, bytes, row, layer)
                | Command::WriteTextureMip(h, region, bytes, row, layer, _) => {
                    let mip = match c {
                        Command::WriteTextureMip(.., mip) => *mip,
                        _ => 0,
                    };
                    let texture = self.texture(h.index);
                    let data = arena(frame, *bytes).expect("validated range");
                    let subresource = mip + layer * texture.levels;
                    self.write_texture(&texture, subresource, region, data, *row as usize)?;
                }
                Command::CopyTexture {
                    source,
                    region,
                    target,
                    x,
                    y,
                } => {
                    let (from, to) = (self.texture(source.index), self.texture(target.index));
                    let whole = (region.x, region.y, region.width, region.height)
                        == (0, 0, from.desc.size.width, from.desc.size.height);
                    let area = D3D12_BOX {
                        left: region.x,
                        top: region.y,
                        front: 0,
                        right: region.x + region.width,
                        bottom: region.y + region.height,
                        back: 1,
                    };
                    self.enc.copy_texture(
                        Place::Subresource(&to.resource.raw, 0),
                        *x,
                        *y,
                        Place::Subresource(&from.resource.raw, 0),
                        (!whole).then_some(area),
                    );
                }
                Command::ReadTexture { texture, into } => {
                    let source = self.texture(texture.index);
                    let (footprint, total) = self.device.cx().footprint(&source.native, 0);
                    let pool = &mut self.device.readback_buffers;
                    let buffer = match pool.iter().position(|b| b.size >= total) {
                        Some(at) => pool.swap_remove(at),
                        None => {
                            let made = self
                                .device
                                .cx()
                                .buffer(total, ffi::Memory::Readback)
                                .map_err(|e| (i, "readback buffer", e))?;
                            self.device.counters.readback_buffers(1);
                            Rc::new(made)
                        }
                    };
                    self.enc.copy_texture(
                        Place::Footprint(&buffer.raw, footprint),
                        0,
                        0,
                        Place::Subresource(&source.resource.raw, 0),
                        None,
                    );
                    readbacks.push(Readback {
                        buffer,
                        id: *into,
                        size: source.desc.size,
                        format: source.desc.format,
                        pitch: footprint.Footprint.RowPitch,
                    });
                }
                Command::Present {
                    target: PresentTarget::Surface { surface, texture },
                } if self.acquired.contains(&surface.0) => {
                    let source = self.texture(texture.index);
                    let target = self.device.back_buffer(surface.0);
                    self.enc.copy_texture(
                        Place::Subresource(&target, 0),
                        0,
                        0,
                        Place::Subresource(&source.resource.raw, 0),
                        None,
                    );
                    #[cfg(test)]
                    if let Some(into) = self.device.capture {
                        readbacks.push(self.capture(i, &target, &source, into)?);
                    }
                }
                Command::Present { .. } => {}
                Command::BeginRenderPass(desc) => {
                    let size = self.begin_pass(desc);
                    pass = Some((desc.clone(), size));
                    bound = Bound::default();
                }
                Command::EndRenderPass => {
                    let (desc, _) = pass.take().expect("validated pass");
                    self.end_pass(i, &desc);
                }
                Command::SetPipeline(h) => {
                    let Object::Pipeline(p) = self.object(Kind::RenderPipeline, h.index) else {
                        unreachable!("validated pipeline")
                    };
                    let p = p.clone();
                    self.enc.pipeline(&p.state, &p.layout.root, p.topology);
                    bound.pipeline = Some(p);
                    bound.groups_dirty = true;
                    bound.vertices_dirty = true;
                }
                Command::SetBindGroup(slot, h) => {
                    let Object::Group(g) = self.object(Kind::BindGroup, h.index) else {
                        unreachable!("validated group")
                    };
                    bound.groups.insert(*slot, g.clone());
                    bound.groups_dirty = true;
                }
                Command::SetVertexBuffer(slot, h, offset, size) => {
                    let buffer = self.buffer(h.index);
                    let view = D3D12_VERTEX_BUFFER_VIEW {
                        BufferLocation: buffer.va + offset,
                        SizeInBytes: length(*size, i)?,
                        StrideInBytes: 0,
                    };
                    bound.vertices.insert(*slot, view);
                    bound.vertices_dirty = true;
                }
                Command::SetIndexBuffer(h, format, offset, size) => {
                    let buffer = self.buffer(h.index);
                    self.enc.index_buffer(D3D12_INDEX_BUFFER_VIEW {
                        BufferLocation: buffer.va + offset,
                        SizeInBytes: length(*size, i)?,
                        Format: match format {
                            IndexFormat::Uint16 => DXGI_FORMAT_R16_UINT,
                            IndexFormat::Uint32 => DXGI_FORMAT_R32_UINT,
                        },
                    });
                }
                Command::SetViewport(v) => self.enc.viewport(D3D12_VIEWPORT {
                    TopLeftX: v.x.value(),
                    TopLeftY: v.y.value(),
                    Width: v.width.value(),
                    Height: v.height.value(),
                    MinDepth: v.min_depth.value(),
                    MaxDepth: v.max_depth.value(),
                }),
                Command::SetScissor(s) => self.enc.scissor(RECT {
                    left: s.x as i32,
                    top: s.y as i32,
                    right: (s.x + s.width) as i32,
                    bottom: (s.y + s.height) as i32,
                }),
                Command::SetBlendConstant(k) => self.enc.blend_constant([
                    k.red.value(),
                    k.green.value(),
                    k.blue.value(),
                    k.alpha.value(),
                ]),
                Command::Draw(vertices, instances) => {
                    self.apply(&mut bound);
                    self.enc
                        .special_constants([vertices.start, instances.start, 0]);
                    self.enc.draw(
                        vertices.end - vertices.start,
                        instances.end - instances.start,
                        vertices.start,
                        instances.start,
                    );
                    self.device.counters.draws(1);
                }
                Command::DrawIndexed(indices, base, instances) => {
                    self.apply(&mut bound);
                    self.enc
                        .special_constants([*base as u32, instances.start, 0]);
                    self.enc.draw_indexed(
                        indices.end - indices.start,
                        instances.end - instances.start,
                        indices.start,
                        *base,
                        instances.start,
                    );
                    self.device.counters.draws(1);
                }
                Command::DrawIndirect(..) | Command::DrawIndexedIndirect(..) => {
                    unreachable!("indirect draws need an ungranted capability")
                }
                _ => {}
            }
        }
        Ok(readbacks)
    }

    /// Reads back the back buffer a present just copied into, in the same list, leaving it in
    /// the copy-destination state the tracker expects.
    #[cfg(test)]
    fn capture(
        &mut self,
        i: u32,
        target: &ID3D12Resource,
        source: &Texture,
        into: ReadbackId,
    ) -> Result<Readback, Failed> {
        let (footprint, total) = self.device.cx().footprint(&source.native, 0);
        let buffer = self
            .device
            .cx()
            .buffer(total, ffi::Memory::Readback)
            .map_err(|e| (i, "readback buffer", e))?;
        let moved = |before, after| Transition {
            resource: target,
            subresource: None,
            before,
            after,
        };
        self.enc
            .barriers(&[moved(states::COPY_DEST, states::COPY_SOURCE)]);
        self.enc.copy_texture(
            Place::Footprint(&buffer.raw, footprint),
            0,
            0,
            Place::Subresource(target, 0),
            None,
        );
        self.enc
            .barriers(&[moved(states::COPY_SOURCE, states::COPY_DEST)]);
        Ok(Readback {
            buffer: Rc::new(buffer),
            id: into,
            size: source.desc.size,
            format: source.desc.format,
            pitch: footprint.Footprint.RowPitch,
        })
    }

    /// Binds what changed since the last draw: every group after a pipeline change, and the
    /// vertex buffers with the bound pipeline's strides.
    fn apply(&mut self, bound: &mut Bound) {
        let pipeline = bound.pipeline.clone().expect("validated pipeline");
        if bound.groups_dirty {
            for (slot, group) in &bound.groups {
                let Some(&(views, samplers)) = pipeline.layout.tables.get(*slot as usize) else {
                    continue;
                };
                if let (Some(p), Some((start, _))) = (views, group.views) {
                    self.enc.table(p, self.device.cx().views.gpu(start));
                }
                if let (Some(p), Some((start, _))) = (samplers, group.samplers) {
                    self.enc.table(p, self.device.cx().samplers.gpu(start));
                }
            }
            bound.groups_dirty = false;
        }
        if bound.vertices_dirty {
            for (slot, view) in &bound.vertices {
                let Some(&stride) = pipeline.strides.get(*slot as usize) else {
                    continue;
                };
                let view = D3D12_VERTEX_BUFFER_VIEW {
                    StrideInBytes: stride,
                    ..*view
                };
                self.enc.vertex_buffers(*slot, &[view]);
            }
            bound.vertices_dirty = false;
        }
    }

    fn begin_pass(&mut self, desc: &PassDesc) -> Size {
        let mut colors = Vec::new();
        let mut size = None;
        for a in &desc.colors {
            let view = self.view(a.view.index);
            let handle = self
                .device
                .cx()
                .rtv
                .cpu(view.target.expect("attachment view"));
            if let ColorLoad::Clear(c) = &a.load {
                self.enc.clear_color(handle, c.map(|v| v.value()));
            }
            colors.push(handle);
            size.get_or_insert(view.desc.size);
        }
        let depth = desc.depth.as_ref().map(|a| {
            let view = self.view(a.view.index);
            let handle = self
                .device
                .cx()
                .dsv
                .cpu(view.target.expect("attachment view"));
            if let DepthLoad::Clear(d) = &a.load {
                self.enc.clear_depth(handle, d.value());
            }
            size.get_or_insert(view.desc.size);
            handle
        });
        self.enc.targets(&colors, depth);
        let size = size.expect("validated attachment");
        self.enc.viewport(D3D12_VIEWPORT {
            TopLeftX: 0.,
            TopLeftY: 0.,
            Width: size.width as f32,
            Height: size.height as f32,
            MinDepth: 0.,
            MaxDepth: 1.,
        });
        self.enc.scissor(RECT {
            left: 0,
            top: 0,
            right: size.width as i32,
            bottom: size.height as i32,
        });
        size
    }

    /// Resolves, then zeroes every attachment the pass discards: a discarded texture reads
    /// as zero, as on the reference.
    fn end_pass(&mut self, at: u32, desc: &PassDesc) {
        #[cfg(test)]
        self.enc.mark(format!("resolve {at}"));
        #[cfg(test)]
        let late = self.device.seed == crate::tests::Seed::LateResolveBarriers;
        #[cfg(not(test))]
        let late = false;
        if !late {
            self.flush(Point::Resolve(at));
        }
        for a in &desc.colors {
            let Some(resolve) = a.resolve else { continue };
            let (src, dst) = (self.view(a.view.index), self.view(resolve.index));
            let (from, to) = (self.texture(src.index), self.texture(dst.index));
            self.enc.resolve(
                &to.resource,
                &from.resource,
                convert::view_format(src.desc.format),
            );
        }
        if late {
            self.flush(Point::Resolve(at));
        }
        #[cfg(test)]
        self.enc.mark(format!("discard {at}"));
        self.flush(Point::Discard(at));
        for a in desc.colors.iter().filter(|a| a.store == Store::Discard) {
            let view = self.view(a.view.index);
            let handle = self
                .device
                .cx()
                .rtv
                .cpu(view.target.expect("attachment view"));
            self.enc.clear_color(handle, [0.; 4]);
        }
        if let Some(a) = desc.depth.as_ref().filter(|a| a.store == Store::Discard) {
            let view = self.view(a.view.index);
            let handle = self
                .device
                .cx()
                .dsv
                .cpu(view.target.expect("attachment view"));
            self.enc.clear_depth(handle, 0.);
        }
    }
}
