//! Producer registration: what a capability declares once when added to a renderer.

use super::{Array, GeometryId, Pipeline, PipelineId, Registered, Role};
use crate::gpu::{Gpu, Image};
use crate::pixel::{install_pixel, PixelConfig, UniformWrite};
use crate::records::Geometry;
use exact_game_core::math::Pose;
use exact_game_core::Look;
use exact_gpu_device::{Format, VertexFormat};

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
    #[cfg(not(exact_baked_shaders))]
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
    #[inline]
    pub fn texture(&mut self, binding: u32, size: [u32; 2], rgba: Vec<u8>) {
        self.registered.textures.push(Image {
            binding,
            size,
            rgba,
            levels: 1,
            make: Gpu::immutable::<false>,
        });
    }

    /// An immutable `texture_2d<f32>` in the same RGBA8 format as [`Self::texture`].
    /// Supply tightly packed rows, top first, for each level starting at `size`.
    /// Each side halves, rounding down to at least one. The chain may stop early.
    /// The renderer keeps the pixels and uploads them once per device generation.
    ///
    /// # Panics
    /// If a side is zero, the chain is empty or extends past 1×1, a level has
    /// the wrong byte length, or the chain exceeds the frame's 32-bit byte range.
    #[inline(never)]
    pub fn mip_texture(&mut self, binding: u32, size: [u32; 2], levels: Vec<Vec<u8>>) {
        let refuse =
            || -> ! { crate::refusal::mip_texture(binding, size[0], size[1], levels.len()) };
        let max_levels = u32::BITS - size[0].max(size[1]).leading_zeros();
        if size.contains(&0) || levels.is_empty() || levels.len() > max_levels as usize {
            refuse();
        }
        let mut total = 0;
        let mut extent = size;
        for rgba in &levels {
            let [width, height] = extent;
            let Some(bytes) = width.checked_mul(4).and_then(|row| row.checked_mul(height)) else {
                refuse();
            };
            if bytes as usize != rgba.len() || !Image::fits(total, rgba.len()) {
                refuse();
            }
            total += rgba.len();
            extent = super::next_mip(extent);
        }
        let count = levels.len() as u32;
        let mut levels = levels.into_iter();
        let mut rgba = levels.next().unwrap();
        rgba.reserve_exact(total - rgba.len());
        for level in levels {
            rgba.extend_from_slice(&level);
        }
        self.registered.textures.push(Image {
            binding,
            size,
            rgba,
            levels: count,
            make: Gpu::immutable::<true>,
        });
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

    /// Vertices of a layout, and the indices that draw them, or `None` to draw
    /// them in order. The triangle list uses 16-bit indices when every index
    /// fits, including 65,535. Larger indices use 32 bits. Upload padding is
    /// outside the drawable range.
    ///
    /// Geometry lives with its producer. The counts are fixed, and
    /// [`Records::vertices`] rewrites a range without changing the id.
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
        let targets: [([u32; 2], bool); crate::MAX_READS] = [(size, false); crate::MAX_READS];
        self.depth_targets(names, &targets[..names.len()]);
    }

    /// Declares per-target depth passes (`<= crate::MAX_READS`), each with its own
    /// pixel extent and whether it is rasterized as variable per-frame tiles (`0..=64`)
    /// via [`Fitted::push_tile`]. Non-tiled targets must precede tiled targets.
    pub fn depth_targets(&mut self, names: &'static [&'static str], targets: &[([u32; 2], bool)]) {
        self.registered.depth = Some(crate::depth_fit::DepthTargets::new(names, targets));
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

    /// Enables producer-owned clip rectangles (`Records::alloc_clip`, `update_clip`, `free_clip`).
    pub fn clipping(&mut self) {
        self.registered.clipping = Some(&crate::clip::HOOKS);
    }

    /// Declares that this producer's view-local records compose the frame's post
    /// passes, in record order. A renderer accepts at most one such producer.
    pub fn post(&mut self) {
        self.registered.post = Some(&crate::post::HOOKS);
        self.passes(&["post"]);
    }
}
