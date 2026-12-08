use crate::{
    blur::{BLUR_SAMPLES, blur_samples},
    destination::SCRATCH,
    resources::{
        ADD_COLOUR, BLENDS, DIMINISH, MIB, PIPELINES, Resources, SCRATCH_GROUP, SCRATCH_TEXTURE,
        append,
    },
    shaders::STRIDE,
    *,
};
use exact_gpu_device::{
    self as d, Command, Device, Frame, Handle, Reply, ReplyBody, ShaderKey, SubmissionId, Texture,
    TextureView,
};
use std::collections::VecDeque;
pub const PAINTER_MEMORY_CAP_BYTES: u64 = 12 * 1024 * 1024;
/// What one submission's uploads, at most 1 MiB, can make an executor hold
/// until that submission completes: on the reference executor a belt run of
/// 2 MiB for its buffer writes and wgpu's own staging for its coverage write,
/// at most 1 MiB; on Metal one belt chunk of the 1 MiB it requests.
pub const SUBMISSION_STAGING_BYTES: u64 = 3 * 1024 * 1024;
const ATLAS_DIM: u32 = 2048;
const SOLID: u32 = u32::MAX;
/// Per-pixel premultiplied colour for a shaded draw, sampled at the pixel's
/// integer coordinates.
pub trait Shade: std::fmt::Debug + Send + Sync {
    fn sample(&self, x: u32, y: u32) -> [f32; 4];
}
/// A draw's premultiplied colour: one for every pixel, or one sampled per
/// covered pixel, which costs one instance a pixel.
#[derive(Clone, Debug)]
pub enum Ink {
    Solid([f32; 4]),
    Shaded(std::sync::Arc<dyn Shade>),
    /// A premultiplied 8-bit colour and its alpha byte, drawn `source-over`
    /// as an 8-bit store blends it, `s + ⌊d × (256 − a) / 256⌋` in each
    /// channel: one draw scales the destination by `1 − a / 256` and lowers
    /// it by just under half a step, so it rounds to the floor; a second
    /// adds the colour. Any other operator draws it as [`Ink::Solid`].
    Floored([u8; 4]),
}
impl Ink {
    fn solid(color: Color, alpha: f32) -> Self {
        let a = color.a as f32 / 255. * alpha.clamp(0., 1.);
        Self::Solid([
            color.r as f32 / 255. * a,
            color.g as f32 / 255. * a,
            color.b as f32 / 255. * a,
            a,
        ])
    }
    fn sample(&self, x: u32, y: u32) -> [f32; 4] {
        match self {
            Self::Solid(color) => *color,
            Self::Shaded(shade) => shade.sample(x, y),
            Self::Floored(c) => c.map(|v| f32::from(v) / 255.),
        }
    }
    fn transparent(&self) -> bool {
        match self {
            Self::Solid(c) => c[3] <= 0.,
            Self::Floored(c) => c[3] == 0,
            Self::Shaded(_) => false,
        }
    }
}
pub(crate) struct Batch {
    pub spans: std::vec::IntoIter<RowSpan>,
    pub leading: u32,
    pub ink: Ink,
    pub pipeline: u32,
    pub scissor: d::Rect,
    /// The blend constant the pipeline reads, if it reads one.
    pub constant: Option<[f32; 4]>,
    /// The canvas regions copied into the scratch before the batch draws.
    pub copies: Vec<d::Rect>,
    /// The instance and atlas bytes this batch and the rest of its group
    /// need in one submission, which it starts only where they fit.
    pub group: Option<(u32, u32)>,
}
/// Whether `instances` instance bytes and `atlas` coverage bytes fit one
/// submission's staging and atlas half after what it holds.
pub(crate) fn fits(instances: u32, atlas: u32) -> bool {
    instances + STRIDE <= MIB / 2 && atlas <= atlas_capacity(instances + STRIDE)
}
/// The coverage bytes a submission's staging holds beside `used` instance bytes.
fn atlas_capacity(used: u32) -> u32 {
    let dim = ATLAS_DIM;
    ((MIB - (used + 16).next_multiple_of(16384)) / dim.max(256) * dim.max(256)).min(dim * dim / 2)
}
/// `spans` split into the runs of full coverage, which carry no bytes, and
/// the runs of fractional coverage.
fn by_coverage(spans: Vec<RowSpan>) -> (Vec<RowSpan>, Vec<RowSpan>) {
    let (mut full, mut part) = (vec![], vec![]);
    for s in spans {
        if s.bytes.is_empty() {
            full.push(s);
            continue;
        }
        let mut i = 0;
        while i < s.bytes.len() {
            let whole = s.bytes[i] == 255;
            let j = (i..s.bytes.len())
                .find(|&j| (s.bytes[j] == 255) != whole)
                .unwrap_or(s.bytes.len());
            let piece = RowSpan {
                x: s.x + i as u32,
                y: s.y,
                width: (j - i) as u32,
                bytes: match whole {
                    true => vec![],
                    false => s.bytes[i..j].to_vec(),
                },
            };
            match whole {
                true => full.push(piece),
                false => part.push(piece),
            }
            i = j;
        }
    }
    (full, part)
}
/// Prepared CPU spans for one canvas update. Keep its surface private until completion.
pub struct Replay {
    batches: VecDeque<Batch>,
    canvas: Handle<Texture>,
    view: Handle<TextureView>,
    /// Whether a batch reads the destination through the scratch.
    reads: bool,
    /// What the list's destination reads cost, which its tests read.
    #[cfg(test)]
    pub(crate) copies: crate::destination::Budget,
    size: d::Size,
    last: Option<SubmissionId>,
    /// Why the list cannot be drawn, found before any of it was rasterised
    /// past the refused command; the first step returns it.
    refused: Option<String>,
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
        let (mut blur_left, mut refused) = (BLUR_SAMPLES, None);
        let mut plan = crate::destination::Copies::default();
        for cmd in &list.0 {
            let (shape, ink, op) = match cmd {
                PainterCommand::Save => {
                    clips.save();
                    continue;
                }
                PainterCommand::Restore => {
                    clips.restore();
                    continue;
                }
                PainterCommand::Draw {
                    path,
                    rule,
                    ink,
                    op,
                } => (
                    rasterize(path, *rule, Transform::identity(), width, height),
                    ink.clone(),
                    *op,
                ),
                PainterCommand::Clip {
                    path,
                    rule,
                    transform,
                } => {
                    clips.clip(path, *rule, *transform);
                    continue;
                }
                PainterCommand::Blurred {
                    path,
                    rule,
                    ink,
                    sigma,
                } => {
                    match blur_samples(path, *sigma, width, height) {
                        Some(n) if n <= blur_left => blur_left -= n,
                        _ => {
                            refused = Some(format!(
                                "a list's shadow blurs exceed the painter's {BLUR_SAMPLES} samples; \
                                 draw smaller blurs"
                            ));
                            break;
                        }
                    }
                    let blurred = crate::blur::blur(path, *rule, *sigma, width, height);
                    (blurred, ink.clone(), CompositeOp::SourceOver)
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
                        Ink::solid(*color, *alpha),
                        *op,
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
                        Ink::solid(*color, *alpha),
                        *op,
                    )
                }
            };
            let scissor = match &clips.current {
                ClipState::ScissorRect(r) => r.clone(),
                _ => d::Rect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
            };
            let fractional = matches!(clips.current, ClipState::Mask(_));
            if (op.reads_destination() && !ink.transparent())
                || (op.unbounded() && op != CompositeOp::Copy && fractional)
            {
                let shape = clips.apply(shape).spans;
                let extent = op.unbounded().then(|| clips.extent().spans);
                let planned = crate::destination::batches(
                    op,
                    shape,
                    extent,
                    ink,
                    scissor,
                    &mut plan,
                    &mut batches,
                );
                if let Err(refusal) = planned {
                    refused = Some(refusal);
                    break;
                }
                continue;
            }
            // A draw that does not read the destination may change what a
            // later one reads, so it closes the open group of copies.
            plan.close();
            let mut push_with = |m: SparseStripMask, ink, pipeline, constant| {
                if !m.spans.is_empty() {
                    batches.push_back(Batch {
                        scissor: scissor.clone(),
                        spans: m.spans.into_iter(),
                        leading: 0,
                        ink,
                        pipeline,
                        constant,
                        copies: vec![],
                        group: None,
                    })
                }
            };
            let mut push = |m, ink, pipeline| push_with(m, ink, pipeline, None);
            let erase = CompositeOp::DestinationOut as u32;
            if op == CompositeOp::Copy {
                push(clips.extent(), Ink::Solid([1.; 4]), erase);
            }
            let shape = clips.apply(shape);
            if op.unbounded() && op != CompositeOp::Copy {
                // Where the clip admits and the shape does not, the source is
                // transparent, so the destination is erased by the clip.
                push(outside(&clips.extent(), &shape), Ink::Solid([1.; 4]), erase);
            }
            match ink {
                Ink::Floored(c) if op == CompositeOp::SourceOver && c[3] < 255 => {
                    if c[3] > 0 {
                        let k = f32::from(c[3]) / 256.;
                        // Just under half a step, so the store rounds to the floor.
                        let e = (0.5 - 1. / 512.) / 255.;
                        let added = Ink::Solid(c.map(|v| f32::from(v) / 255.));
                        let lower = Some([0., 0., 0., e / k]);
                        // Where coverage is fractional the browser scales
                        // the source by it before the floored blend, which
                        // keeps an opaque destination opaque; one draw of
                        // the colour over the destination does too, within
                        // a step.
                        let (full, part) = by_coverage(shape.spans);
                        let mask = |spans| SparseStripMask {
                            spans,
                            stats: Default::default(),
                        };
                        push_with(
                            mask(part),
                            added.clone(),
                            CompositeOp::SourceOver as u32,
                            None,
                        );
                        push_with(
                            mask(full.clone()),
                            Ink::Solid([e, e, e, k]),
                            DIMINISH,
                            lower,
                        );
                        push_with(mask(full), added, ADD_COLOUR, None);
                    }
                }
                _ if op.reads_destination() => {}
                _ if op.unbounded() || !ink.transparent() => push(shape, ink, op as u32),
                _ => {}
            }
        }
        // A list reads the destination only if a batch it emits does.
        let reads = batches.iter().any(|b| b.pipeline >= BLENDS.len() as u32);
        Self {
            batches,
            canvas,
            view,
            reads,
            #[cfg(test)]
            copies: plan.spent,
            size: d::Size { width, height },
            last: None,
            refused,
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
/// at `first_handle` (32 fresh indices per trim cycle) and its submission ID range.
pub struct Painter {
    key: ShaderKey,
    base: u32,
    next: u64,
    resources: Option<Resources>,
    /// The pipelines `resources` has made, a bit for each.
    pipelines: u32,
    /// The module with the destination-reading entries, if the host has it.
    destination: Option<ShaderKey>,
    /// Whether `resources` holds the destination scratch.
    scratch: bool,
    /// The pipelines and scratch a submission in flight makes, undone if
    /// it is refused.
    making: Vec<(SubmissionId, u32, bool)>,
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
            pipelines: 0,
            destination: None,
            scratch: false,
            making: vec![],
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
    /// Draw the operators that read the destination with `key`, the baked
    /// `DESTINATION_WGSL` the host registered; without it a list that reads
    /// the destination is refused by name before anything is submitted.
    pub fn with_destination(mut self, key: ShaderKey) -> Self {
        self.destination = Some(key);
        self
    }
    pub fn charged_bytes(&self) -> u64 {
        if self.resources.is_none() {
            return 0;
        }
        // The atlas, the instance buffer, a MiB for uniform and completion storage, the 256 KiB
        // destination scratch, alignment and backing-page rounding, and the staging of its two
        // submissions whole: an executor's belt keeps it idle between the painter's frames.
        u64::from(ATLAS_DIM).pow(2) + u64::from(MIB) * 2 + 2 * SUBMISSION_STAGING_BYTES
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
                self.making.clear();
                self.creating = None;
                self.retiring = None;
                self.fatal = true;
                self.fault = Some("device lost; rebuild the painter".into())
            }
            if let Some(k) = self.making.iter().position(|m| m.0 == reply.submission) {
                match reply.body {
                    ReplyBody::Refused(_) => {
                        let (_, pipelines, scratch) = self.making.remove(k);
                        self.pipelines &= !pipelines;
                        self.scratch &= !scratch;
                    }
                    ReplyBody::Committed => {
                        self.making.remove(k);
                    }
                    _ => {}
                }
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
                    self.base = self.base.saturating_add(PIPELINES)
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
        if let Some(refusal) = &replay.refused {
            return Err(refusal.clone());
        }
        if replay.reads && self.destination.is_none() {
            return Err(
                "a list reads the destination and the painter has no destination \
                 shader; fix: register DESTINATION_WGSL and make the painter with_destination"
                    .into(),
            );
        }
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
        if self.resources.is_none() && self.base > u32::MAX - PIPELINES {
            return Err("painter handle range exhausted".into());
        }
        let id = self.id();
        let r = if let Some(r) = self.resources {
            r
        } else {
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
        if self.creating == Some(id) {
            self.pipelines = 0;
            self.scratch = false;
        }
        let (pipelines, scratch) = (self.pipelines, self.scratch);
        if let Some(key) = self.destination
            && replay.reads
            && !self.scratch
        {
            r.create_scratch(&mut frame, key);
            self.scratch = true;
        }
        encode(
            &mut frame,
            r,
            ATLAS_DIM,
            slot as u32,
            replay,
            &mut self.pipelines,
            self.scratch,
        );
        if self.pipelines != pipelines || self.scratch != scratch {
            self.making
                .push((id, self.pipelines & !pipelines, self.scratch && !scratch));
        }
        // A one-texel readback carries GPU completion. Committed only acknowledges submission.
        frame.commands.push(Command::ReadTexture {
            texture: r.h(1),
            into: id.0,
        });
        device.submit(id, &frame);
        replay.last = Some(id);
        Ok(Progress::Submitted)
    }
    /// Replay `list` whole, waiting on this thread for its completion. A
    /// browser's device completes work only after the caller returns to its
    /// event loop, so on the web a caller drives [`Painter::step`] once a turn.
    #[cfg(not(target_arch = "wasm32"))]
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
            self.trimming = false;
            return Ok(Progress::Complete);
        };
        self.trimming = true;
        if self.slots.iter().any(Option::is_some) || self.retiring.is_some() {
            return Ok(Progress::Pending);
        }
        let id = self.id();
        self.retiring = Some(id);
        d.submit(id, &r.destroy(self.pipelines, self.scratch));
        Ok(Progress::Submitted)
    }
    /// Trim, waiting on this thread; on the web drive [`Painter::trim_step`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn trim(&mut self, d: &mut impl Device) -> Result<(), String> {
        while self.trim_step(d)? != Progress::Complete {
            std::thread::yield_now()
        }
        Ok(())
    }
}
/// A submission's work in order: a copy into the scratch, or a draw of `n`
/// instances with its pipeline, scissor and blend constant.
enum Step {
    Copy(d::Rect),
    Draw(u32, d::Rect, Option<[f32; 4]>, u32),
}
fn encode(
    f: &mut Frame,
    r: Resources,
    dim: u32,
    slot: u32,
    replay: &mut Replay,
    pipelines: &mut u32,
    scratch: bool,
) {
    let mut atlas = Vec::new();
    let mut instances = Vec::new();
    let mut steps = Vec::<Step>::new();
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
        let capacity = atlas_capacity(used);
        let free = capacity.saturating_sub(atlas.len() as u32);
        if atlas.len() as u32 > capacity || (!s.bytes.is_empty() && free == 0) {
            break;
        }
        // A group starts where all of it fits, so its copies are made once
        // and every batch of it draws in this submission.
        if let Some((i, a)) = batch.group {
            if !steps.is_empty() && !fits(instances.len() as u32 + i, atlas.len() as u32 + a) {
                break;
            }
            batch.group = None;
            steps.extend(
                std::mem::take(&mut batch.copies)
                    .into_iter()
                    .map(Step::Copy),
            );
        }
        let left = s.width - batch.leading;
        // A shaded draw samples its colour once a pixel, one instance each.
        let width = match batch.ink {
            Ink::Shaded(_) => 1,
            _ if s.bytes.is_empty() => left,
            _ => left.min(free),
        };
        let x = s.x + batch.leading;
        let origin = if s.bytes.is_empty() {
            SOLID
        } else {
            let start = atlas_base + atlas.len() as u32;
            atlas.extend_from_slice(
                &s.bytes[batch.leading as usize..(batch.leading + width) as usize],
            );
            start
        };
        instances.extend(
            [x as f32, s.y as f32, width as f32, 1.]
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        instances.extend(origin.to_le_bytes());
        instances.extend(
            batch
                .ink
                .sample(x, s.y)
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        if let Some(Step::Draw(pipe, scissor, constant, n)) = steps.last_mut()
            && *pipe == batch.pipeline
            && *scissor == batch.scissor
            && *constant == batch.constant
        {
            *n += 1
        } else {
            steps.push(Step::Draw(
                batch.pipeline,
                batch.scissor.clone(),
                batch.constant,
                1,
            ))
        }
        if width == left {
            batch.spans.next();
            batch.leading = 0;
        } else {
            batch.leading += width;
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
    for step in &steps {
        if let Step::Draw(blend, ..) = step {
            let p = crate::resources::pipeline(*blend);
            if *pipelines & 1 << p == 0 {
                r.create_pipeline(f, p);
                *pipelines |= 1 << p;
            }
        }
    }
    let begin = |f: &mut Frame| {
        f.commands.push(Command::BeginRenderPass(d::PassDesc {
            colors: vec![d::ColorAttachment {
                view: replay.view,
                resolve: None,
                load: d::ColorLoad::Load,
                store: d::Store::Store,
            }],
            depth: None,
            reads: match scratch {
                true => vec![r.h(0), r.h(SCRATCH_TEXTURE)],
                false => vec![r.h(0)],
            },
            pass: 0,
        }));
        f.commands.push(Command::SetBindGroup(0, r.h(slot)));
    };
    let mut offset = instance_base;
    let (mut open, mut bound, mut constant) = (false, false, None);
    for step in steps {
        let (pipe, scissor, k, n) = match step {
            Step::Copy(region) => {
                if std::mem::take(&mut open) {
                    f.commands.push(Command::EndRenderPass);
                }
                f.commands.push(Command::CopyTexture {
                    source: replay.canvas,
                    x: region.x % SCRATCH,
                    y: region.y % SCRATCH,
                    region,
                    target: r.h(SCRATCH_TEXTURE),
                });
                continue;
            }
            Step::Draw(pipe, scissor, k, n) => (pipe, scissor, k, n),
        };
        if !open {
            begin(f);
            (open, bound, constant) = (true, false, None);
        }
        if pipe >= BLENDS.len() as u32 && !bound {
            f.commands
                .push(Command::SetBindGroup(1, r.h(SCRATCH_GROUP)));
            bound = true;
        }
        let size = n * STRIDE;
        if let Some([red, green, blue, alpha]) = k
            && constant != k
        {
            constant = k;
            f.commands.push(Command::SetBlendConstant(d::BlendConstant {
                red: d::Scalar::new(red),
                green: d::Scalar::new(green),
                blue: d::Scalar::new(blue),
                alpha: d::Scalar::new(alpha),
            }));
        }
        f.commands.extend([
            Command::SetPipeline(r.h(crate::resources::pipeline(pipe))),
            Command::SetScissor(scissor),
            Command::SetVertexBuffer(0, r.h(0), offset.into(), size.into()),
            Command::Draw(d::Span { start: 0, end: 6 }, d::Span { start: 0, end: n }),
        ]);
        offset += size;
    }
    if open {
        f.commands.push(Command::EndRenderPass)
    }
}

#[cfg(test)]
#[path = "gpu_tests.rs"]
mod tests;
