use exact_gpu_device::VertexFormat;
use std::borrow::Cow;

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

/// Ordered post-opaque overlay slots scheduled before `Post` effects (LLP 1208).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlaySlot {
    Decals = 0,
    Water = 1,
    Plumes = 2,
}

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
    /// Whether it draws into a [`crate::LINEAR_FORMAT`] target rather than one of
    /// [`crate::TARGET_FORMAT`].
    pub linear: bool,
    /// Whether back-facing triangles are discarded.
    pub cull_back: bool,
    /// Whether front-facing triangles are discarded.
    pub cull_front: bool,
    /// Forces single-sample attachment compatibility on post-opaque overlay passes.
    pub single_sample: bool,
    /// Draws without a depth attachment on color-only overlay passes.
    pub color_only: bool,
    /// The depth bias it writes with: a constant, and a slope scale's bits.
    pub(crate) bias: (i32, u32),
    /// Whether its batches are drawn in a pass's blended phase
    /// ([`Pipeline::back_to_front`]).
    pub(crate) back_to_front: bool,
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
            single_sample: false,
            color_only: false,
            bias: (0, 0),
            back_to_front: false,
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
    /// producer that has one declares the phase ([`crate::Registrar::back_to_front`]);
    /// a frame not of a schedule draws its batches in their order.
    pub fn back_to_front(mut self) -> Pipeline {
        self.back_to_front = true;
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

    /// Discards front faces (used by projected volume decals).
    pub fn cull_front(mut self) -> Self {
        self.cull_front = true;
        self
    }

    /// Forces 1x sample count even when the renderer uses 4x MSAA on the main scene.
    pub fn single_sample(mut self) -> Self {
        self.single_sample = true;
        self
    }

    /// Declares that this pipeline draws into a color-only pass with no depth attachment.
    pub fn color_only(mut self) -> Self {
        self.color_only = true;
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

    /// Samples the texture a schedule names `texture`, at `binding` of
    /// [`INPUT_GROUP`]. A pass it is drawn in declares that it reads the texture.
    pub fn samples(mut self, binding: u32, texture: &'static str, kind: Sampled) -> Pipeline {
        self.samples.push((binding, texture, kind));
        self
    }
}
