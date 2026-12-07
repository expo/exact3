//! Frames: one view's schedule of passes as device commands, the look report of
//! the same view with no device, and what is kept of the last frame drawn.

use crate::gpu::{self, Gpu, TargetKey};
use crate::mirror::Mirror;
use crate::poses::{Scope, ScopeKey, ViewKey};
use crate::producer::{CheckedBatch, Pass, Reported, Role, Sampled, Seen};
use crate::renderer::{RenderFault, Renderer, Seat};
use crate::view::ViewMath;
use exact_game_core::{Camera, Sim, Tick, View, ViewId};
use exact_gpu_device::{
    Binding, BindingResource, Buffer, ByteRange, ColorAttachment, ColorLoad, Command,
    DepthAttachment, DepthLoad, Format, Frame, Handle, Kind, PassDesc, PresentTarget, SampleCount,
    Scalar, Store as Keep, Texture,
};

/// A frame being written.
#[derive(Default)]
pub(crate) struct Writer {
    pub commands: Vec<Command>,
    pub bytes: Vec<u8>,
    /// Bytes written to buffers and textures.
    pub written: u64,
}

impl Writer {
    #[inline(never)]
    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub(crate) fn arena(&mut self, data: &[u8]) -> ByteRange {
        let offset = u32::try_from(self.bytes.len()).expect("a frame's bytes fit 4 GiB");
        self.bytes.extend_from_slice(data);
        let length = data.len() as u32;
        ByteRange { offset, length }
    }

    /// Writes bytes into a buffer at a byte offset.
    #[inline]
    pub fn write(&mut self, buffer: Handle<Buffer>, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let bytes = self.arena(data);
        self.written += data.len() as u64;
        self.commands.push(Command::WriteBuffer {
            buffer,
            offset,
            bytes,
        });
    }

    /// Writes the runs of a mirror that were marked, where the mirror's first
    /// element is the buffer's element `base`.
    pub(crate) fn upload(&mut self, buffer: Handle<Buffer>, base: u32, mirror: &mut Mirror) {
        let stride = mirror.stride() as u64;
        for (start, end) in mirror.take() {
            let offset = (base + start) as u64 * stride;
            self.write(buffer, offset, mirror.bytes(start, end));
        }
    }

    pub(crate) fn destroy<K>(&mut self, kind: Kind, handle: Handle<K>) {
        let handle = Handle::new(handle.index, handle.generation);
        self.push(Command::Destroy(kind, handle));
    }
}

pub(crate) fn whole(binding: u32, buffer: Handle<Buffer>, bytes: u64) -> Binding {
    Binding {
        binding,
        resource: BindingResource::Buffer(buffer, 0, bytes),
    }
}

pub(crate) fn extent([width, height]: [u32; 2]) -> exact_gpu_device::Size {
    exact_gpu_device::Size { width, height }
}

impl Gpu {
    /// What a target is known by, and its texture.
    pub fn key(target: &PresentTarget) -> (TargetKey, Handle<Texture>) {
        match target {
            PresentTarget::Surface { surface, texture } => {
                (TargetKey::Surface(surface.0), *texture)
            }
            PresentTarget::SharedTexture(texture) => (TargetKey::Texture(texture.index), *texture),
            PresentTarget::CompletedImage(image) => {
                (TargetKey::Texture(image.texture.index), image.texture)
            }
        }
    }
}

/// The camera a pass is drawn from.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PassCamera {
    /// The view's, between its last two ticks at the frame's phase.
    View,
    /// A matrix the schedule gives: world to clip space, column by column, with
    /// depth reversed ([`ViewMath::matrix`] of a camera is one).
    Matrix([f32; 16]),
}

impl PassCamera {
    pub(crate) fn resolve<'a>(&'a self, view: &'a [f32; 16]) -> &'a [f32; 16] {
        match self {
            Self::View => view,
            Self::Matrix(matrix) => matrix,
        }
    }
}

/// What a pass draws into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PassTarget {
    /// The view's target, and the depth texture of its size.
    View,
    /// A depth texture the schedule names, of a size in pixels. The renderer
    /// makes it; a later pass may read it.
    Depth(&'static str, [u32; 2]),
    /// A colour texture the schedule names, in the renderer's encoded target
    /// format and a size in pixels, with its own depth texture. A later pass
    /// may read the colour.
    Color(&'static str, [u32; 2]),
    /// A colour texture of [`crate::LINEAR_FORMAT`], otherwise as `Color`: it
    /// carries linear light from one pass to the next, drawn by pipelines made
    /// with [`crate::Pipeline::linear`].
    Linear(&'static str, [u32; 2]),
}

impl PassTarget {
    pub(crate) fn extent(self, pixels: [u32; 2]) -> [u32; 2] {
        match self {
            Self::View => pixels,
            Self::Depth(_, size) | Self::Color(_, size) | Self::Linear(_, size) => size,
        }
    }

    pub(crate) fn color_format(self, encoded: Format) -> Format {
        match self {
            Self::Linear(..) => crate::LINEAR_FORMAT,
            _ => encoded,
        }
    }
}

/// The ordinary tag is one. Higher tags select registered pipelines, leaving the
/// effect ordinal intact, including the automatic effect at the end of a chain.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub(crate) struct PostDraw {
    pipeline: std::num::NonZeroU32,
    ordinal: u32,
}

/// One pass of a schedule. It is made by [`ScheduledPass::color`] or
/// [`ScheduledPass::depth_only`] and their methods, so it can gain a field:
///
/// ```compile_fail,E0639
/// use exact_game_render_core::*;
///
/// let pass = ScheduledPass { clear_depth: false, ..ScheduledPass::color() };
/// ```
///
/// ```no_run
/// use exact_game_render_core::*;
///
/// let pass = ScheduledPass::color().clear(None, false).reads(&["shade"]);
/// assert_eq!((pass.name, pass.clear_depth, pass.reads), ("color", false, &["shade"][..]));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ScheduledPass {
    /// What producers know the pass by: one that named its passes
    /// ([`crate::Registrar::passes`]) is drawn in those of the names it gave.
    pub name: &'static str,
    pub role: Role,
    pub camera: PassCamera,
    pub target: PassTarget,
    /// The colour the pass clears its target to before it draws; `None` keeps
    /// what is there.
    pub clear_color: Option<[f32; 4]>,
    /// Whether the pass clears depth before it draws, or keeps what the pass
    /// before it into the same target wrote. Depth does not outlive a frame: the
    /// first pass of a frame into a target draws over a cleared depth either way.
    /// The clear depth is fixed at zero. Scheduled passes have no stencil attachment.
    pub clear_depth: bool,
    pub(crate) color_only: bool,
    /// The textures of earlier passes it samples, by name: at most
    /// [`crate::MAX_READS`]. Its uniforms carry the matrix each was drawn through,
    /// in this order.
    pub reads: &'static [&'static str],
    pub(crate) post: Option<PostDraw>,
    /// An earlier target whose depth this pass loads and preserves.
    pub depth_from: Option<PassTarget>,
    /// Draws encoded producers after the chain, excluding producers whose
    /// linear variant already drew the scene.
    pub encoded_only: bool,
}

impl ScheduledPass {
    /// A colour pass named `color`, from the view's camera into the view's
    /// target, over black and a cleared depth buffer.
    pub const fn color() -> ScheduledPass {
        ScheduledPass {
            name: "color",
            role: Role::Color,
            camera: PassCamera::View,
            target: PassTarget::View,
            clear_color: Some([0.0, 0.0, 0.0, 1.0]),
            clear_depth: true,
            color_only: false,
            reads: &[],
            post: None,
            depth_from: None,
            encoded_only: false,
        }
    }

    /// A pass named `depth` that writes depth alone, from the view's camera into
    /// the view's depth buffer, cleared.
    pub const fn depth_only() -> ScheduledPass {
        ScheduledPass {
            name: "depth",
            role: Role::DepthOnly,
            clear_color: None,
            ..ScheduledPass::color()
        }
    }

    /// Gives the pass the name producers register for participation.
    pub const fn named(mut self, name: &'static str) -> ScheduledPass {
        self.name = name;
        self
    }

    pub const fn camera(mut self, matrix: [f32; 16]) -> ScheduledPass {
        self.camera = PassCamera::Matrix(matrix);
        self
    }

    pub const fn target(mut self, target: PassTarget) -> ScheduledPass {
        self.target = target;
        self
    }

    /// Draws into a named colour target without allocating or binding depth.
    pub const fn color_only(mut self) -> Self {
        self.color_only = true;
        self
    }

    /// Uses the depth attachment of an earlier target of the same size.
    pub const fn depth_from(mut self, target: PassTarget) -> Self {
        self.depth_from = Some(target);
        self.clear_depth = false;
        self
    }

    /// Draws the encoded producers left after the linear scene and its effects.
    pub const fn encoded_only(mut self) -> Self {
        self.encoded_only = true;
        self
    }

    pub const fn clear(mut self, color: Option<[f32; 4]>, depth: bool) -> ScheduledPass {
        (self.clear_color, self.clear_depth) = (color, depth);
        self
    }

    pub const fn reads(mut self, reads: &'static [&'static str]) -> ScheduledPass {
        self.reads = reads;
        self
    }

    /// Selects the registered pipeline of a step of this effect.
    pub const fn step(mut self, pipeline: crate::PipelineId) -> Self {
        let draw = self
            .post
            .as_mut()
            .expect("select an effect before its step");
        let tag = pipeline
            .0
            .checked_add(2)
            .expect("a step pipeline fits its tag");
        draw.pipeline = std::num::NonZeroU32::new(tag).unwrap();
        self
    }

    /// The effect declaration this pass draws.
    pub fn effect_ordinal(&self) -> Option<u32> {
        self.post.map(|draw| draw.ordinal)
    }

    /// Makes this the full-screen pass for one effect declaration ordinal.
    #[doc(hidden)]
    pub const fn effect(mut self, ordinal: u32) -> ScheduledPass {
        self.post = Some(PostDraw {
            ordinal,
            pipeline: std::num::NonZeroU32::MIN,
        });
        self
    }
}

impl Pass<'_> {
    /// The pipeline selected by a multi-pass effect's cached schedule.
    pub fn step(&self) -> Option<crate::PipelineId> {
        self.pass
            .post?
            .pipeline
            .get()
            .checked_sub(2)
            .map(crate::PipelineId)
    }
}

/// The schedule [`Renderer::frame`] runs: one colour pass over a cleared, reversed
/// depth buffer.
pub const SCHEDULE: [ScheduledPass; 1] = [ScheduledPass::color()];

fn depth_ops(
    passes: &[ScheduledPass],
    n: usize,
    source: PassTarget,
    depth_source: impl Fn(usize, &ScheduledPass) -> PassTarget,
    seeded: bool,
) -> Option<(DepthLoad, Keep)> {
    let pass = &passes[n];
    if pass.color_only {
        return None;
    }
    let same_depth = |(at, other): (usize, &ScheduledPass)| {
        !other.color_only && depth_source(at, other) == source
    };
    let load =
        if pass.clear_depth || (!seeded && !passes.iter().enumerate().take(n).any(same_depth)) {
            DepthLoad::Clear(Scalar::new(0.0))
        } else {
            DepthLoad::Load
        };
    let next = passes
        .iter()
        .enumerate()
        .skip(n + 1)
        .find(|&(at, pass)| same_depth((at, pass)));
    let store = if seeded
        || matches!(source, PassTarget::Depth(..))
        || next.is_some_and(|(_, p)| !p.clear_depth)
    {
        Keep::Store
    } else {
        Keep::Discard
    };
    Some((load, store))
}

fn check_depth(passes: &[ScheduledPass], pixels: [u32; 2]) {
    for (at, pass) in passes.iter().enumerate() {
        let Some(source) = pass.depth_from else {
            continue;
        };
        let earlier = passes[..at]
            .iter()
            .rposition(|p| p.target == source && p.depth_from.is_none() && !p.color_only);
        let live = earlier.is_some_and(|first| {
            !passes[first + 1..at]
                .iter()
                .any(|p| p.depth_from == Some(source) && p.clear_depth)
        });
        if !live
            || pass.color_only
            || pass.clear_depth
            || source.extent(pixels) != pass.target.extent(pixels)
        {
            crate::refusal::shared_depth(pass.name);
        }
    }
}

pub(crate) struct PlainFrame {
    pub draw: fn(&mut Renderer, &Sim, &View, f32, PresentTarget) -> Frame,
    pub upload: fn(&mut Renderer, &mut Writer),
}

pub(crate) const PLAIN: PlainFrame = PlainFrame {
    draw: Renderer::draw_plain,
    upload: Renderer::prepare_upload::<false>,
};

/// The last frame drawn for a view.
pub(crate) struct Stamp {
    /// The renderer's epoch and the view's when it was drawn.
    epochs: (u64, u64),
    /// Whether a frame at a later phase would be the same picture.
    settled: bool,
    target: TargetKey,
}

/// What a view would draw, as numbers, with no GPU (LLP 1183.001 A13).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LookReport {
    /// The number of ticks run.
    pub tick: Tick,
    pub phase: f32,
    /// The view's size in pixels.
    pub pixels: [u32; 2],
    pixel_grid: Option<([u32; 2], [u32; 4])>,
    /// Each record the view draws, in the order drawn.
    pub seen: Vec<Seen>,
    /// Particle details indexed by their place in `seen`; absent until a reporting kind asks.
    pub particles: Option<Vec<(usize, crate::report::ParticlePlace)>>,
    /// Owners refused before a draw record was allocated.
    pub rejected: Vec<crate::producer::Rejected>,
    /// Full-screen effects in the order this view runs them.
    pub effects: Vec<EffectReport>,
    pub totals: Totals,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectReport {
    pub name: &'static str,
    pub parameters: Vec<ParameterReport>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParameterReport {
    pub name: &'static str,
    pub stepped: bool,
    pub value: [f32; 4],
}

impl LookReport {
    /// Maps a reported surface rectangle to this view's virtual-pixel grid.
    /// A regular view maps to itself.
    pub fn virtual_rect(&self, rect: [f32; 4]) -> [f32; 4] {
        let Some((virtual_size, viewport)) = self.pixel_grid else {
            return rect;
        };
        let (x, y, width, height) = (
            viewport[0] as f32,
            viewport[1] as f32,
            viewport[2] as f32,
            viewport[3] as f32,
        );
        let (virtual_width, virtual_height) = (virtual_size[0] as f32, virtual_size[1] as f32);
        [
            (rect[0] - x) * virtual_width / width,
            (rect[1] - y) * virtual_height / height,
            (rect[2] - x) * virtual_width / width,
            (rect[3] - y) * virtual_height / height,
        ]
    }
}

/// The totals of a look report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Totals {
    /// Records the view draws, its overlay's included.
    pub records: u64,
    /// Draws a frame of the view issues, through the schedule reported.
    pub draws: u64,
    pub passes: u64,
    /// Bytes the last sync marked for upload.
    pub bytes_uploaded: u64,
}

/// A view as a frame or a report draws it.
pub(crate) struct Facts {
    pixels: [u32; 2],
    pixel: Option<crate::producer::PixelView>,
    camera: Camera,
    before: Option<Camera>,
}

pub(crate) struct Plan {
    pub producer: usize,
    pub batches: Vec<CheckedBatch>,
}

impl CheckedBatch {
    /// Whether the batch draws a primitive. Every pipeline lists triangles, so a
    /// range of fewer than three elements writes no pixel and no depth.
    pub(crate) fn emits(&self) -> bool {
        self.range.1 >= 3 && !self.spans.is_empty()
    }
}

fn has_draws(plans: &[Plan]) -> bool {
    plans
        .iter()
        .flat_map(|plan| &plan.batches)
        .any(CheckedBatch::emits)
}

fn check_colour_reads(passes: &[ScheduledPass], plans: &[Vec<Plan>]) {
    let mut colour_targets = Vec::new();
    for (pass, draws) in passes.iter().zip(plans) {
        for name in pass.reads {
            if colour_targets.contains(&(*name, false)) {
                crate::refusal::pass_reads_missing(pass.name, name);
            }
        }
        if let PassTarget::Color(name, _) | PassTarget::Linear(name, _) = pass.target {
            let wrote = pass.clear_color.is_some() || has_draws(draws);
            if let Some((_, written)) = colour_targets
                .iter_mut()
                .find(|(target, _)| *target == name)
            {
                *written |= wrote;
            } else {
                colour_targets.push((name, wrote));
            }
        }
    }
}

impl Renderer {
    /// The scopes a view draws: the world's records, then its own overlay's.
    #[inline(never)]
    fn scopes(&self, id: ViewId) -> Vec<Scope> {
        let mut out = vec![None];
        if self.fault(RenderFault::OverlayOfEveryView) {
            for seat in self.seats.keys() {
                out.push(Some(seat.0));
            }
        } else {
            out.push(Some(id));
        }
        out
    }

    /// What was read of a view, refusing a simulation or a view the renderer has
    /// not read up to.
    #[inline(never)]
    pub(crate) fn seat(&self, sim: &Sim, view: &View) -> (&Seat, Facts) {
        let same = self.lifetime.as_ref() == Some(sim.lifetime());
        if !(same && sim.looks().serial() == self.serial) {
            crate::refusal::sim_unsynced();
        }
        let id = self.id(view);
        let seat = self.seats.get(ViewKey(id));
        let read = |seat: &&Seat| {
            seat.tick == Some(sim.tick()) && seat.serial == Some(view.looks().serial())
        };
        let Some(seat) = seat.filter(read) else {
            crate::refusal::view_unsynced(view.id().0);
        };
        let Some(camera) = seat.camera else {
            crate::refusal::view_no_camera();
        };
        let [width, height] = seat.pixels;
        if width == 0 || height == 0 {
            crate::refusal::view_empty(width, height);
        }
        let facts = Facts {
            pixels: seat.pixels,
            pixel: self
                .pixel
                .as_ref()
                .filter(|_| seat.has_pixel)
                .map(|pixel| pixel.config(id)),
            camera,
            before: seat.before,
        };
        (seat, facts)
    }

    /// Collects every draw and refuses the schedule before any upload is consumed.
    #[inline(never)]
    fn plan<const LIT: bool, const MULTI: bool, const FIXED: bool>(
        &self,
        passes: &[ScheduledPass],
        scopes: &[Scope],
        pixels: [u32; 2],
        lit: bool,
    ) -> Vec<Vec<Plan>> {
        let passes = if FIXED { &SCHEDULE } else { passes };
        if !FIXED {
            check_depth(passes, pixels);
        }
        // Both lists are bounded by the declared pass targets (never ordered).
        // A target's kind is 0 for depth, 1 for colour and 2 for linear colour.
        let mut targets: Vec<(&'static str, (u8, [u32; 2]))> = Vec::new();
        let mut drawn: Vec<&'static str> = Vec::new();
        for pass in passes {
            let name = pass.name;
            if !FIXED
                && pass
                    .clear_color
                    .is_some_and(|rgba| !rgba.into_iter().all(f32::is_finite))
            {
                crate::refusal::pass_clear_nonfinite(name);
            }
            if !FIXED && pass.color_only && pass.role == Role::DepthOnly {
                crate::refusal::pass_role_target(name, name);
            }
            let own = match pass.target {
                PassTarget::View => None,
                PassTarget::Color(target, size)
                | PassTarget::Depth(target, size)
                | PassTarget::Linear(target, size) => {
                    let depth = matches!(pass.target, PassTarget::Depth(..));
                    if (pass.role == Role::DepthOnly) != depth {
                        crate::refusal::pass_role_target(name, target);
                    }
                    if !size.into_iter().all(|n| n > 0) {
                        crate::refusal::pass_target_empty(name, target);
                    }
                    let kind =
                        u8::from(!depth) + u8::from(matches!(pass.target, PassTarget::Linear(..)));
                    let prior = match targets.iter_mut().find(|(k, _)| *k == target) {
                        Some((_, v)) => Some(core::mem::replace(v, (kind, size))),
                        None => {
                            targets.push((target, (kind, size)));
                            None
                        }
                    };
                    if !self.fault(RenderFault::TargetAliases)
                        && prior.is_some_and(|p| p != (kind, size))
                    {
                        crate::refusal::pass_target_redeclared(name, target);
                    }
                    Some(target)
                }
            };
            if pass.reads.len() > gpu::MAX_READS {
                crate::refusal::pass_too_many_reads(name, gpu::MAX_READS);
            }
            let depth = pass.depth_from.unwrap_or(pass.target);
            for read in pass.reads {
                if (pass.role != Role::DepthOnly && own == Some(*read))
                    || (!pass.color_only
                        && matches!(depth, PassTarget::Depth(name, _) if name == *read))
                {
                    crate::refusal::pass_reads_own(name, read);
                }
                if !drawn.contains(read) {
                    crate::refusal::pass_reads_missing(name, read);
                }
            }
            if let Some(own) = own {
                let aliases_depth = pass.role == Role::DepthOnly
                    && pass.depth_from.is_some_and(|source| source != pass.target);
                if !aliases_depth && !drawn.contains(&own) {
                    drawn.push(own);
                }
            }
        }
        let mut planned = Vec::new();
        for pass in passes {
            let mut drawing = Vec::new();
            for (producer, slot) in self.slots.iter().enumerate() {
                if !slot
                    .registered
                    .draws(pass, self.fault(RenderFault::PassNamesIgnored))
                {
                    continue;
                }
                let (mut batches, mut draws) = (Vec::new(), 0);
                for scope in scopes.iter().filter(|scope| slot.store.len(**scope) > 0) {
                    let mut collect = Pass {
                        filter: if LIT && lit {
                            self.post.and_then(|(_, hooks)| hooks.filter)
                        } else {
                            None
                        },
                        collected: Some(&mut batches),
                        store: &slot.store,
                        scope: *scope,
                        registered: &slot.registered,
                        pass,
                        validate_reads: true,
                        unchecked: self.fault(RenderFault::UncheckedAllocation),
                        draws: &mut draws,
                    };
                    slot.producer.draw(pass.role, &mut collect);
                }
                for batch in &batches {
                    let pipeline = &slot.registered.pipelines[batch.pipeline as usize];
                    let wrong_color = pipeline.role == Role::Color
                        && pipeline.linear != matches!(pass.target, PassTarget::Linear(..));
                    let wrong_depth = MULTI
                        && crate::StepPipelines::get(
                            slot.producer.step_pipelines(),
                            batch.pipeline,
                        )
                        .color_only
                            != pass.color_only;
                    if wrong_color || wrong_depth {
                        crate::refusal::pipeline_target(slot.registered.name);
                    }
                    for (_, texture, kind) in &pipeline.samples {
                        let declared = targets
                            .iter()
                            .find(|(k, _)| k == texture)
                            .map(|(_, (kind, _))| *kind == 0);
                        if declared != Some(*kind == Sampled::Depth) {
                            crate::refusal::pass_sample_kind(
                                pass.name,
                                texture,
                                crate::refusal::sampled_name(*kind),
                            );
                        }
                    }
                }
                if !batches.is_empty() {
                    drawing.push(Plan { producer, batches });
                }
            }
            planned.push(drawing);
        }
        planned
    }

    #[inline(never)]
    pub(crate) fn view_math(&self, facts: &Facts, phase: f32) -> ViewMath {
        match self.pixel.as_ref().zip(facts.pixel) {
            Some((pixel, config)) => pixel.view_math(
                config,
                &facts.camera,
                facts.before.as_ref(),
                facts.pixels,
                phase,
            ),
            None => ViewMath::new::<0>(&facts.camera, facts.before.as_ref(), facts.pixels, phase),
        }
        .mirrored(self.fault(RenderFault::ViewMirrored))
    }

    /// One view's frame at a phase in `0..=1` between the last two presented
    /// ticks, in the fixed schedule: one colour pass, then present. The frame
    /// carries what syncs marked since the last frame, so frames are submitted in
    /// the order they are made.
    ///
    /// The host supplies a render attachment of the view's pixel size in
    /// [`Renderer::target_format`].
    ///
    /// # Panics
    /// When the simulation presented or the view ran since the last sync, when
    /// `phase` is outside `0..=1`, and when the view has no size or no camera.
    pub fn frame(&mut self, sim: &Sim, view: &View, phase: f32, target: PresentTarget) -> Frame {
        if let Some((_, hooks)) = self.post {
            (hooks.frame)(self, sim, view, phase, target)
        } else {
            (self.plain.expect("add the renderer's post producer").draw)(
                self, sim, view, phase, target,
            )
        }
    }

    /// As [`Renderer::frame`], through the passes given, in their order. Each
    /// producer draws in the passes it takes part in ([`crate::Registrar::passes`]).
    /// Once two views are seated, it tracks which views draw each world geometry
    /// ([`Renderer::track_view_geometry`]), so a rewrite wakes only those.
    ///
    /// # Panics
    /// As [`Renderer::frame`]; and when a pass's role and target disagree, a pass
    /// reads a texture no earlier pass drew or the one it draws into, or reads
    /// more than [`crate::MAX_READS`], or declares one target name with different
    /// sizes or kinds. Refusal preserves pending uploads and device resources.
    pub fn frame_scheduled(
        &mut self,
        sim: &Sim,
        view: &View,
        phase: f32,
        target: PresentTarget,
        passes: &[ScheduledPass],
    ) -> Frame {
        self.record_view_geometry();
        if self.seats.len() > 1
            && !self.tracks_view_geometry()
            && !self.fault(RenderFault::TrackingLeftToHost)
        {
            self.track_view_geometry();
        }
        if let Some(draw) = self.post.and_then(|(_, hooks)| hooks.scheduled) {
            return draw(self, sim, view, phase, target, passes);
        }
        self.draw_schedule::<true, false>(sim, view, phase, target, passes)
    }

    fn draw_plain(&mut self, sim: &Sim, view: &View, phase: f32, target: PresentTarget) -> Frame {
        self.frame_with::<false, false, true>(sim, view, phase, target, &SCHEDULE, false)
    }

    pub(crate) fn draw_schedule<const LIT: bool, const MULTI: bool>(
        &mut self,
        sim: &Sim,
        view: &View,
        phase: f32,
        target: PresentTarget,
        passes: &[ScheduledPass],
    ) -> Frame {
        if MULTI {
            self.frame_with::<true, true, false>(sim, view, phase, target, passes, LIT)
        } else {
            self.frame_with::<LIT, false, false>(sim, view, phase, target, passes, LIT)
        }
    }

    fn frame_with<const LIT: bool, const MULTI: bool, const FIXED: bool>(
        &mut self,
        sim: &Sim,
        view: &View,
        phase: f32,
        target: PresentTarget,
        passes: &[ScheduledPass],
        lit: bool,
    ) -> Frame {
        let passes = if FIXED { &SCHEDULE } else { passes };
        if !(0.0..=1.0).contains(&phase) {
            crate::refusal::frame_phase(phase);
        }
        view.check_scene(
            self.post.is_some_and(|(_, hooks)| hooks.filter.is_some()),
            crate::refusal::lit_missing,
        );
        let (id, (seat, facts)) = (self.id(view), self.seat(sim, view));
        let arena = seat.arena;
        let math = self.view_math(&facts, phase);
        let mut w = self.writer(arena);
        let reserved = w.bytes.capacity();
        if self.fault(RenderFault::PrepareBeforeCheck) {
            self.gpu.prepare::<MULTI>(
                &mut w,
                &mut self.poses,
                &mut self.slots,
                self.pixel.as_deref_mut(),
            );
        }
        let encoded = self.gpu.target_format;
        let configured_samples = self.gpu.samples();
        let scopes = self.scopes(id);
        let mut planned = self.plan::<LIT, MULTI, FIXED>(passes, &scopes, facts.pixels, lit);
        let integer_grid = facts.pixel.filter(|pixel| pixel.integer_scale);
        if let Some((pixel, grid)) = self.pixel.as_ref().zip(integer_grid) {
            pixel.check_viewports(grid, passes, facts.pixels, math.matrix());
        }
        if let Some(hooks) = self.culling {
            (hooks.plan)(self, passes, math.matrix(), &mut planned);
        }
        if !FIXED {
            check_colour_reads(passes, &planned);
        }
        let post_depth = (LIT && lit && self.gpu.has_lit_post)
            .then(|| self.gpu.post_depth())
            .flatten()
            .and_then(|resolve| resolve(self, passes, &planned));
        let depth_source = |at, pass: &ScheduledPass| {
            if let Some((encoded, depth)) = post_depth {
                if encoded == at {
                    return depth;
                }
            }
            pass.depth_from.unwrap_or(pass.target)
        };
        #[cfg(debug_assertions)]
        let scan = self.fault(RenderFault::ScanGeometryScopes);
        for slot in &mut self.slots {
            for geometry in &mut slot.registered.geometry {
                #[cfg(debug_assertions)]
                if scan {
                    geometry.scopes.retain(|scope| {
                        self.counters.geometry_scope_probes += 1;
                        !scopes.contains(&scope.0)
                    });
                    continue;
                }
                for &scope in scopes.iter().filter(|scope| scope.is_some()) {
                    #[cfg(debug_assertions)]
                    {
                        self.counters.geometry_scope_probes += 1;
                    }
                    geometry.scopes.remove(ScopeKey(scope));
                }
            }
        }
        for plan in planned.iter().flatten() {
            for batch in plan
                .batches
                .iter()
                .filter(|b| b.emits() && b.geometry != u32::MAX && b.scope.is_some())
            {
                let geometry =
                    &mut self.slots[plan.producer].registered.geometry[batch.geometry as usize];
                geometry.scopes.insert(ScopeKey(batch.scope));
            }
        }
        if self.fault(RenderFault::GeometryUserSet) && !self.tracks_view_geometry() {
            self.track_view_geometry();
        }
        let faults = [
            self.fault(RenderFault::GeometryUsersRebuilt),
            self.fault(RenderFault::GeometryUserSetKept),
        ];
        if let Some(views) = &mut self.world_views {
            views.update(ViewKey(id), &planned, faults, &mut self.counters);
        }
        if let Some((_, hooks)) = self.post {
            (hooks.prepare)(self, &mut w, id, passes);
        }
        self.gpu.prepare::<MULTI>(
            &mut w,
            &mut self.poses,
            &mut self.slots,
            self.pixel.as_deref_mut(),
        );
        if let Some(write) = self.gpu.layer_write {
            write(self, &mut w);
        }
        if let Some(pixel) = &mut self.pixel {
            pixel.prepare_frame(&mut w, &math);
        }
        let producer_moving = self
            .frame_step
            .is_some_and(|step| step(self, Some(&mut w), id, phase));
        let color = self.gpu.target(&mut w, &target, facts.pixels);
        if self.fault(RenderFault::AddressInFrame) {
            w.bytes
                .extend((self as *const Renderer as usize as u64).to_le_bytes());
        }
        let now = self.poses.now();
        self.gpu
            .prepare_zero_base(&mut w, &self.slots, &planned, now);
        // Each texture a pass of this frame drew, and the matrix it drew through.
        let mut drawn: Vec<(&'static str, [f32; 16])> = Vec::new();
        for (n, pass) in passes.iter().enumerate() {
            let matrix = if self.fault(RenderFault::PassFromViewCamera) {
                *math.matrix()
            } else {
                *pass.camera.resolve(math.matrix())
            };
            let depth_only = pass.role == Role::DepthOnly;
            let source = depth_source(n, pass);
            let depth_ops = depth_ops(
                passes,
                n,
                source,
                depth_source,
                self.fault(RenderFault::SharedDepth),
            );
            let mut clear = pass.clear_color;
            if let Some((pixel, grid)) = self.pixel.as_ref().zip(integer_grid) {
                pixel.adjust_clear(grid, passes, n, &mut clear);
            }
            // A depth chain stays single-sample so every load sees its last store.
            // MSAA only resolves color, and its temporary depth is discarded.
            let pass_msaa = configured_samples != SampleCount::One
                && !depth_only
                && pass.post.is_none()
                && !pass.encoded_only
                && clear.is_some()
                && (!self.gpu.has_lit_post || matches!(pass.target, PassTarget::Linear(..)))
                && depth_ops.as_ref().is_none_or(|(load, store)| {
                    matches!(load, DepthLoad::Clear(_)) && *store == Keep::Discard
                });
            let samples = if pass_msaa {
                configured_samples
            } else {
                SampleCount::One
            };
            let selection = (samples, !FIXED && !MULTI && pass.color_only);
            let alternate = (!FIXED && (configured_samples != SampleCount::One || selection.1))
                .then(|| crate::producer::variant_index(selection));
            let size = pass.target.extent(facts.pixels);
            let own_depth = source == pass.target && depth_ops.is_some() && !pass_msaa;
            let (colour, target_depth) = match pass.target {
                PassTarget::View => (color, own_depth.then(|| self.gpu.depth(&mut w, size))),
                PassTarget::Depth(name, _) => (
                    color,
                    own_depth.then(|| {
                        self.gpu
                            .named(&mut w, id.0, name, size, Format::Depth32Float, true)
                            .1
                            .expect("a named depth target")
                    }),
                ),
                PassTarget::Color(name, _) | PassTarget::Linear(name, _) => self.gpu.named(
                    &mut w,
                    id.0,
                    name,
                    size,
                    pass.target.color_format(encoded),
                    own_depth,
                ),
            };
            let mut globals = [0u8; gpu::GLOBALS_BYTES as usize];
            let mut at = 0usize;
            let mut put_u32 = |word: u32| {
                globals[at..at + 4].copy_from_slice(&word.to_le_bytes());
                at += 4;
            };
            for float in matrix {
                put_u32(float.to_bits());
            }
            let globals_size = if pass.post.is_some() {
                facts.pixels
            } else if let Some(pixel) = self.pixel.as_ref().filter(|_| facts.pixel.is_some()) {
                // The grid's raster decision, so a depth pass snaps its vertices
                // as the pass that loads its depth does.
                if pixel.raster(passes, n, math.matrix()) {
                    math.virtual_size()
                } else {
                    size
                }
            } else if matches!(pass.target, PassTarget::View)
                || matches!(pass.name, "post.scene" | "post.depth")
            {
                math.virtual_size()
            } else {
                size
            };
            put_u32((globals_size[0] as f32).to_bits());
            put_u32((globals_size[1] as f32).to_bits());
            put_u32(phase.to_bits());
            put_u32(self.gpu.instance_base());
            let mut reads = Vec::new();
            for name in pass.reads {
                let made = drawn.iter().find(|(made, _)| made == name);
                let texture = self.gpu.texture(id.0, name);
                let (_, through) = made.expect("a validated earlier pass");
                let texture = texture.expect("a prepared texture");
                if reads.len() < 2 || !self.fault(RenderFault::ReadsTwoMatrices) {
                    for float in through {
                        put_u32(float.to_bits());
                    }
                }
                reads.push(texture);
            }
            (self.write_globals)(&mut self.gpu, &mut w, sim.tick(), phase, &globals);

            for plan in &planned[n] {
                let i = plan.producer;
                let slot = &self.slots[i];
                let mut pipelines = Vec::new();
                for batch in &plan.batches {
                    if !batch.spans.is_empty() {
                        // A variant is made, or a lazy pipeline created, only when
                        // a batch draws on it.
                        let p = batch.pipeline;
                        match alternate {
                            Some(_) => self
                                .gpu
                                .prepare_variant::<MULTI>(&mut w, i, p, slot, selection),
                            None => self.gpu.ensure_pipeline(&mut w, i, p, slot),
                        }
                    }
                    if !FIXED
                        && !slot.registered.pipelines[batch.pipeline as usize]
                            .samples
                            .is_empty()
                    {
                        pipelines.push(batch.pipeline);
                    }
                }
                if !pipelines.is_empty() {
                    exact_game_core::data::shared_sort_by_key_with(
                        &mut pipelines,
                        &mut self.sort,
                        |&p| p as u64,
                    );
                    pipelines.dedup();
                    for p in pipelines {
                        self.gpu.inputs::<MULTI>(&mut w, id.0, i, p, &self.slots[i]);
                    }
                }
                for texture in self.gpu.reads(i) {
                    if !reads.contains(&texture) {
                        reads.push(texture);
                    }
                }
            }
            let colors = if depth_only {
                Vec::new()
            } else {
                let (view, resolve, store) = if pass_msaa {
                    let format = pass.target.color_format(encoded);
                    let msaa = self.gpu.msaa_attachment(&mut w, id.0, size, format);
                    (msaa, Some(colour), Keep::Discard)
                } else {
                    (colour, None, Keep::Store)
                };
                vec![ColorAttachment {
                    view,
                    resolve,
                    load: clear.map_or(ColorLoad::Load, |rgba| {
                        ColorLoad::Clear(rgba.map(Scalar::new))
                    }),
                    store,
                }]
            };
            let records_depth = matches!(source, PassTarget::Depth(..))
                && depth_ops.as_ref().is_some_and(|(load, store)| {
                    *store == Keep::Store
                        && (matches!(load, DepthLoad::Clear(_))
                            || planned[n].iter().any(|plan| {
                                plan.batches.iter().any(|batch| {
                                    let pipeline = &self.slots[plan.producer].registered.pipelines
                                        [batch.pipeline as usize];
                                    batch.emits()
                                        && pipeline
                                            .writes_depth(self.fault(RenderFault::DepthOnlyDry))
                                })
                            }))
                });
            let depth = depth_ops.map(|(load, store)| {
                if pass_msaa {
                    return DepthAttachment {
                        view: self
                            .gpu
                            .msaa_attachment(&mut w, id.0, size, Format::Depth32Float),
                        load,
                        store,
                    };
                }
                let view = if let Some(depth) = target_depth.filter(|_| source == pass.target) {
                    depth
                } else {
                    match source {
                        PassTarget::Color(name, _)
                        | PassTarget::Linear(name, _)
                        | PassTarget::Depth(name, _) => {
                            let format = match source {
                                PassTarget::Depth(..) => Format::Depth32Float,
                                _ => source.color_format(encoded),
                            };
                            self.gpu
                                .named(&mut w, id.0, name, size, format, true)
                                .1
                                .expect("a pass loading depth has an attachment")
                        }
                        PassTarget::View => self.gpu.depth(&mut w, size),
                    }
                };
                DepthAttachment { view, load, store }
            });
            let desc = PassDesc {
                colors,
                depth,
                reads,
                pass: n as u32,
            };
            if let Some((pixel, grid)) = self.pixel.as_mut().zip(integer_grid) {
                pixel.begin_pass(
                    grid,
                    &mut self.gpu,
                    &mut w,
                    size,
                    (passes, n, math.matrix()),
                    (desc, samples),
                );
            } else {
                w.push(Command::BeginRenderPass(desc));
            }
            // A blended phase is a scheduled frame's: an ordinary frame draws
            // every batch in its order.
            if let Some(draw) = self.blended.as_ref().filter(|_| LIT && lit).map(|b| b.0) {
                draw(
                    self,
                    &mut w,
                    (id.0, n, &matrix, phase, now),
                    alternate,
                    &planned[n],
                );
            } else {
                for plan in &planned[n] {
                    let mut emit = self.gpu.emit(&mut w, id.0, plan.producer, now, alternate);
                    for batch in &plan.batches {
                        emit.batch::<FIXED>(
                            batch.pipeline,
                            batch.geometry,
                            batch.indexed,
                            batch.range,
                            &batch.spans,
                        );
                        self.counters.draws += batch.spans.len() as u64;
                    }
                }
            }
            w.push(Command::EndRenderPass);
            self.counters.passes += 1;
            let mut record = |name| {
                if let Some((_, last)) = drawn.iter_mut().find(|(made, _)| *made == name) {
                    *last = matrix;
                } else {
                    drawn.push((name, matrix));
                }
            };
            if let PassTarget::Color(name, _) | PassTarget::Linear(name, _) = pass.target {
                if pass.clear_color.is_some() || has_draws(&planned[n]) {
                    record(name);
                }
            }
            if let PassTarget::Depth(name, _) = source {
                if records_depth {
                    record(name);
                }
            }
        }
        if !FIXED {
            self.gpu.enable_named_retirement();
        }
        let key = Gpu::key(&target).0;
        w.push(Command::Present { target });
        self.counters.frame_bytes += w.written;
        let post_moving = self
            .post
            .is_some_and(|(post, _)| self.slots[post].producer.view_moving(id));
        let moving =
            self.poses.moving() || facts.before.is_some_and(|b| b != facts.camera) || post_moving;
        let epoch = self.epoch;
        let seat = self
            .seats
            .get_mut(ViewKey(id))
            .expect("a view that was read");
        seat.stamp = Some(Stamp {
            epochs: (epoch, seat.epoch),
            settled: !producer_moving && (phase >= 1.0 || !moving),
            target: key,
        });
        seat.arena = w.bytes.len();
        if self.fault(RenderFault::ArenaShared) {
            let arena = w.bytes.len();
            self.seats.for_each_mut(|_, seat| seat.arena = arena);
        }
        self.counters.arenas_grown += u64::from(w.bytes.capacity() != reserved);
        Frame {
            commands: w.commands,
            bytes: w.bytes,
        }
    }

    /// A writer whose byte arena holds `reserve`, what the view's last frame
    /// wrote, so a steady frame never reallocates it.
    fn writer(&self, reserve: usize) -> Writer {
        let reserve = match self.fault(RenderFault::ArenaUnreserved) {
            true => 0,
            false => reserve,
        };
        Writer {
            bytes: Vec::with_capacity(reserve),
            ..Writer::default()
        }
    }

    /// True when a frame now would differ from the last one drawn for this view:
    /// the view was never drawn, a sync changed what it shows since, rows of layers
    /// wait to be written, or something
    /// was between two ticks and the frame drawn was before the later one. A view
    /// is known by its id, whatever else it shares with another.
    ///
    /// # Panics
    /// As [`Renderer::frame`].
    pub fn wants_frame(&self, sim: &Sim, view: &View) -> bool {
        let (seat, _) = self.seat(sim, view);
        if self.fault(RenderFault::PostAlwaysWantsFrame) && !seat.schedule.is_empty() {
            return true;
        }
        if !sim.is_paused()
            && self.deadlines.iter().any(|&(producer, deadline)| {
                deadline(&*self.slots[producer].producer, view.id())
                    .is_some_and(|end| sim.tick() <= end)
            })
        {
            return true;
        }
        if seat.rig_moving || self.writing() {
            return true;
        }
        let same = |drawn: &Stamp| drawn.settled && drawn.epochs == (self.epoch, seat.epoch);
        !seat.stamp.as_ref().is_some_and(same)
    }

    /// The look report's first stage: what a frame of the view at `phase` would
    /// draw, as numbers, with no GPU. It reads what the shaders read (the pose
    /// buffers' two generations, the records, the payloads and the view's matrix)
    /// and changes nothing.
    ///
    /// # Panics
    /// As [`Renderer::frame`].
    pub fn report(&self, sim: &Sim, view: &View, phase: f32) -> LookReport {
        let (seat, _) = self.seat(sim, view);
        let passes = seat
            .schedule
            .first()
            .map_or(&SCHEDULE[..], |_| &seat.schedule);
        self.count_schedule(
            sim,
            view,
            phase,
            passes,
            self.post.is_some_and(|(_, h)| h.filter.is_some()),
        )
    }

    /// As [`Renderer::report`], of a frame through the passes given: its totals
    /// count the passes and the draws [`Renderer::frame_scheduled`] issues for
    /// them. Reporting validates geometry but does not validate texture bindings.
    pub fn report_scheduled(
        &self,
        sim: &Sim,
        view: &View,
        phase: f32,
        passes: &[ScheduledPass],
    ) -> LookReport {
        self.count_schedule(sim, view, phase, passes, true)
    }

    fn count_schedule(
        &self,
        sim: &Sim,
        view: &View,
        phase: f32,
        passes: &[ScheduledPass],
        lit: bool,
    ) -> LookReport {
        let phased = lit && self.blended.is_some();
        let (id, (_, facts)) = (self.id(view), self.seat(sim, view));
        let math = self.view_math(&facts, phase);
        if let Some((pixel, grid)) = self
            .pixel
            .as_ref()
            .zip(facts.pixel.filter(|p| p.integer_scale))
        {
            pixel.check_viewports(grid, passes, facts.pixels, math.matrix());
        }
        let pixel_grid = facts.pixel.map(|_| (math.virtual_size(), math.viewport()));
        let pair = |slot: u32| self.poses.drawn_pair(slot);
        let all = self.fault(RenderFault::PassNamesIgnored);
        let mut report = LookReport {
            tick: sim.tick(),
            phase,
            pixels: facts.pixels,
            pixel_grid,
            seen: Vec::new(),
            particles: None,
            rejected: Vec::new(),
            effects: Vec::new(),
            totals: Totals {
                passes: passes.len() as u64,
                bytes_uploaded: self.last_sync,
                ..Totals::default()
            },
        };
        let scopes = self.scopes(id);
        for slot in &self.slots {
            for scope in &scopes {
                if slot.store.len(*scope) == 0 && !slot.registered.report_empty {
                    continue;
                }
                report.totals.records += slot.store.len(*scope) as u64;
                for pass in passes
                    .iter()
                    .filter(|pass| slot.registered.draws(pass, all))
                {
                    let mut counted = Pass {
                        filter: self.post.and_then(|(_, hooks)| hooks.filter),
                        collected: None,
                        store: &slot.store,
                        scope: *scope,
                        registered: &slot.registered,
                        pass,
                        validate_reads: self.fault(RenderFault::ReportFixedSchedule),
                        unchecked: self.fault(RenderFault::UncheckedAllocation),
                        draws: &mut report.totals.draws,
                    };
                    if let Some(hooks) = self.culling {
                        (hooks.report)(self, slot, &mut counted, math.matrix(), phased);
                    } else if let Some((_, blended)) = self.blended.as_ref().filter(|_| lit) {
                        blended.count(slot, &mut counted);
                    } else {
                        slot.producer.draw(pass.role, &mut counted);
                    }
                }
                let mut reported = Reported {
                    store: &slot.store,
                    scope: *scope,
                    pair: &pair,
                    phase,
                    tick: sim.tick(),
                    producer: slot.registered.name,
                    seen: &mut report.seen,
                    particles: &mut report.particles,
                    rejected: &mut report.rejected,
                    effects: &mut report.effects,
                };
                slot.producer.report(&math, &mut reported);
            }
        }
        report
    }

    /// The frame that destroys what the renderer made for a target a view
    /// replaces, as on a resize: its view of the target's texture and, when no
    /// other target is its size, the depth texture of that size. The view keeps
    /// the attachments its schedules named for its next target. A host submits it
    /// before it destroys the texture, and after the frames drawn to it. A view
    /// last drawn to it wants a frame. A view that is going away retires its last
    /// target with [`Renderer::retire_view_target`] instead.
    pub fn retire(&mut self, target: PresentTarget) -> Frame {
        self.retire_target(target, None, false)
    }

    /// The frame that retires a view for good: what [`Renderer::retire`]
    /// destroys for its last target, and every attachment its schedules named
    /// (their textures and texture views, the groups that sample them), and the
    /// multisampled attachments it drew through that no other view did. A host
    /// submits it after the view's last frame, then calls [`Renderer::forget`].
    pub fn retire_view_target(&mut self, target: PresentTarget, view: ViewId) -> Frame {
        self.retire_target(target, Some(view), true)
    }

    /// Retires a replaced presentation target, keeping the view's schedule; the
    /// multisampled attachments the view drew through at the target's size go
    /// when no other view did.
    #[doc(hidden)]
    pub fn retire_resized_view_target(&mut self, target: PresentTarget, view: ViewId) -> Frame {
        self.retire_target(target, Some(view), false)
    }

    fn retire_target(
        &mut self,
        target: PresentTarget,
        view: Option<ViewId>,
        detach: bool,
    ) -> Frame {
        let mut w = self.writer(0);
        let pixels = self.gpu.retire(&mut w, &target);
        let key = Gpu::key(&target).0;
        let clear = |seat: &mut Seat| {
            if seat.stamp.as_ref().is_some_and(|stamp| stamp.target == key) {
                seat.stamp = None;
            }
        };
        if let Some(view) = view {
            if detach {
                self.gpu.detach_named(&mut w, view.0);
                self.gpu.release_msaa(&mut w, view.0, None);
            } else if pixels.is_some() {
                self.gpu.release_msaa(&mut w, view.0, pixels);
            }
            if let Some(seat) = self.seats.get_mut(ViewKey(view)) {
                clear(seat);
                #[cfg(debug_assertions)]
                {
                    self.counters.target_visits += 1;
                }
            }
        } else {
            #[cfg(debug_assertions)]
            let visits = &mut self.counters.target_visits;
            self.seats.for_each_mut(|_, seat| {
                clear(seat);
                #[cfg(debug_assertions)]
                {
                    *visits += 1;
                }
            });
        }
        Frame {
            commands: w.commands,
            bytes: w.bytes,
        }
    }
}

#[cfg(test)]
#[test]
fn single_sample_pipelines_keep_only_the_binding_handles() {
    let (pipeline, producer) = gpu::pipeline_sizes();
    assert_eq!(pipeline, 20);
    if cfg!(target_pointer_width = "64") {
        assert_eq!(producer, 232);
    }
    eprintln!("MadePipeline {pipeline} B, Made {producer} B");
}
