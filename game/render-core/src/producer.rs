//! The capability interface (LLP 1183 D7): what a crate that draws something
//! registers with the render core, and what the core hands it back.
//!
//! The core is not generic over a game or a capability. A producer is called
//! through this trait, and everything it emits reaches the device as commands the
//! core wrote, after the core checked them against what the producer registered.

pub use crate::batch::{Batch, Pass};
pub(crate) use crate::batch::{CheckedBatch, TargetFilter};
use crate::frame::ScheduledPass;
use crate::pixel::install_pixel;
use crate::pixel::{PixelConfig, PixelInit, UniformWrite};
use crate::poses::{Instances, Scope, ScopeKey};
use crate::records::{Geometry, Record, Store};
pub use crate::report::{Placed, Posed, Rejected, Reported, Seen};
pub(crate) use crate::rows::{LookRow, Rows};
use crate::view::ViewMath;
use exact_game_core::data::KeySet;
use exact_game_core::math::Pose;
use exact_game_core::{Look, Looks, Owner, ViewId};
use exact_gpu_device::{AddressMode, Compare, Filter, Format, SamplerDesc, VertexFormat};
use std::borrow::Cow;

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
    /// Writes registered view buffers and reports motion at this frame.
    fn frame(&mut self, _at: &FrameAt, _out: &mut crate::FrameData<'_>) {}
    /// At each frame of a lit view, before its passes: fits the depth passes the
    /// producer declared ([`Registrar::depth_passes`]) to the camera the view
    /// draws with at that frame. A pass given no camera is not drawn; then none
    /// is, and the scene pass reads none.
    fn fit(&mut self, _at: &FrameAt, _out: &mut Fitted<'_>) {}
    /// Draws its batches for one pass in one role. It is called for a pass it
    /// takes part in ([`Registrar::passes`]): once for the world's records, and
    /// once for the view's overlay when that has any.
    fn draw(&self, role: Role, pass: &mut Pass<'_>);
    /// For the look report: where each of its records lands on the view.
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
        self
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
    /// Each texture: its binding, its size, and its pixels as RGBA bytes.
    pub textures: Vec<(u32, [u32; 2], Vec<u8>)>,
    pub samplers: Vec<(u32, SamplerDesc)>,
    pub arrays: Vec<Array>,
    pub layers: Option<&'static crate::layers::LayerHooks>,
    pub geometry: Vec<Geometry>,
    pub pipelines: Vec<Pipeline>,
    pub variants: Vec<(u32, u32)>,
    /// The passes it named; empty when it named none.
    pub passes: Vec<&'static str>,
    pub pixel: Option<(PixelInit, PixelConfig)>,
    pub post: Option<&'static crate::post::PostHooks>,
    /// The depth passes it declared, and their size.
    pub buffers: Option<Box<crate::gpu::buffers::Declaration>>,
    pub depth: Option<(&'static [&'static str], [u32; 2])>,
    /// What installs its depth passes and its blended phase, once declared.
    pub admit: [Option<crate::phases::Admit>; 3],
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

/// What a producer declares, once.
///
/// It declares and makes nothing: the core creates every resource, assembles every
/// shader and builds every pipeline from what is declared here, so a producer
/// holds no device handle and names no format the core did not choose. Binding 0
/// of its group is its payload buffer; it names the bindings after that.
pub struct Registrar<'a> {
    pub(crate) registered: &'a mut Registered,
}

impl Registrar<'_> {
    /// Calls the report even without draws, so rejected owners remain observable.
    pub fn report_rejections(&mut self) {
        self.registered.report_empty = true;
    }

    /// The producer's name, in reports and in a shader's diagnostics.
    pub fn name(&mut self, name: &'static str) {
        self.registered.name = name;
    }

    /// Declares a look this producer draws. Its changes reach `sync`.
    pub fn look<L: Look>(&mut self) {
        let name = std::any::type_name::<L>();
        self.registered.looks.push((L::ID, name));
    }

    /// Declares a look by the public name its producer uses in reports and refusals.
    pub fn named_look<L: Look>(&mut self, name: &'static str) {
        self.registered.looks.push((L::ID, name));
    }

    /// Registers participation in frame deadlines through `Producer::until`.
    pub fn deadline(&mut self) {
        self.registered.deadline = Some(|producer, view| producer.until(view));
    }

    /// Requests changed owner poses as well as look changes at each sync.
    pub fn poses(&mut self) {
        self.registered.wants_poses = true;
    }

    /// Gives the order rule for records that opt in with `Draw::ordered_by_pose`.
    /// Only those records observe moves; an unchanged key writes nothing.
    pub fn pose_order(&mut self, order: fn(u64, &Pose) -> u64) {
        self.registered.pose_order = Some(order);
        self.registered.pose_order_y = false;
    }

    /// Gives an order rule that depends only on world y. Subscribed records
    /// evaluate it only when y changes; a look change still sets its own key.
    pub fn pose_order_y(&mut self, order: fn(u64, &Pose) -> u64) {
        self.pose_order(order);
        self.registered.pose_order_y = true;
    }

    /// Enables per-view pixel-art grids for this renderer, with an optional per-view uniform.
    #[doc(hidden)]
    pub fn pixel_view(
        &mut self,
        virtual_size: [u32; 2],
        allow_integer_scale: bool,
        allow_snapping: bool,
        uniform: Option<(u32, usize, UniformWrite)>,
    ) {
        if virtual_size.contains(&0) {
            crate::refusal::pixel_virtual(virtual_size[0], virtual_size[1]);
        }
        self.registered.pixel = Some((
            install_pixel,
            PixelConfig {
                allow_integer_scale,
                allow_snapping,
                uniform,
            },
        ));
    }

    /// The producer's WGSL. It follows the core's text, which declares group 0
    /// and `exact_record`, `exact_pose`, `exact_world` and `exact_clip`.
    pub fn shader(&mut self, wgsl: impl Into<String>) {
        self.registered.shader = wgsl.into();
    }

    /// Records one part of what selects the shader's text: a kind the producer
    /// numbers, and its values (an option, a count, a catalogue's dimension). The
    /// parts, in order, with the producer's name, are the shader's selection: two
    /// registrations with one selection assemble one text, and a session whose
    /// executor compiles no source finds the shader's key by it (LLP 1187 D3).
    /// Text no part was recorded for is refused there by name.
    /// A page records none: its device compiles source, and its wire has no keys.
    pub fn shader_part(&mut self, kind: u32, values: &[u32]) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.registered.record {
            let words = self.registered.selection.get_or_insert_with(Vec::new);
            words.extend([kind, values.len() as u32]);
            words.extend_from_slice(values);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (kind, values);
    }

    /// Records a part as `shader_part` does, under a name a refusal of the
    /// selection gives: an authored effect's, which its words cannot show.
    pub fn shader_part_named(&mut self, kind: u32, values: &[u32], name: &'static str) {
        self.shader_part(kind, values);
        #[cfg(not(target_arch = "wasm32"))]
        if self.registered.record {
            self.registered.named.push(name);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = name;
    }

    /// Whether this registration records its selection: only where a sink asked
    /// (`Renderer::record_selections`). A producer computes its parts only then.
    pub fn records_selection(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.registered.record;
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// The size in bytes of one payload record: a positive multiple of four. A
    /// producer that allocates none declares none.
    pub fn payload(&mut self, bytes: usize) {
        self.registered.payload = bytes;
    }

    /// A texture the producer samples, at a binding of its group: `rgba` is its
    /// pixels, four bytes each, row by row from the top.
    pub fn texture(&mut self, binding: u32, size: [u32; 2], rgba: Vec<u8>) {
        self.registered.textures.push((binding, size, rgba));
    }

    /// An array texture of `layers` layers of `size` pixels at a binding of the
    /// producer's group, sampled as `texture_2d_array<f32>`, its layers
    /// transparent until written. A host writes a rectangle of a layer by the
    /// array's name, before or after the first sync ([`crate::Renderer::write_layer`]);
    /// the producer keeps the pixels ([`Producer::layer`]). The core takes any
    /// count of layers the device allows; a bound the producer's own records need
    /// (a layer named in a byte) is the producer's to keep.
    ///
    /// # Panics
    /// When `layers` or a side of `size` is zero; and, when the producer is added,
    /// when an array of it or of a producer added before has the same name.
    pub fn array(&mut self, binding: u32, name: &'static str, size: [u32; 2], layers: u32) {
        self.array_levels::<false>(binding, name, size, layers, Format::Rgba8Unorm, 1);
    }

    /// An RGBA array with explicit colour space and levels. The producer keeps
    /// each layer as concatenated mip levels, largest first, without padding.
    #[inline(never)]
    pub fn mip_array(
        &mut self,
        binding: u32,
        name: &'static str,
        size: [u32; 2],
        layers: u32,
        format: Format,
        levels: u32,
    ) {
        self.array_levels::<true>(binding, name, size, layers, format, levels);
    }

    fn array_levels<const MIPS: bool>(
        &mut self,
        binding: u32,
        name: &'static str,
        size: [u32; 2],
        layers: u32,
        format: Format,
        levels: u32,
    ) {
        let (bw, bh) = format.block_size();
        if layers == 0
            || size.contains(&0)
            || !size[0].is_multiple_of(bw)
            || !size[1].is_multiple_of(bh)
            || (MIPS
                && (levels == 0
                    || levels > u32::BITS - size[0].max(size[1]).leading_zeros()
                    || !(matches!(format, Format::Rgba8Unorm | Format::Rgba8UnormSrgb)
                        || format.is_compressed())))
        {
            crate::refusal::layer_array(name, layers, size[0], size[1]);
        }
        if MIPS || self.registered.layers.is_none() {
            self.registered.layers = Some(if MIPS {
                &crate::layers::MIPS
            } else {
                &crate::layers::LAYERS
            });
        }
        self.registered.arrays.push(Array {
            binding,
            name,
            size,
            layers,
            format,
            levels,
            length: if MIPS {
                |a| a.mip(a.levels).1
            } else {
                |a| a.size[0] as usize * a.size[1] as usize * 4
            },
        });
    }

    /// A sampler at a binding of the producer's group.
    pub fn sampler(&mut self, binding: u32, filter: Filter) {
        self.sampler_address(binding, filter, AddressMode::ClampToEdge, Filter::Nearest);
    }

    /// A sampler whose addressing and mip filter the producer chooses.
    #[inline]
    pub fn sampler_address(
        &mut self,
        binding: u32,
        filter: Filter,
        address: AddressMode,
        mipmap: Filter,
    ) {
        self.registered.samplers.push((
            binding,
            SamplerDesc {
                address,
                mag: filter,
                min: filter,
                mipmap,
                compare: None,
            },
        ));
    }

    /// A sampler at a binding of the producer's group that compares depth, as
    /// `sampler_comparison`: a texel passes where the depth given is at least
    /// its own (depth being reversed, as near or nearer).
    pub fn comparison_sampler(&mut self, binding: u32, filter: Filter) {
        self.registered.samplers.push((
            binding,
            SamplerDesc {
                address: AddressMode::ClampToEdge,
                mag: filter,
                min: filter,
                mipmap: Filter::Nearest,
                compare: Some(Compare::GreaterEqual),
            },
        ));
    }

    /// Vertices of a layout, and the indices that draw them, or `None` to draw
    /// them in order. Its size is fixed; [`Records::vertices`] rewrites a range.
    /// Geometry lives with its producer: there is no free or replacement that
    /// could make an existing id name different geometry.
    ///
    /// # Panics
    /// When the bytes are not whole vertices of the layout, there is no vertex
    /// or no index, or an index is past the vertices.
    pub fn geometry(
        &mut self,
        layout: &[VertexFormat],
        vertices: Vec<u8>,
        indices: Option<Vec<u32>>,
    ) -> GeometryId {
        let geometry = Geometry::new(self.registered.name, layout, vertices, indices);
        self.registered.geometry.push(geometry);
        GeometryId(
            self.registered.geometry.len() as u32 - 1,
            self.registered.owner,
            self.registered.renderer,
        )
    }

    /// A pipeline. A producer may register several for one role and choose among
    /// them by batch; a role with none is one it takes no part in.
    ///
    /// A depth-only pipeline's fragment stage, when it has one, writes nothing
    /// and may discard (a cut-out's shape).
    ///
    /// # Panics
    /// When a colour pipeline has no fragment stage.
    pub fn pipeline(&mut self, pipeline: Pipeline) -> PipelineId {
        if pipeline.role == Role::Color && pipeline.fragment.is_none() {
            let role = crate::refusal::role_name(pipeline.role);
            crate::refusal::pipeline_stage(self.registered.name, role, "out");
        }
        self.registered.pipelines.push(pipeline);
        PipelineId(self.registered.pipelines.len() as u32 - 1)
    }

    /// Installs the fractional target and filtered input paths for this post producer.
    pub fn multi_post(&mut self) {
        if self
            .registered
            .post
            .is_some_and(|hooks| hooks.filter.is_some())
        {
            self.post_steps::<true>();
        } else {
            self.post_steps::<false>();
        }
    }

    /// Selects the step schedule for the scene format a producer declares.
    pub fn post_steps<const LIT: bool>(&mut self) {
        self.registered.post = Some(if LIT {
            &crate::post::MULTI_LIT
        } else {
            &crate::post::MULTI
        });
    }

    /// Registers a pipeline for a declared target; refuses a colour format mismatch.
    pub fn pipeline_for(&mut self, pipeline: Pipeline, target: crate::PassTarget) -> PipelineId {
        if pipeline.role == Role::Color
            && pipeline.linear != matches!(target, crate::PassTarget::Linear(..))
        {
            crate::refusal::pipeline_target(self.registered.name);
        }
        self.pipeline(pipeline)
    }

    /// Registers encoded and linear variants of one scene pipeline. The encoded
    /// variant draws ordinary views; the linear variant draws lit scenes only.
    pub fn scene_pipeline(&mut self, mut pipeline: Pipeline) -> PipelineId {
        pipeline.linear = false;
        let encoded = self.pipeline(pipeline.clone());
        let linear = self.pipeline(pipeline.linear());
        self.registered.variants.push((encoded.0, linear.0));
        encoded
    }

    /// The passes the producer is drawn in, by the names a schedule gives them
    /// ([`ScheduledPass::named`]). A producer that names none is drawn in every
    /// pass of a role it has a pipeline for.
    pub fn passes(&mut self, names: &[&'static str]) {
        self.registered.passes.extend(names);
    }

    /// Declares depth-only passes the producer is drawn in, each a target of
    /// `size` under its name, run ahead of a lit view's scene pass at each frame
    /// from the camera [`Producer::fit`] gives it. The scene pass reads them, in
    /// this order, so at most [`crate::MAX_READS`]. One producer of a renderer
    /// declares depth passes; any producer with a depth-only pipeline that names
    /// no passes is drawn in them too.
    pub fn depth_passes(&mut self, names: &'static [&'static str], size: [u32; 2]) {
        assert!(
            names.len() <= crate::MAX_READS && !size.contains(&0),
            "declare at most four depth passes, of a positive size"
        );
        self.registered.depth = Some((names, size));
        self.registered.admit[0] = Some(crate::phases::admit_depth);
    }

    /// Draws the batches of its pipelines made [`Pipeline::back_to_front`] in
    /// each pass's blended phase, whose records follow their poses
    /// ([`Draw::ordered_by_pose`]).
    ///
    /// The phase draws every producer's such records one at a time, farthest
    /// first by one key: the depth of the origin of the record's pose through
    /// the pass's camera at the frame's phase. Ties keep the order the
    /// producers drew them in. A record larger than the distance between two
    /// origins, or one that spans another, can be drawn in the wrong order:
    /// split it, or give it a layer of its own where one exists. The order is
    /// kept until the camera, such a record or its pose changes.
    pub fn back_to_front(&mut self) {
        self.registered.admit[1] = Some(crate::phases::admit_blended);
    }

    /// Enables linear scenes and their encoded pass for this post producer.
    pub fn lit(&mut self) {
        self.registered.post = Some(&crate::post::LIT);
    }

    /// Declares that this producer's view-local records compose the frame's post
    /// passes, in record order. A renderer accepts at most one such producer.
    pub fn post(&mut self) {
        self.registered.post = Some(&crate::post::HOOKS);
        self.passes(&["post"]);
    }
}

pub(crate) trait RestartCursor {
    fn since(&self, lifetime: &exact_game_core::Lifetime) -> Option<u64>;
    fn record(&mut self, lifetime: &exact_game_core::Lifetime, serial: u64);
}
#[derive(Default)]
struct Cursor(Option<(exact_game_core::Lifetime, u64)>);
impl RestartCursor for Cursor {
    fn since(&self, lifetime: &exact_game_core::Lifetime) -> Option<u64> {
        self.0
            .as_ref()
            .filter(|(life, _)| life == lifetime)
            .map(|(_, serial)| *serial)
    }
    fn record(&mut self, lifetime: &exact_game_core::Lifetime, serial: u64) {
        self.0 = Some((lifetime.clone(), serial));
    }
}
#[derive(Clone, Copy)]
pub(crate) struct WorldRestart<'a> {
    pub looks: &'a Looks,
    pub lifetime: &'a exact_game_core::Lifetime,
    pub cursor: &'a std::cell::RefCell<Option<Box<dyn RestartCursor>>>,
}
impl WorldRestart<'_> {
    fn read(&self) -> Option<exact_game_core::Restart> {
        let since = self
            .cursor
            .borrow_mut()
            .get_or_insert_with(|| Box::<Cursor>::default())
            .since(self.lifetime);
        self.looks.restart(since)
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RestartRead<'a> {
    pub world: Option<WorldRestart<'a>>,
    pub since: Option<u64>,
}

/// The looks of one producer that changed since it last read them.
///
/// It exposes only declared looks and scoped poses. An opted-in producer also
/// receives its record owners' logical poses, retained per scope until consumed.
/// An entity’s logical pose is its admitted root or its stored child composition.
/// Buffer rotation never changes the value returned by `pose`.
pub struct Changes<'a> {
    pub(crate) looks: &'a Looks,
    pub(crate) rows: &'a [LookRow<'a>],
    /// Every row is gone: the view they were declared in is.
    pub(crate) gone: bool,
    pub(crate) search: bool,
    pub(crate) moved: &'a [(Owner, Pose)],
    pub(crate) pose: Option<&'a PoseRead<'a>>,
    pub(crate) tick: exact_game_core::Tick,
    pub(crate) previous_tick: Option<exact_game_core::Tick>,
    pub(crate) starts_over: bool,
    pub(crate) restart: RestartRead<'a>,
}

impl<'a> Changes<'a> {
    /// This sync was requested only by shelf readiness; it has no world changes.
    pub fn arrival(&self) -> bool {
        self.pose.is_none()
    }
    /// The presented tick whose view declarations are being synchronized.
    pub fn tick(&self) -> exact_game_core::Tick {
        self.tick
    }
    /// The tick this scope's renderer read before this presentation, if any.
    pub fn previous_tick(&self) -> Option<exact_game_core::Tick> {
        self.previous_tick
    }
    /// The presentation store was restored, loaded or otherwise rebuilt.
    pub fn starts_over(&self) -> bool {
        self.starts_over
    }
    /// The earliest restored tick since this read, or another history.
    pub fn restart(&self) -> Option<exact_game_core::Restart> {
        if self.gone {
            return Some(exact_game_core::Restart::AnotherHistory);
        }
        let own = self.looks.restart(self.restart.since);
        self.restart.world.and_then(|world| world.read()).or(own)
    }
    /// Entities whose pose broke since the preceding presentation.
    pub fn breaks(&self) -> &[exact_game_core::Entity] {
        self.looks.breaks()
    }
    /// Owners with records of this producer whose pose changed, once per owner.
    pub fn changed_poses(&self) -> impl Iterator<Item = (&Owner, &Pose)> {
        self.moved.iter().map(|(owner, pose)| (owner, pose))
    }
    /// Reads the current scoped pose lazily, including while creating the first
    /// subscribed record. Reading does not subscribe to notifications.
    pub fn pose(&self, owner: &Owner) -> Pose {
        self.pose_reader().get(owner)
    }

    /// The translation uploaded for this owner. Sorting by one coordinate reads
    /// that coordinate independently, even when another axis is non-finite.
    pub fn translation(&self, owner: &Owner) -> exact_game_core::math::Vec3 {
        self.pose_reader().raw(owner).translation
    }

    fn pose_reader(&self) -> &PoseRead<'_> {
        self.pose.unwrap_or_else(|| crate::refusal::pose_access())
    }

    /// Each changed row of the look `L`: its owner, and its value now, or `None`
    /// when the row is gone. A row may be yielded more than once, and after a
    /// restore every row the producer was given is yielded again.
    pub fn of<L: Look>(&self) -> impl Iterator<Item = (&'a Owner, Option<&'a L>)> + '_ {
        let rows = self.rows.iter().filter(|row| row.key().1 == L::ID);
        let value =
            |row: &'a LookRow<'a>| row.value(self.looks, self.search).filter(|_| !self.gone);
        rows.map(move |row| (row.key().0, value(row)))
    }

    /// Changed look rows in declaration order. Capability code uses this when
    /// order itself is the interface, as it is for a view's post effects.
    pub fn ordered(&'a self) -> impl Iterator<Item = OrderedChange<'a>> + 'a {
        self.rows.iter().map(move |row| OrderedChange {
            row,
            gone: self.gone,
        })
    }
}

/// One changed look row in its declaration order.
pub struct OrderedChange<'a> {
    row: &'a LookRow<'a>,
    gone: bool,
}

impl<'a> OrderedChange<'a> {
    /// The changed declaration's owner and look id.
    pub fn key(&self) -> (&'a Owner, u64) {
        self.row.key()
    }

    /// Its value now and at the preceding presented tick.
    pub fn pair<L: Look>(&self) -> Option<(&'a L, Option<&'a L>)> {
        if self.gone {
            return None;
        }
        match *self.row {
            LookRow::Changed(change) => change.value::<L>(),
            LookRow::Known(..) => None,
        }
    }
}

pub(crate) struct PoseRead<'a> {
    pub state: &'a crate::renderer::PoseMap,
    pub poses: &'a crate::poses::Generations,
    pub world: Option<&'a exact_game_core::Read<'a>>,
    pub looks: &'a Looks,
    pub gone: bool,
    pub cached: bool,
    pub stale_owner: bool,
    #[cfg(debug_assertions)]
    pub stale: &'a [(u32, Pose)],
}
impl PoseRead<'_> {
    pub fn get(&self, owner: &Owner) -> Pose {
        let pose = self.raw(owner);
        match (owner, self.world) {
            (Owner::Entity(e), Some(world)) => {
                world.admit_world_pose(*e, &exact_game_core::WorldPose(pose))
            }
            _ => pose.admitted(),
        }
    }

    fn raw(&self, owner: &Owner) -> Pose {
        match owner {
            Owner::Entity(e)
                if !self.stale_owner && !self.world.is_some_and(|world| world.alive(*e)) =>
            {
                Pose::IDENTITY
            }
            Owner::Entity(e) => {
                #[cfg(debug_assertions)]
                if let Some((_, pose)) = self.stale.iter().find(|s| s.0 == e.index) {
                    return *pose;
                }
                if self.cached || self.state.used(e.index) {
                    self.state.get(e.index)
                } else {
                    self.poses.latest(e.index)
                }
            }
            Owner::Instance { .. } => self
                .looks
                .row::<crate::looks::Place>(owner)
                .filter(|_| !self.gone)
                .map_or(Pose::IDENTITY, |(place, _)| place.0),
        }
    }
}

/// What a producer says of a record. It is made by [`Draw::new`] and its methods;
/// the core adds the record's pose slot from its owner.
///
/// It is not made field by field, so it can gain a field without breaking a
/// producer:
///
/// ```compile_fail,E0639
/// use exact_game_render_core::*;
///
/// let draw = Draw { sort: 0, payload: None, words: [7, 0], poses: None, clip: 0 };
/// ```
///
/// ```no_run
/// use exact_game_render_core::*;
///
/// let draw = Draw::new(0).words([7, 0]);
/// assert_eq!((draw.words, draw.payload), ([7, 0], None));
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Draw {
    /// As [`Record::sort`]. `u64::MAX` is not a key.
    pub sort: u64,
    /// As [`Record::payload`].
    pub payload: Option<PayloadId>,
    /// As [`Record::words`].
    pub words: [u32; 2],
    /// As [`Record::poses`].
    pub poses: Option<PoseRange>,
    /// As [`Record::clip`].
    pub clip: u32,
    /// Whether this record uses the registered pose order rule.
    pub ordered_by_pose: bool,
    /// Whether this record asks for pose notifications; [`Draw::told_pose`] alone sets it.
    pub(crate) told_pose: bool,
    pub(crate) install: Option<fn(&mut Store)>,
    /// Repetitions through the counted pipeline, or none; [`Draw::count`] alone sets it.
    pub(crate) count: Option<u32>,
}

impl PartialEq for Draw {
    fn eq(&self, other: &Self) -> bool {
        (
            self.sort,
            self.payload,
            self.words,
            self.poses,
            self.clip,
            self.ordered_by_pose,
            self.told_pose,
            self.count,
        ) == (
            other.sort,
            other.payload,
            other.words,
            other.poses,
            other.clip,
            other.ordered_by_pose,
            other.told_pose,
            other.count,
        )
    }
}
impl Eq for Draw {}

impl Draw {
    /// A record drawn in the order of `sort`, with no payload, zero words, no
    /// poses of its own and no clip.
    pub fn new(sort: u64) -> Draw {
        Draw {
            sort,
            payload: None,
            words: [0; 2],
            poses: None,
            clip: 0,
            ordered_by_pose: false,
            told_pose: false,
            install: None,
            count: None,
        }
    }

    /// Requests pose notifications for this record's owner alone.
    pub fn told_pose(mut self) -> Draw {
        self.told_pose = true;
        self.install = Some(crate::records::install_seams);
        self
    }

    /// Draws `n` repetitions through the batch's counted pipeline. Zero is legal:
    /// a stream with nothing alive keeps its record and draws no vertices.
    /// Zero draws no vertices; a product past `u32::MAX` is refused by the pass.
    pub fn count(mut self, n: u32) -> Draw {
        self.count = Some(n);
        self.install = Some(crate::records::install_seams);
        self
    }

    /// Subscribes this record alone to the registered pose order rule.
    /// `Records::set` refuses it unless a pose order rule was registered.
    pub fn ordered_by_pose(mut self, ordered: bool) -> Draw {
        self.ordered_by_pose = ordered;
        self
    }

    pub fn payload(mut self, payload: PayloadId) -> Draw {
        self.payload = Some(payload);
        self
    }

    pub fn words(mut self, words: [u32; 2]) -> Draw {
        self.words = words;
        self
    }

    pub fn poses(mut self, poses: PoseRange) -> Draw {
        self.poses = Some(poses);
        self
    }

    pub fn clip(mut self, clip: u32) -> Draw {
        self.clip = clip;
        self
    }
}

/// Where a producer writes its records, its payloads and its poses.
///
/// A producer names an owner and a part of it, never a record's index or an
/// owner's pose slot: the core gives a record its slot from its owner, so a
/// producer cannot draw at another owner's pose, and it reaches no record, payload
/// or geometry but its own.
pub struct Records<'a> {
    pub(crate) waiting: &'a mut Option<Box<dyn crate::arrival::Waits>>,
    pub(crate) store: &'a mut Store,
    pub(crate) scope: Scope,
    pub(crate) poses: &'a mut Instances,
    pub(crate) geometry: &'a mut [Geometry],
    pub(crate) counters: &'a mut crate::RenderCounters,
    pub(crate) producer: &'static str,
    pub(crate) owner: u32,
    pub(crate) renderer: u64,
    /// The size of a payload record, as registered.
    pub(crate) payload: usize,
    /// Scopes whose referenced allocations changed.
    /// Bounded by the world's scope plus the renderer's attached views.
    pub(crate) shared: &'a mut KeySet<ScopeKey>,
    /// Which views draw each world geometry, once a host tracks them.
    pub(crate) world_views: Option<&'a dyn crate::records::GeometryViews>,
    /// Seeded faults: records drawn in the order made; an order rewritten to its
    /// end; a producer's poses written as breaks; a free taken unchecked.
    pub(crate) faults: [bool; 4],
}

impl Records<'_> {
    /// The view whose overlay is being synchronized, or `None` for world looks.
    pub fn view(&self) -> Option<exact_game_core::ViewId> {
        self.scope
    }

    fn sized(&self, bytes: &[u8]) {
        if bytes.len() != self.payload || self.payload == 0 {
            crate::refusal::payload_size(self.producer, bytes.len(), self.payload);
        }
    }

    /// Refuses a token from any other renderer lifetime.
    fn renderer(&self, identity: u64) {
        if !self.faults[3] && identity != self.renderer {
            crate::refusal::foreign_renderer();
        }
    }

    /// Counts references to a live payload; refuses a freed allocation.
    fn held(&mut self, payload: PayloadId) -> u32 {
        self.renderer(payload.renderer);
        if self.faults[3] {
            return 0;
        }
        if payload.owner != self.owner {
            crate::refusal::foreign_payload();
        }
        let named = self
            .store
            .payloads
            .named(payload)
            .map(|named| named.values().sum());
        match named {
            Some(named) => named,
            None => crate::refusal::unheld_payload(self.producer, payload.index),
        }
    }

    /// As [`Records::held`], of a run of poses.
    fn run(&mut self, range: PoseRange) -> u32 {
        self.renderer(range.renderer);
        if self.faults[3] {
            return 0;
        }
        if range.owner != self.owner {
            crate::refusal::foreign_poses();
        }
        let named = self.poses.named(range).map(|named| named.values().sum());
        match named {
            Some(named) => named,
            None => crate::refusal::unheld_poses(self.producer, range.first),
        }
    }

    /// Allocates a payload record, the lowest free, and writes it. The producer
    /// holds it until it frees it; any number of its records may name it.
    ///
    /// # Panics
    /// When `bytes` is not the size the producer registered.
    pub fn payload(&mut self, bytes: &[u8]) -> PayloadId {
        self.sized(bytes);
        let (payload, marked) = self.store.payloads.take(bytes, self.owner, self.renderer);
        self.counters.bytes_uploaded += marked;
        self.counters.payloads_written += 1;
        #[cfg(debug_assertions)]
        {
            self.counters.payloads_live += 1;
        }
        payload
    }

    /// Allocates the lowest run of `len` contiguous, zeroed payload records.
    /// Refuses zero length or a producer that declared no payload size.
    pub fn payloads(&mut self, len: u32) -> PayloadId {
        if len == 0 || self.payload == 0 {
            crate::refusal::payload_run();
        }
        let run = self.store.payloads.allocate(len, self.owner, self.renderer);
        self.counters.bytes_uploaded +=
            self.store
                .payloads
                .mirror
                .write_run(run.index, len, |dst| dst.fill(0));
        self.counters.payloads_written += u64::from(len);
        #[cfg(debug_assertions)]
        {
            self.counters.payloads_live += 1;
        }
        run
    }

    /// Writes one record of a held run; refuses an offset outside it.
    pub fn payload_at(&mut self, run: PayloadId, at: u32, bytes: &[u8]) {
        self.sized(bytes);
        self.held(run);
        if at >= run.len {
            crate::refusal::payload_offset(at, run.len);
        }
        self.counters.bytes_uploaded += self.store.payloads.mirror.set(run.index + at, bytes);
        self.counters.payloads_written += 1;
        if let Some(users) = self.store.payloads.named(run) {
            self.shared.extend(users.keys());
        }
    }

    /// Rewrites a payload record: every record that names it is drawn with it,
    /// in every view.
    ///
    /// # Panics
    /// When the payload was freed.
    pub fn update_payload(&mut self, payload: PayloadId, bytes: &[u8]) {
        self.sized(bytes);
        self.held(payload);
        self.counters.bytes_uploaded += self.store.payloads.mirror.set(payload.index, bytes);
        self.counters.payloads_written += 1;
        if let Some(users) = self.store.payloads.named(payload) {
            self.shared.extend(users.keys());
        }
    }

    /// Frees a whole payload allocation, once the records that named it are removed or
    /// name another.
    ///
    /// # Panics
    /// When a record still names it, or it was freed already; nothing changes.
    pub fn free_payload(&mut self, payload: PayloadId) {
        if !self.faults[3] {
            let named = self.held(payload);
            if named != 0 {
                crate::refusal::live_payload(self.producer, payload.index, named);
            }
        }
        #[cfg(debug_assertions)]
        let live = self.store.payloads.named(payload).is_some();
        self.store.payloads.give(payload);
        #[cfg(debug_assertions)]
        {
            self.counters.payloads_live -= u64::from(live);
        }
    }

    /// The record of `part` of `owner`, if it has one.
    pub fn record(&self, owner: &Owner, part: u32) -> Option<Record> {
        self.store.get(&(self.scope, owner.clone(), part))
    }

    /// Makes the record of `part` of `owner` what `draw` says, adding it when the
    /// owner has none.
    ///
    /// # Panics
    /// When `draw` names a payload or a run of poses the producer does not hold,
    /// a clip, or the sort key `u64::MAX`.
    pub fn set(&mut self, owner: &Owner, part: u32, mut draw: Draw) {
        if u16::try_from(part).is_err() {
            crate::refusal::part_limit();
        }
        if let Some(payload) = draw.payload {
            self.held(payload);
        }
        if let Some(run) = draw.poses {
            self.run(run);
        }
        if draw.clip != 0 {
            crate::refusal::clip_unsupported(self.producer);
        }
        if draw.sort == u64::MAX {
            crate::refusal::sort_max(self.producer);
        }
        if self.faults[0] {
            draw.sort = 0;
        }
        if draw.ordered_by_pose && !self.store.has_pose_order {
            crate::refusal::pose_rule();
        }
        let key = (self.scope, owner.clone(), part);
        let marked = self.store.set(key, &draw, self.poses, self.faults[1]);
        self.counters.bytes_uploaded += marked;
        self.counters.records_written += 1;
    }

    /// Removes the record of `part` of `owner`, and returns it, so its producer
    /// can free what it named.
    pub fn remove(&mut self, owner: &Owner, part: u32) -> Option<Record> {
        let key = (self.scope, owner.clone(), part);
        let (record, marked) = self.store.remove(&key, self.poses, self.faults[1])?;
        self.counters.bytes_uploaded += marked;
        self.counters.records_removed += 1;
        Some(record)
    }

    /// Allocates a run of `len` pose slots, the lowest that fits. Each holds the
    /// identity until it is written.
    pub fn poses(&mut self, len: u32) -> PoseRange {
        if len == 0 {
            crate::refusal::empty_poses(self.producer);
        }
        self.poses.take_run(len, self.owner, self.renderer)
    }

    /// Writes slot `at` of a run at the tick now. The slot's pose at the tick
    /// before stays, so a frame mixes the two; its first pose is in both.
    ///
    /// # Panics
    /// When `at` is past the run, or the run was freed.
    pub fn pose(&mut self, range: PoseRange, at: u32, pose: &Pose) {
        self.run(range);
        if at >= range.len {
            crate::refusal::pose_slot(self.producer, at, range.len);
        }
        let marked = self.poses.write(range.first + at, pose, self.faults[2]);
        self.counters.bytes_uploaded += marked;
        if let Some(users) = self.poses.named(range) {
            self.shared.extend(users.keys());
        }
    }

    /// Frees a run, once the records that named it ([`Draw::poses`]) are removed
    /// or name another.
    ///
    /// # Panics
    /// When a record still names it, or it was freed already; nothing changes.
    pub fn free_poses(&mut self, range: PoseRange) {
        if !self.faults[3] {
            let named = self.run(range);
            if named != 0 {
                crate::refusal::live_poses(self.producer, range.first, named);
            }
        }
        self.poses.give_run(range);
    }

    /// Rewrites vertices of a geometry, from vertex `first`.
    ///
    /// # Panics
    /// When `bytes` is not whole vertices, or runs past the geometry's end.
    pub fn vertices(&mut self, geometry: GeometryId, first: u32, bytes: &[u8]) {
        self.renderer(geometry.2);
        if !self.faults[3] && geometry.1 != self.owner {
            crate::refusal::foreign_geometry();
        }
        let vertices = &mut self.geometry[geometry.0 as usize].vertices;
        let stride = vertices.stride();
        let count = (bytes.len() / stride) as u32;
        if !bytes.len().is_multiple_of(stride) || first + count > vertices.len() {
            crate::refusal::vertices_range(self.producer, bytes.len(), first, vertices.len());
        }
        for (at, vertex) in bytes.chunks_exact(stride).enumerate() {
            self.counters.bytes_uploaded += vertices.set(first + at as u32, vertex);
        }
        // Each view whose last frame drew the geometry from the world scope
        // wakes, as an overlay that drew it does; a view that never drew it sleeps.
        let drawn = |scope| self.store.len(scope) > 0;
        if drawn(None) {
            crate::records::wake_world(self.world_views, (self.owner, geometry.0), self.shared);
        }
        let geometry = &self.geometry[geometry.0 as usize];
        let overlays = geometry.scopes.iter().filter(|scope| drawn(scope.0));
        self.shared.extend(overlays);
    }
}

/// A frame of a lit view, as [`Producer::fit`] is given it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct FrameAt {
    pub view: ViewId,
    /// The camera the view draws with at this frame: its pose and its lens
    /// between the last two ticks at the frame's phase.
    pub camera: exact_game_core::Camera,
    /// The view's size in pixels.
    pub pixels: [u32; 2],
    /// The presented tick whose preceding interval `phase` measures.
    pub tick: exact_game_core::Tick,
    pub phase: f32,
}

/// Where [`Producer::fit`] writes the camera of each depth pass it declared.
pub struct Fitted<'a> {
    pub(crate) cameras: &'a mut [Option<[f32; 16]>],
}

impl Fitted<'_> {
    /// Draws the depth pass declared `n`th from `matrix`: world to clip space,
    /// column by column, depth reversed (1 nearest).
    pub fn camera(&mut self, n: usize, matrix: [f32; 16]) {
        self.cameras[n] = Some(matrix);
    }
}
