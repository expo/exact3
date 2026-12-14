//! The capability interface (LLP 1183 D7): what a crate that draws something
//! registers with the render core, and what the core hands it back.
//!
//! The core is not generic over a game or a capability. A producer is called
//! through this trait, and everything it emits reaches the device as commands the
//! core wrote, after the core checked them against what the producer registered.

mod registrar;
mod sync;

pub use crate::batch::{Batch, Pass};
pub(crate) use crate::batch::{CheckedBatch, TargetFilter};
use crate::frame::ScheduledPass;
use crate::pixel::{PixelConfig, PixelInit};
use crate::records::Geometry;
pub use crate::report::{Placed, Posed, Rejected, Reported, Seen};
pub(crate) use crate::rows::{LookRow, Rows};
use crate::view::ViewMath;
use exact_game_core::ViewId;
use exact_gpu_device::{Cull, Format, SamplerDesc, VertexFormat};
pub use registrar::Registrar;
use std::borrow::Cow;
pub use sync::{Changes, Draw, OrderedChange, Records};
pub(crate) use sync::{PoseRead, RestartCursor, RestartRead, WorldRestart};

pub(crate) fn variant_index(
    (samples, without_depth): (exact_gpu_device::SampleCount, bool),
) -> usize {
    2 * usize::from(without_depth) + usize::from(samples != exact_gpu_device::SampleCount::One)
}

/// A producer's one view-wide pixel grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct PixelView {
    pub virtual_size: [u32; 2],
    pub integer_scale: bool,
    pub bars: [u8; 4],
    pub snapping: bool,
}

/// Attachment and sampler requirements of a pipeline registered by a multi-pass effect.
#[derive(Clone, Copy, Default)]
pub struct StepPipeline {
    pub color_only: bool,
    pub filter_binding: Option<u32>,
}

/// Per-pipeline requirements allocated by producers that register fractional passes.
#[derive(Default)]
pub struct StepPipelines(Vec<StepPipeline>);

impl StepPipelines {
    pub fn insert(&mut self, id: PipelineId, requirements: StepPipeline) {
        let at = id.0 as usize;
        if self.0.len() <= at {
            self.0.resize(at + 1, StepPipeline::default());
        }
        self.0[at] = requirements;
    }

    pub(crate) fn get(table: Option<&Self>, id: u32) -> StepPipeline {
        table
            .and_then(|steps| steps.0.get(id as usize))
            .copied()
            .unwrap_or_default()
    }
}

/// Something that draws looks: sprites, meshes, text.
///
/// After registration, [`Self::sync`] updates retained records when inputs
/// change. Each frame plans batches with [`Self::draw`] before [`Self::frame`]
/// writes view buffers. Several frames and reports can share one sync.
pub trait Producer: 'static {
    /// Selects the implementation for the capabilities this producer registered.
    #[doc(hidden)]
    fn into_boxed(self) -> Box<dyn Producer>
    where
        Self: Sized,
    {
        Box::new(self)
    }
    #[doc(hidden)]
    fn step_pipelines(&self) -> Option<&StepPipelines> {
        None
    }
    /// Called once, when the producer is added. Declares the looks it draws, its
    /// shader text, what its bind group holds, the size of its payload record, its
    /// geometry, and its pipelines, each for one pass role.
    fn register(&mut self, r: &mut Registrar<'_>);
    /// Turns changed looks into draw records, payloads and poses of its own. It
    /// is called for the world's looks and for each view's overlay, each into
    /// records of its own. Payloads and pose runs are tracked by the scopes whose
    /// records name them: writes wake those views, or every view for world records.
    /// Geometry is tracked by the scopes whose validated batches draw it.
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>);
    /// Configures the scene before this view's looks are synchronized.
    fn scene(&mut self, _view: ViewId, _linear: bool) {}
    #[doc(hidden)]
    fn schedule(
        &mut self,
        _view: ViewId,
        _pixels: [u32; 2],
        _reversed: bool,
        _skipped: bool,
        _has_hud: bool,
    ) -> Option<Vec<ScheduledPass>> {
        None
    }
    #[doc(hidden)]
    fn view_moving(&self, _view: ViewId) -> bool {
        false
    }
    /// The last presented tick through which this producer wants this view's frames.
    /// Called only after `Registrar::deadline`. `None` means no deadline; `Tick(u64::MAX)` keeps requesting frames.
    fn until(&self, _view: ViewId) -> Option<exact_game_core::Tick> {
        None
    }
    /// A view is gone (`Renderer::forget`): drops what is kept under it.
    fn forget_view(&mut self, _view: ViewId) {}
    /// Writes view buffers and reports motion once per frame for a producer
    /// with a [`Registrar::frame_buffer`], even when it draws no batches.
    /// All passes have already been planned and validated. Use the same
    /// calculation here with `at.view` and `at.pixels` that [`Self::draw`] uses
    /// to choose ranges. A report never calls this method.
    fn frame(&mut self, _at: &FrameAt, _out: &mut crate::FrameData<'_>) {}
    /// Fits the declared depth passes ([`Registrar::depth_passes`]) to the lit
    /// view's camera before [`Self::draw`] plans the merged schedule. The scene
    /// reads non-tiled targets only when fitted. It always reads tiled targets,
    /// which get a clear-only pass when no tiles are fitted.
    fn fit(&mut self, _at: &FrameAt, _out: &mut Fitted<'_>) {}
    /// Plans batches for one pass and role ([`Registrar::passes`]) before any
    /// producer's [`Self::frame`]. Frames and reports skip clear-only passes
    /// and empty scopes. Frames visit world records first, then this view's
    /// overlay. Use [`Pass::view_id`] and [`Pass::view_pixels`] for the current
    /// view in either scope. Skip [`Pass::draw`] for an empty range.
    ///
    /// A retry or a report can repeat this call without a tick or an upload.
    fn draw(&self, role: Role, pass: &mut Pass<'_>);
    /// For a look report, describes where this scope's records land after
    /// [`Self::draw`] counts its batches. Reporting leaves the frame untouched.
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>);
    /// The pixels it keeps of a layer of an array it registered
    /// ([`Registrar::array`]): four bytes a pixel, row by row from the top, the
    /// whole layer. The core copies a write into them, copies rows from them to the
    /// device, and after a rebuilt device writes every layer again from them; it
    /// keeps no copy. A producer that registers no array is never asked.
    fn layer(&mut self, _binding: u32, _layer: u32) -> &mut [u8] {
        &mut []
    }
}

/// What a pass is for. A producer takes part in the roles it has a pipeline for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Role {
    /// Draws colour, testing depth.
    Color,
    /// Writes depth and no colour.
    DepthOnly,
}

/// How a pipeline's colour joins what its target holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Blend {
    /// It replaces what is there.
    Opaque,
    /// It covers what is there by its alpha. Records are drawn in their order,
    /// and nothing sorts them by depth.
    Alpha,
    /// Adds source colour times source alpha, preserving destination alpha.
    Add,
}

/// What a pipeline's shader samples of an earlier pass's texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sampled {
    /// A colour texture, as `texture_2d<f32>`.
    Color,
    /// A depth texture, as `texture_depth_2d`: its texels read by `textureLoad`
    /// and compared in the shader.
    Depth,
}

/// The bind group a producer's shaders read their own data through. Group 0 is
/// the core's: the pass, the poses, and the producer's records in draw order.
pub const PRODUCER_GROUP: u32 = 1;

/// The bind group a pipeline reads earlier passes' textures through, at the
/// bindings it declared ([`Pipeline::samples`]).
pub const INPUT_GROUP: u32 = 2;

/// A producer's pipeline for one role. It is made by [`Pipeline::new`] and its
/// methods, so it can gain a field without breaking a producer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pipeline {
    pub role: Role,
    /// The vertex stage's entry point in the producer's shader text.
    pub vertex: Cow<'static, str>,
    /// The fragment stage's. `None` draws depth alone.
    pub fragment: Option<Cow<'static, str>>,
    /// The attributes of the vertices it reads, at locations from zero. A batch
    /// draws it with geometry of this layout.
    pub layout: Vec<VertexFormat>,
    /// A vertex-index-only stage that declares no vertex buffer.
    pub procedural: bool,
    pub blend: Blend,
    /// Whether what it draws is written to depth as well as tested against it.
    pub depth_write: bool,
    /// Each texture of an earlier pass it samples: its binding in
    /// [`INPUT_GROUP`], the name the schedule gave the texture, and its kind.
    pub samples: Vec<(u32, &'static str, Sampled)>,
    /// Whether it draws into a [`crate::LINEAR_FORMAT`] target instead of the
    /// renderer's encoded target format.
    pub linear: bool,
    /// Whether back-facing triangles are discarded.
    pub cull_back: bool,
    cull_front: bool,
    /// The depth bias it writes with: a constant, and a slope scale's bits.
    pub(crate) bias: (i32, u32),
    /// Whether its batches are drawn in a pass's blended phase
    /// ([`Pipeline::back_to_front`]).
    pub(crate) back_to_front: bool,
    /// Whether the device creates this pipeline on its first drawn batch.
    pub(crate) lazy: bool,
}

impl Pipeline {
    /// An opaque pipeline that writes depth and no colour, from vertices of
    /// `layout`, and samples no pass.
    pub fn new(
        role: Role,
        vertex: impl Into<Cow<'static, str>>,
        layout: &[VertexFormat],
    ) -> Pipeline {
        Pipeline {
            role,
            vertex: vertex.into(),
            fragment: None,
            layout: layout.to_vec(),
            procedural: false,
            blend: Blend::Opaque,
            depth_write: true,
            samples: Vec::new(),
            linear: false,
            cull_back: false,
            cull_front: false,
            bias: (0, 0),
            back_to_front: false,
            lazy: false,
        }
    }

    /// Uses the vertex index alone, with no vertex buffer. Counted batches refuse
    /// any attributes on this pipeline.
    pub fn procedural(mut self) -> Self {
        self.procedural = true;
        self
    }

    /// Draws in each pass's blended phase, after every batch that is not, one
    /// record at a time with the records of every producer's such batches,
    /// farthest from the pass's camera first by their poses' origins. A
    /// producer that has one declares the phase ([`Registrar::back_to_front`]);
    /// a frame not of a schedule draws its batches in their order.
    pub fn back_to_front(mut self) -> Pipeline {
        self.back_to_front = true;
        self
    }

    /// Defers device creation until a frame actually draws a batch on this pipeline.
    pub fn lazy(mut self) -> Pipeline {
        self.lazy = true;
        self
    }

    /// Writes depth moved by a constant and a slope scale, as the device's
    /// depth bias: negative moves it away from the camera, depth being reversed.
    pub fn depth_bias(mut self, constant: i32, slope: f32) -> Pipeline {
        self.bias = (constant, slope.to_bits());
        self
    }

    /// Draws into a target of [`crate::LINEAR_FORMAT`]: a pass whose target is
    /// [`crate::PassTarget::Linear`].
    pub fn linear(mut self) -> Pipeline {
        self.linear = true;
        self
    }

    /// Discards back faces, with counter-clockwise fronts.
    pub fn cull_back(mut self) -> Self {
        self.cull_back = true;
        self.cull_front = false;
        self
    }

    /// Keeps only clockwise triangles, for example when drawing an outline shell.
    /// The last culling choice wins. A new pipeline draws both faces.
    pub fn cull_front(mut self) -> Self {
        self.cull_back = false;
        self.cull_front = true;
        self
    }

    pub(crate) fn cull_mode(&self) -> Cull {
        match (self.cull_back, self.cull_front) {
            (true, _) => Cull::Back,
            (false, true) => Cull::Front,
            (false, false) => Cull::None,
        }
    }

    /// Draws colour through a fragment stage.
    pub fn fragment(mut self, entry: impl Into<Cow<'static, str>>) -> Pipeline {
        self.fragment = Some(entry.into());
        self
    }

    pub fn blend(mut self, blend: Blend) -> Pipeline {
        self.blend = blend;
        self
    }

    pub fn depth_write(mut self, write: bool) -> Pipeline {
        self.depth_write = write;
        self
    }

    pub(crate) fn writes_depth(&self, dry_depth_pass: bool) -> bool {
        self.depth_write && !(self.role == Role::DepthOnly && dry_depth_pass)
    }

    /// Samples the texture a schedule names `texture`, at `binding` of
    /// [`INPUT_GROUP`]. A pass it is drawn in declares that it reads the texture.
    pub fn samples(mut self, binding: u32, texture: &'static str, kind: Sampled) -> Pipeline {
        self.samples.push((binding, texture, kind));
        self
    }
}

/// Geometry a producer registered, belonging to its renderer lifetime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeometryId(pub(crate) u32, pub(crate) u32, pub(crate) u64);

/// A pipeline a producer registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipelineId(pub(crate) u32);

/// A payload record a producer holds. It names one allocation: once the payload
/// is freed it names nothing, whatever is allocated in its place. Every use
/// checks the renderer lifetime as well as the producer and allocation generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PayloadId {
    pub(crate) index: u32,
    pub(crate) len: u32,
    pub(crate) owner: u32,
    pub(crate) renderer: u64,
    pub(crate) generation: u32,
}

impl PayloadId {
    /// The number of contiguous payload records held by this allocation.
    pub fn len(self) -> u32 {
        self.len
    }
    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Its index in the producer's payload buffer, at binding 0 of
    /// [`PRODUCER_GROUP`].
    pub fn index(self) -> u32 {
        self.index
    }
}

/// A run of pose slots a producer holds: bones, parts that move. Each slot has
/// two generations, as an entity's pose has, and is mixed by the frame's phase.
/// It names one allocation, as a [`PayloadId`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoseRange {
    pub(crate) first: u32,
    pub(crate) owner: u32,
    pub(crate) renderer: u64,
    pub(crate) len: u32,
    pub(crate) generation: u32,
}

impl PoseRange {
    /// The number of its first slot, which a record carries in a word: a shader
    /// reads slot `i` of the run with `exact_pose(slot + i)`.
    pub fn slot(self) -> u32 {
        self.first
    }

    pub fn len(self) -> u32 {
        self.len
    }

    pub fn is_empty(self) -> bool {
        self.len == 0
    }
}

pub(crate) type Deadline = fn(&dyn Producer, ViewId) -> Option<exact_game_core::Tick>;

#[derive(Default)]
pub(crate) struct Initial {
    pub payloads: Option<crate::records::Payloads>,
    pub spatial: Option<Box<dyn crate::records::SeamRecords>>,
}

/// What a producer registered.
#[derive(Default)]
pub(crate) struct Registered {
    pub renderer: u64,
    pub owner: u32,
    pub name: &'static str,
    pub looks: Vec<(u64, &'static str)>,
    #[cfg(not(exact_baked_shaders))]
    pub shader: String,
    /// What selects the shader's text, once a part is recorded (`shader_part`).
    #[cfg(not(target_arch = "wasm32"))]
    pub selection: Option<Vec<u32>>,
    /// Whether a sink asked for selections (`Renderer::record_selections`): a
    /// renderer that never bakes nor runs keyed records none.
    #[cfg(not(target_arch = "wasm32"))]
    pub record: bool,
    /// The names the parts were recorded under (`shader_part_named`), which a
    /// refusal of the selection gives.
    #[cfg(not(target_arch = "wasm32"))]
    pub named: Vec<&'static str>,
    pub payload: usize,
    pub initial: Option<Box<Initial>>,
    pub arrival: bool,
    pub pending: Option<crate::arrival::Pending>,
    pub wants_poses: bool,
    pub deadline: Option<Deadline>,
    pub time: Option<&'static crate::time::Uniform>,
    pub report_empty: bool,
    pub pose_order: Option<crate::records::PoseOrder>,
    pub pose_order_y: bool,
    /// A binding and the upload that owns its immutable pixels across rebuilds.
    pub textures: Vec<crate::gpu::Image>,
    pub samplers: Vec<(u32, SamplerDesc, u8)>,
    pub arrays: Vec<Array>,
    pub layers: Option<&'static crate::layers::LayerHooks>,
    pub geometry: Vec<Geometry>,
    pub pipelines: Vec<Pipeline>,
    pub variants: Vec<(u32, u32)>,
    /// The passes it named; empty when it named none.
    pub passes: Vec<&'static str>,
    pub pixel: Option<(PixelInit, PixelConfig)>,
    pub post: Option<&'static crate::post::PostHooks>,
    pub clipping: Option<&'static crate::clip::ClipHooks>,
    /// The depth passes it declared, and their size.
    pub buffers: Option<Box<crate::gpu::buffers::Declaration>>,
    pub depth: Option<crate::depth_fit::DepthTargets>,
    /// What installs its depth passes and its blended phase, once declared.
    pub admit: [Option<crate::phases::Admit>; 3],
}

pub(crate) fn next_mip(size: [u32; 2]) -> [u32; 2] {
    size.map(|side| (side / 2).max(1))
}

/// An array texture a producer registered.
pub(crate) struct Array {
    pub binding: u32,
    pub name: &'static str,
    pub size: [u32; 2],
    pub layers: u32,
    pub format: Format,
    pub levels: u32,
    pub length: fn(&Array) -> usize,
}

impl Array {
    pub fn mip(&self, level: u32) -> ([u32; 2], usize) {
        let size = self.size.map(|s| s.checked_shr(level).unwrap_or(0).max(1));
        let offset = (0..level)
            .map(|l| {
                let (w, h) = ((self.size[0] >> l).max(1), (self.size[1] >> l).max(1));
                self.format.row_bytes(w) as usize * self.format.block_rows(h) as usize
            })
            .sum();
        (size, offset)
    }
}

impl Registered {
    /// Whether the producer takes part in a pass: it has a pipeline of the pass's
    /// role, and it named the pass or named none. `all` is a seeded fault: the
    /// names count for nothing.
    pub fn draws(&self, pass: &ScheduledPass, all: bool) -> bool {
        if pass.post.is_some() {
            return self.post.is_some();
        }
        let named = all || self.passes.is_empty() || self.passes.contains(&pass.name);
        named
            && self
                .pipelines
                .iter()
                .any(|pipeline| pipeline.role == pass.role)
    }
}

pub use crate::depth_fit::{Fitted, FrameAt};
