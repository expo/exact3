use crate::{
    resources::{MIB, Resources, append},
    shaders::STRIDE,
    *,
};
use exact_gpu_device::{
    self as d, Command, Device, Frame, Handle, Reply, ReplyBody, ShaderKey, SubmissionId, Texture,
    TextureView,
};
use std::collections::VecDeque;
pub const PAINTER_MEMORY_CAP_BYTES: u64 = 8 * 1024 * 1024;
const ATLAS_DIM: u32 = 2048;
const SOLID: u32 = u32::MAX;
struct Batch {
    spans: std::vec::IntoIter<RowSpan>,
    color: [f32; 4],
    pipeline: u32,
    scissor: d::Rect,
}
/// Prepared CPU spans for one canvas update. Keep its surface private until completion.
pub struct Replay {
    batches: VecDeque<Batch>,
    view: Handle<TextureView>,
    size: d::Size,
    last: Option<SubmissionId>,
}
impl Replay {
    pub fn new(
        canvas: Handle<Texture>,
        view: Handle<TextureView>,
        width: u32,
        height: u32,
        list: &PaintList,
    ) -> Self {
        assert_eq!(canvas.generation, view.generation);
        let mut batches = VecDeque::new();
        let mut clips = ClipStack::new(width, height);
        for cmd in &list.0 {
            let (shape, color, alpha, op) = match cmd {
                PainterCommand::Save => {
                    clips.save();
                    continue;
                }
                PainterCommand::Restore => {
                    clips.restore();
                    continue;
                }
                PainterCommand::Clip {
                    path,
                    rule,
                    transform,
                } => {
                    clips.clip(path, *rule, *transform);
                    continue;
                }
                PainterCommand::Fill {
                    path,
                    rule,
                    transform,
                    color,
                    alpha,
                    op,
                } => {
                    if path.verbs().is_empty() {
                        continue;
                    }
                    (
                        rasterize(path, *rule, *transform, width, height),
                        color,
                        alpha,
                        op,
                    )
                }
                PainterCommand::Stroke {
                    path,
                    style,
                    transform,
                    color,
                    alpha,
                    op,
                } => {
                    if path.verbs().is_empty() {
                        continue;
                    }
                    (
                        raster_contours(
                            &stroke::outline(path, *style, *transform),
                            FillRule::NonZero,
                            width,
                            height,
                        ),
                        color,
                        alpha,
                        op,
                    )
                }
            };
            let mut push = |m: SparseStripMask, color, pipeline| {
                if !m.spans.is_empty() {
                    batches.push_back(Batch {
                        scissor: match &clips.current {
                            ClipState::ScissorRect(r) => r.clone(),
                            _ => d::Rect {
                                x: 0,
                                y: 0,
                                width,
                                height,
                            },
                        },
                        spans: m.spans.into_iter(),
                        color,
                        pipeline,
                    })
                }
            };
            let pipeline = match op {
                CompositeOp::SourceOver => 0,
                CompositeOp::DestinationOut => 1,
                CompositeOp::Copy => {
                    push(clips.extent(), [1.; 4], 1);
                    2
                }
            };
            let a = color.a as f32 / 255. * alpha.clamp(0., 1.);
            if a > 0. {
                push(
                    clips.apply(shape),
                    [
                        color.r as f32 / 255. * a,
                        color.g as f32 / 255. * a,
                        color.b as f32 / 255. * a,
                        a,
                    ],
                    pipeline,
                )
            }
        }
        Self {
            batches,
            view,
            size: d::Size { width, height },
            last: None,
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Progress {
    Submitted,
    Pending,
    Complete,
}
/// Share one painter across the session's canvases. Reserve its handle indices starting
/// at `first_handle` (three fresh indices per trim cycle) and its submission ID range.
pub struct Painter {
    key: ShaderKey,
    base: u32,
    next: u64,
    resources: Option<Resources>,
    slots: [Option<SubmissionId>; 2],
    peak: u64,
    other: Vec<Reply>,
    trimming: bool,
    creating: Option<SubmissionId>,
    retiring: Option<SubmissionId>,
    fatal: bool,
    fault: Option<String>,
}
impl Painter {
    pub fn new(key: ShaderKey, first_handle: u32, first_submission: SubmissionId) -> Self {
        Self {
            key,
            base: first_handle,
            next: first_submission.0,
            resources: None,
            slots: [None; 2],
            peak: 0,
            other: vec![],
            trimming: false,
            creating: None,
            retiring: None,
            fatal: false,
            fault: None,
        }
    }
    pub fn charged_bytes(&self) -> u64 {
        if self.resources.is_none() {
            return 0;
        }
        // Reserve a MiB for uniform and completion storage, alignment and backing-page rounding.
        u64::from(ATLAS_DIM).pow(2)
            + u64::from(MIB) * (2 + self.slots.iter().flatten().count() as u64)
    }
    pub fn peak_charged_bytes(&self) -> u64 {
        self.peak
    }
    pub fn take_other_replies(&mut self) -> Vec<Reply> {
        std::mem::take(&mut self.other)
    }
    fn id(&mut self) -> SubmissionId {
        let id = self.next;
        self.next = id.checked_add(1).expect("submission ID exhausted");
        SubmissionId(id)
    }
    fn poll(&mut self, d: &mut impl Device) -> Result<(), String> {
        for reply in d.poll() {
            if matches!(reply.body, ReplyBody::DeviceLost { .. }) {
                self.resources = None;
                self.slots = [None; 2];
                self.creating = None;
                self.retiring = None;
                self.fatal = true;
                self.fault = Some("device lost; rebuild the painter".into())
            }
            let slot = self
                .slots
                .iter()
                .position(|id| *id == Some(reply.submission));
            let retiring = self.retiring == Some(reply.submission);
            if slot.is_none() && !retiring && self.creating != Some(reply.submission) {
                self.other.push(reply);
                continue;
            }
            match reply.body {
                ReplyBody::Readback { id, .. } if id == reply.submission.0 => {
                    if let Some(i) = slot {
                        self.slots[i] = None
                    }
                }
                ReplyBody::Refused(e) => {
                    if let Some(i) = slot {
                        self.slots[i] = None
                    }
                    if self.creating == Some(reply.submission) {
                        self.resources = None;
                        self.creating = None
                    }
                    if retiring {
                        self.fatal = true;
                        self.retiring = None
                    }
                    self.fault = Some(e.reason)
                }
                ReplyBody::Committed if self.creating == Some(reply.submission) => {
                    self.creating = None
                }
                ReplyBody::Fault { reason, .. } => {
                    self.fatal = true;
                    self.fault = Some(reason)
                }
                ReplyBody::Committed if retiring => {
                    self.retiring = None;
                    self.trimming = false;
                    self.resources = None;
                    self.base = self.base.saturating_add(3)
                }
                _ => {}
            }
        }
        self.fault.clone().map_or(Ok(()), Err)
    }
    pub fn step(
        &mut self,
        device: &mut impl Device,
        replay: &mut Replay,
    ) -> Result<Progress, String> {
        self.poll(device)?;
        if self.trimming || self.creating.is_some() {
            return Ok(Progress::Pending);
        }
        if replay.batches.is_empty() {
            return Ok(
                if replay.last.is_some() && self.slots.contains(&replay.last) {
                    Progress::Pending
                } else {
                    Progress::Complete
                },
            );
        }
        if replay.view.generation != device.generation() {
            return Err("stale canvas generation".into());
        }
        let Some(slot) = self.slots.iter().position(Option::is_none) else {
            return Ok(Progress::Pending);
        };
        let mut frame = Frame {
            bytes: vec![],
            commands: vec![],
        };
        let id = self.id();
        let r = if let Some(r) = self.resources {
            r
        } else {
            if self.base > u32::MAX - 2 {
                return Err("painter handle range exhausted".into());
            }
            let r = Resources {
                base: self.base,
                generation: device.generation(),
            };
            r.setup(&mut frame, self.key, ATLAS_DIM);
            self.creating = Some(id);
            self.resources = Some(r);
            r
        };
        self.slots[slot] = Some(id);
        self.peak = self.peak.max(self.charged_bytes());
        assert!(self.peak <= PAINTER_MEMORY_CAP_BYTES);
        encode(&mut frame, r, ATLAS_DIM, slot as u32, replay);
        // A one-texel readback carries GPU completion. Committed only acknowledges submission.
        frame.commands.push(Command::ReadTexture {
            texture: r.h(1),
            into: id.0,
        });
        device.submit(id, &frame);
        replay.last = Some(id);
        Ok(Progress::Submitted)
    }
    pub fn replay(
        &mut self,
        d: &mut impl Device,
        canvas: Handle<Texture>,
        view: Handle<TextureView>,
        width: u32,
        height: u32,
        list: &PaintList,
    ) -> Result<(), String> {
        let mut replay = Replay::new(canvas, view, width, height, list);
        while self.step(d, &mut replay)? != Progress::Complete {
            std::thread::yield_now()
        }
        Ok(())
    }
    /// After a refusal, discard the affected replay and trim before submitting a fresh list.
    pub fn trim_step(&mut self, d: &mut impl Device) -> Result<Progress, String> {
        let result = self.poll(d);
        if self.fatal {
            result?;
        }
        let Some(r) = self.resources else {
            self.fault = None;
            return Ok(Progress::Complete);
        };
        self.trimming = true;
        if self.slots.iter().any(Option::is_some) || self.retiring.is_some() {
            return Ok(Progress::Pending);
        }
        let id = self.id();
        self.retiring = Some(id);
        d.submit(id, &r.destroy());
        Ok(Progress::Submitted)
    }
    pub fn trim(&mut self, d: &mut impl Device) -> Result<(), String> {
        while self.trim_step(d)? != Progress::Complete {
            std::thread::yield_now()
        }
        Ok(())
    }
}
fn encode(f: &mut Frame, r: Resources, dim: u32, slot: u32, replay: &mut Replay) {
    let mut atlas = Vec::new();
    let mut instances = Vec::new();
    let mut draws = Vec::<(u32, d::Rect, u32)>::new();
    let atlas_base = slot * dim * dim / 2;
    let instance_base = slot * MIB / 2;
    // Pack masked bytes consecutively across atlas rows. Reserve the padded final row.
    while let Some(batch) = replay.batches.front_mut() {
        let Some(s) = batch.spans.as_slice().first() else {
            replay.batches.pop_front();
            continue;
        };
        let used = instances.len() as u32 + STRIDE;
        if used > MIB / 2 {
            break;
        }
        let capacity = (MIB - (used + 16).next_multiple_of(16384)) / dim.max(256) * dim.max(256);
        let free = capacity
            .min(dim * dim / 2)
            .saturating_sub(atlas.len() as u32);
        if atlas.len() as u32 > capacity || (!s.bytes.is_empty() && free == 0) {
            break;
        }
        let span = batch.spans.as_mut_slice().first_mut().unwrap();
        let width = if span.bytes.is_empty() {
            span.width
        } else {
            span.width.min(free)
        };
        let origin = if span.bytes.is_empty() {
            SOLID
        } else {
            let start = atlas_base + atlas.len() as u32;
            atlas.extend_from_slice(&span.bytes[..width as usize]);
            start
        };
        instances.extend(
            [span.x as f32, span.y as f32, width as f32, 1.]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        instances.extend(origin.to_le_bytes());
        instances.extend(batch.color.into_iter().flat_map(f32::to_le_bytes));
        if let Some((pipe, scissor, n)) = draws.last_mut()
            && *pipe == batch.pipeline
            && *scissor == batch.scissor
        {
            *n += 1
        } else {
            draws.push((batch.pipeline, batch.scissor.clone(), 1))
        }
        if width == span.width {
            batch.spans.next();
        } else {
            span.x += width;
            span.width -= width;
            span.bytes.drain(..width as usize);
            break;
        }
    }
    let rows = atlas.len() as u32 / dim;
    let (body, tail) = atlas.split_at((rows * dim) as usize);
    for (data, y, width, height) in [
        (body, atlas_base / dim, dim, rows),
        (tail, atlas_base / dim + rows, tail.len() as u32, 1),
    ] {
        if !data.is_empty() {
            let bytes = append(f, data);
            f.commands.push(Command::WriteTexture(
                r.h(0),
                d::Rect {
                    x: 0,
                    y,
                    width,
                    height,
                },
                bytes,
                width,
                0,
            ));
        }
    }
    let bytes = append(f, &instances);
    f.commands.push(Command::WriteBuffer {
        buffer: r.h(0),
        offset: u64::from(instance_base),
        bytes,
    });
    let mut viewport = vec![];
    viewport.extend(
        [replay.size.width as f32, replay.size.height as f32, 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    let bytes = append(f, &viewport);
    f.commands.push(Command::WriteBuffer {
        buffer: r.h(1),
        offset: u64::from(slot) * 256,
        bytes,
    });
    f.commands.push(Command::BeginRenderPass(d::PassDesc {
        colors: vec![d::ColorAttachment {
            view: replay.view,
            resolve: None,
            load: d::ColorLoad::Load,
            store: d::Store::Store,
        }],
        depth: None,
        reads: vec![r.h(0)],
        pass: 0,
    }));
    f.commands.push(Command::SetBindGroup(0, r.h(slot)));
    let mut offset = instance_base;
    for (pipe, scissor, n) in draws {
        let size = n * STRIDE;
        f.commands.extend([
            Command::SetPipeline(r.h(pipe)),
            Command::SetScissor(scissor),
            Command::SetVertexBuffer(0, r.h(0), offset.into(), size.into()),
            Command::Draw(d::Span { start: 0, end: 6 }, d::Span { start: 0, end: n }),
        ]);
        offset += size;
    }
    f.commands.push(Command::EndRenderPass)
}
