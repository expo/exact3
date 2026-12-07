//! The producer that draws solids, and the payloads its shader reads.
//!
//! Every payload is 128 bytes, eight `vec4f` slots. A material's: base colour and
//! alpha; emissive and metallic; roughness, the cut-out threshold and whether it
//! declines the sun's shadow; the rest free.
//! The world's lights: toward the sun and its illuminance; the sun's colour and
//! its disc's radius; toward the fill and its illuminance; the fill's colour;
//! zenith and the ambient scale; horizon and the fog's density; ground and the
//! fog's falloff; the fog's base height. The lights' payload is the first the
//! producer allocates, so the shader reads it at index 0.
//!
//! A solid's record: its material's payload or its own; word 0 reserved, zero,
//! for the lanes after this one; word 1 its shape (the low 24 bits) and whether
//! its payload is its own ([`OWN`]).

use crate::cascade::{Parts, NAMES};
use crate::panes::Panes;
use crate::shapes::{Shape, LAYOUT};
use crate::{AlphaMode, Environment, Fill, Material, MaterialId, Override, Shadows, ShapeId};
use crate::{Solid, Sun};
use exact_game_core::data::Replaced;
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::{Camera, Look, Owner, ViewId};
use exact_game_render_core::{
    Batch, Changes, Draw, Filter, Fitted, FrameAt, GeometryId, Pass, PassTarget, PayloadId,
    Pipeline, PipelineId, Placed, Posed, Producer, Records, Registrar, Reported, Role,
    VertexFormat, ViewMath,
};

#[path = "culling.rs"]
mod culling;
#[path = "shape_order.rs"]
mod shape_order;
use shape_order::ShapeOrder;

#[path = "encode.rs"]
mod encode_mod;
use encode_mod::{bytes, check, check_environment, check_fill, check_sun, encode, PAYLOAD};

#[path = "models.rs"]
pub(crate) mod models;

const WGSL: &str = crate::text::shader!("lit.wgsl");
/// The sort key's top byte: what draws a record. Classes 0 to 31 are solids (bit
/// 0 double-sided, bit 1 cut-out, bit 2 [`MIRRORED`], bit 3 [`NO_CAST`], bit 4
/// [`BLENDED`]); the sky's record, which names the lights' payload, is class 32.
const SKY: u64 = 32;
/// The class bit of a solid whose material casts no shadow.
const NO_CAST: u64 = 8;
/// The class bit of a blended solid, drawn in the blended phase.
const BLENDED: u64 = 16;
/// The class bit of a solid whose owner's pose reverses handedness. Such a solid
/// is drawn from its shape's triangles with their order reversed, so its fronts
/// stay counter-clockwise on the screen: culling, `front_facing` and the normal
/// agree in every pass that draws it ([`Solids::draw`] picks the triangles for a
/// class, colour and depth alike).
const MIRRORED: u64 = 4;
/// An owner's parts the producer's records are: a solid's, and past a model's
/// (1 to [`MODEL_PARTS`]), its stand-in's, a lamp's, a spot's and the sky's.
const SOLID_PART: u32 = 0;
const STAND_PART: u32 = 65532;
pub(crate) const LAMP_PART: u32 = 65533;
pub(crate) const SPOT_PART: u32 = 65534;
const SKY_PART: u32 = 65535;
#[doc(hidden)]
pub const RESERVED_PARTS: [u32; 5] = [SOLID_PART, STAND_PART, LAMP_PART, SPOT_PART, SKY_PART];
/// The most parts a model has (LLP 1183.007).
pub const MODEL_PARTS: u32 = 256;
/// Word 1's bit for a solid whose payload is its own, not its material's.
const OWN: u32 = 1 << 31;
/// Word 1's bits that hold the shape.
const SHAPE: u32 = (1 << 24) - 1;
/// How far from one a normal's length may be.
const UNIT: f32 = 1e-3;

/// The handedness rule, run by the core whenever a solid's owner moves: the
/// solid is in a [`MIRRORED`] class while its pose's scale has an odd number of
/// negative components.
fn handed(sort: u64, pose: &Pose) -> u64 {
    sort & !(MIRRORED << 56) | (mirrors(pose.scale) as u64 * MIRRORED) << 56
}

/// Whether a scale reverses handedness: an odd count of negative components.
fn mirrors(s: Vec3) -> bool {
    (s.x < 0.0) ^ (s.y < 0.0) ^ (s.z < 0.0)
}

// Expanding the rule preserves the rigid producer's delivery body.
macro_rules! drawn_scale {
    ($pose:ident, $before:ident, $now:ident, $($after:tt)*) => {
        if mirrors($before.scale) != mirrors($now.scale) {
            $pose.scale = $now.scale;
            $($after)*
        }
    };
}

/// The scale follows the current winding class across a handedness break.
#[inline(always)]
pub(crate) fn drawn_pose(mut pose: Pose, before: Pose, now: Pose) -> Pose {
    drawn_scale!(pose, before, now,);
    pose
}

/// The rule a seed puts in its place: every solid is drawn as unmirrored.
fn unhanded(sort: u64, _: &Pose) -> u64 {
    sort & !(MIRRORED << 56)
}

/// A behaviour broken on purpose, for a check to refuse.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolidsFault {
    /// Every material's payload is written again at each sync, and the producer
    /// asks for every moved pose so that it syncs.
    RewriteEachSync,
    /// The sun's light is encoded before its colour multiplies it.
    ColourAfterEncoding,
    /// Diffuse light is not divided by pi.
    DiffuseWithoutPi,
    /// A metal reflects as a dielectric does.
    MetalAsDielectric,
    /// An override is written into its material's shared payload.
    OverrideShared,
    /// Back faces are culled whatever the material says.
    CullAlways,
    /// Fog is as thick at every height.
    FogIgnoresHeight,
    /// The sky turns from the horizon in proportion to height.
    SkyLinear,
    /// A changed light leaves the lights' payload as it was.
    LightsUnwritten,
    /// Diffuse light is not weighted by what the surface does not reflect.
    DiffuseUnattenuated,
    /// The sky's glossy light is weighted by F0 alone, with no split-sum fit.
    GlossyUnfitted,
    /// A mirrored owner's solid is drawn as an unmirrored one is.
    HandednessIgnored,
    /// Fog is applied only under a perspective lens.
    FogPerspectiveOnly,
    /// Word 0 of each solid's record is written with a value no shader may read.
    WordZeroScribbled,
    /// Whether a solid's payload is its own is found by reading every material.
    OwnershipScanned,
    /// A material's shared payload is allocated at its first use without an
    /// override.
    SharedAtPlainUse,
    /// A light's values are checked after its record and state change, and the
    /// lights' payload is allocated before any is checked.
    LightsCheckedLate,
    /// A normal is divided by its pose's scale.
    NormalOverScale,
    /// A solid whose scale changes handedness is drawn between ticks at the
    /// mixed pose.
    FlipInterpolated,
    /// The direct term takes a view's cosine as 0.1 where it is less.
    GrazingFloor,
    /// The glossy pair's terms are each held at zero alone, not the whole to
    /// one and the added term to the whole.
    PairClampedApart,
    /// The glossy pair is the one fitted to n·v 0.02 alone, its terms each
    /// held at zero.
    PairToOldEdge,
    /// A solid whose scale changes handedness is drawn and reported between
    /// ticks at the later tick's whole pose.
    FlipWhole,
    /// A cascade is fitted where the camera is, not at whole texels.
    CascadeUnsnapped,
    /// A cascade reaches no farther toward the sun than its sphere.
    CascadeAtTheView,
    /// A cascade's box is its sphere's, a half percent wider, at every size.
    CascadeFixedPadding,
    /// A point is read from the cascades after the finest: what a seam steps
    /// to.
    FinestSkipped,
    /// A cut-out is drawn whole into depth.
    CutOutWholeInDepth,
    /// A blended solid is drawn into the cascades.
    PaneCasts,
    /// The cascades are fitted again at every frame.
    RefitEachFrame,
    /// A forgotten view's fit is kept.
    FitsKept,
    /// A cascade's casters are drawn with no depth bias.
    CastersUnbiased,
    /// The cascades are read through a comparison that does not filter.
    ShadowUnfiltered,
    /// A receiver is compared where it is, not moved out along its normal.
    ReceiverUnmoved,
    /// A material that declines to cast is drawn into the cascades.
    DeclinedCasts,
    /// A material that declines the sun's shadow receives it.
    DeclinedReceives,
    /// A move that turns an owner's handedness leaves its model counted in the
    /// winding it was drawn in.
    TurnsUncounted,
    /// A model's stand-ins are drawn after it has arrived.
    StandInKept,
    /// The placeholder is drawn under a stand-in.
    PlaceholderUnderStandIn,
    /// The parts of an owner whose stand-in was written are not drawn once
    /// its model has arrived.
    StoodUndrawn,
    /// A stand-in drawn is not in the look report.
    StandInUnreported,
    /// A model not arrived draws no placeholder for an owner with no stand-in.
    StoodWithoutStandIn,
    /// An override's metallic and roughness are not read.
    MetalUnread,
    /// A model's stand-in is the record of its owner's spot.
    StandInOnSpot,
    /// A model's parts are given a batch of each class and winding, whoever
    /// draws in them.
    EmptyBatches,
    /// A glow is drawn at the start of its displayed tick whatever the phase.
    GlowPhaseIgnored,
    /// A glow's displayed tick is read as its low word alone: a 32-bit tick.
    GlowTickLow,
    /// Pipelines are created eagerly on the first frame instead of lazily on first draw.
    EagerPipelines,
}

/// A shape as it is drawn: where its indices, as given and reversed, and its
/// vertices start among every shape's, how many indices it has, and its box.
struct Held {
    first_index: u32,
    reversed: u32,
    count: u32,
    base_vertex: i32,
    bounds: (Vec3, Vec3),
}

/// What it registered.
struct Drawn {
    /// Pipelines by kind: opaque, opaque double-sided, cut-out, cut-out
    /// double-sided, a pane, a pane double-sided; depth's the first four.
    pipelines: Vec<PipelineId>,
    /// Where each run of kinds starts: colour's first four, depth's and the
    /// panes'; without the sun's shadow, and in the cascades and reading them.
    at: [[usize; 3]; 2],
    sky: PipelineId,
    solids: GeometryId,
    triangle: GeometryId,
    /// The handedness rule the core runs, and sync with it.
    rule: fn(u64, &Pose) -> u64,
    /// Bit `c` for each class `c` a material is in, mirrored or not: the only
    /// classes drawn, and their mirrored ones.
    classes: u32,
}

/// What a view's cascades were last fitted to, and the fit.
struct Fit {
    view: ViewId,
    to: (Camera, [u32; 2], Vec3),
    matrices: Option<[[f32; 16]; 3]>,
}

/// The producer that draws [`Solid`] looks under the world's [`Sun`], [`Fill`]
/// and [`Environment`].
pub struct Solids<M: models::Mode = ()> {
    shape_order: Box<dyn ShapeOrder>,
    pub(crate) lamps: Option<(crate::lamps::Lamps, &'static crate::lamps::Hooks)>,
    /// The glows, once told it draws them.
    glows: Option<Box<dyn crate::glow::Glowing>>,
    effects: Option<crate::effects::Effects>,
    ibl: Option<crate::ibl::Ibl>,
    models: Option<(models::Attached<M>, &'static models::Hooks<M>)>,
    shapes: Vec<(Shape, Held)>,
    materials: Vec<(Material, Option<PayloadId>)>,
    drawn: Option<Drawn>,
    /// The lights' payload, once the first sync allocated it.
    light: Option<PayloadId>,
    sun: Option<(Owner, Sun)>,
    fill: Option<(Owner, Fill)>,
    environment: Option<(Owner, Environment)>,
    /// Gradient scale (`2^mip_lod_bias`) applied to model texture sampling (`1.0` = no bias).
    mip_grad_scale: f32,
    /// Max anisotropic filtering clamp (`1..=16`) for model texture samplers (`1` = isotropic).
    pub(crate) anisotropy: u8,
    /// The cascades, and what draws them.
    shadows: Option<(Shadows, &'static Parts<M>)>,
    /// What draws panes, once told it draws them.
    panes: Option<&'static Panes<M>>,
    fits: Vec<Fit>,
    fitted: u64,
    faults: u64,
    /// Material rows read to sync changed solids.
    visits: u64,
}

impl Default for Solids {
    fn default() -> Solids {
        Solids::new()
    }
}

impl Solids {
    /// A producer with no shape and no material.
    pub fn new() -> Solids {
        Solids {
            shape_order: Box::new(()),
            lamps: None,
            glows: None,
            effects: None,
            ibl: None,
            models: None,
            shapes: Vec::new(),
            materials: Vec::new(),
            drawn: None,
            light: None,
            sun: None,
            fill: None,
            environment: None,
            mip_grad_scale: 1.0,
            anisotropy: 1,
            shadows: None,
            panes: None,
            fits: Vec::new(),
            fitted: 0,
            faults: 0,
            visits: 0,
        }
    }
}

impl<M: models::Mode> Solids<M> {
    pub(crate) fn unregistered(&self, what: &str, id: u32) {
        assert!(
            self.drawn.is_none(),
            "{what} {id} is given to a producer a renderer has: give every {what} first"
        );
    }
}

macro_rules! solids {
    ($mode:ty, $parts:path, $panes:path; $($generic:tt)*) => {
impl $($generic)* Solids<$mode> {
    /// Cascades fitted: each a view's at a frame whose camera, view size or sun
    /// differed from its last.
    #[doc(hidden)]
    pub fn fitted(&self) -> u64 {
        self.fitted
    }

    /// Gives the producer the sun's cascades, before it is added to a renderer.
    ///
    /// # Panics
    /// When the producer is in a renderer already, or the cascades are not one
    /// to three, of a side of 16 texels or more, reaching a positive distance.
    pub fn shadows(&mut self, shadows: Shadows) {
        self.unregistered("shadows", 0);
        assert!(
            (1..=3).contains(&shadows.cascades)
                && shadows.size >= 16
                && shadows.distance.is_finite()
                && shadows.distance > 0.0,
            "A-shadow-cascades"
        );
        self.shadows = Some((shadows, &$parts));
    }

    /// Lets the producer draw panes, before it is added to a renderer: solids of
    /// a blended material ([`AlphaMode::Blended`]), in the view's blended phase.
    /// A producer not told refuses a blended material; it links neither.
    ///
    /// # Panics
    /// When the producer is in a renderer already.
    pub fn panes(&mut self) {
        self.unregistered("panes", 0);
        self.panes = Some(&$panes);
    }

    /// Lets the producer draw [`crate::Glow`]s, before it is added to a renderer:
    /// a solid's emission that follows a track, which its shader evaluates at
    /// each frame. A producer not told draws none and links none of it.
    ///
    /// # Panics
    /// When the producer is in a renderer already.
    pub fn glows(&mut self) {
        self.unregistered("glows", 0);
        self.glows = Some(crate::glow::glows());
    }

    /// Enables GPU growth tracks, wind sway, animated surface FX, dithered opacity,
    /// world-space grid, clearcoat, Fresnel rim, linear fog, and dusk horizon glow.
    pub fn effects(&mut self) {
        self.unregistered("effects", 0);
        self.effects
            .get_or_insert_with(crate::effects::Effects::default);
    }

    /// Enables backlit foliage subsurface translucency ([`crate::ModelLook::translucency`]),
    /// automatically enabling [`Self::effects`] if not already enabled.
    pub fn translucency(&mut self) {
        self.unregistered("translucency", 0);
        self.effects
            .get_or_insert_with(crate::effects::Effects::default)
            .enable_translucency();
    }

    /// Controls whether [`Self::effects`] emits per-fragment Bayer dither `discard`
    /// inside opaque lit fragment shaders (default `true`).
    ///
    /// Disabling dither discard (`false`) omits `discard` from `lit_shade`, allowing
    /// tile-based GPUs (such as Apple Silicon TBDR) to retain hardware Hidden Surface
    /// Removal (HSR) and early-Z rejection on opaque pipelines while keeping wind sway,
    /// surface FX, clearcoat, rim lighting, translucency, and linear fog.
    pub fn dither_discard(&mut self, enabled: bool) {
        self.unregistered("dither_discard", 0);
        self.effects
            .get_or_insert_with(crate::effects::Effects::default)
            .set_dither_discard(enabled);
    }

    /// Enables image-based lighting from an HDRI [`crate::EnvironmentMap`].
    /// Panics if already registered or `map` is invalid.
    pub fn ibl(&mut self, map: crate::EnvironmentMap) {
        self.unregistered("ibl", 0);
        self.ibl = Some(crate::ibl::Ibl::new(map));
    }

    /// Applies a negative mip LOD bias (in `-4.0..=0.0`) to model texture sampling.
    /// Panics if already registered or `bias` is outside `-4.0..=0.0`.
    pub fn mip_lod_bias(&mut self, bias: f32) {
        self.unregistered("mip_lod_bias", 0);
        assert!(
            bias.is_finite() && (-4.0..=0.0).contains(&bias),
            "mip_lod_bias must be finite and in -4.0..=0.0"
        );
        self.mip_grad_scale = exact_game_core::math::powf(2.0, bias);
    }

    /// The cascades, and what draws them, when given.
    pub(crate) fn shadowed(&self) -> Option<(Shadows, &'static Parts<$mode>)> {
        self.shadows
    }

    /// Views whose cascades the producer keeps a fit of.
    #[doc(hidden)]
    pub fn kept(&self) -> usize {
        self.fits.len()
    }

    /// Drops a forgotten view's fit.
    pub(crate) fn forget_fit(&mut self, view: ViewId) {
        if !self.fault(SolidsFault::FitsKept) {
            self.fits.retain(|fit| fit.view != view);
        }
    }

    /// Fits the cascades to a view's camera at a frame, when the sun casts.
    pub(crate) fn fit_cascades(&mut self, at: &FrameAt, out: &mut Fitted<'_>) {
        let Some((shadows, _)) = self.shadows else {
            return;
        };
        let Some((_, sun)) = self.sun.as_ref().filter(|(_, sun)| sun.shadows) else {
            return;
        };
        let to = (at.camera, at.pixels, (-sun.direction).normalize_or_zero());
        let seeds = (
            !self.fault(SolidsFault::CascadeUnsnapped),
            !self.fault(SolidsFault::CascadeAtTheView),
            !self.fault(SolidsFault::CascadeFixedPadding),
        );
        let again = self.fault(SolidsFault::RefitEachFrame);
        let fit = match self.fits.iter().position(|fit| fit.view == at.view) {
            Some(n) => &mut self.fits[n],
            None => {
                self.fits.push(Fit {
                    view: at.view,
                    to,
                    matrices: None,
                });
                self.fitted += 1;
                let fit = self.fits.last_mut().expect("pushed");
                let aspect = at.pixels[0] as f32 / at.pixels[1] as f32;
                fit.matrices = crate::cascade::fit(&at.camera, aspect, to.2, &shadows, seeds);
                fit
            }
        };
        if fit.to != to || again {
            let aspect = at.pixels[0] as f32 / at.pixels[1] as f32;
            fit.matrices = crate::cascade::fit(&at.camera, aspect, to.2, &shadows, seeds);
            fit.to = to;
            self.fitted += 1;
        }
        for (n, matrix) in fit
            .matrices
            .iter()
            .flatten()
            .take(shadows.cascades as usize)
            .enumerate()
        {
            out.camera(n, *matrix);
        }
    }

    /// Material rows read to sync changed solids.
    #[doc(hidden)]
    pub fn visits(&self) -> u64 {
        self.visits
    }

    /// Gives the producer a shape, before it is added to a renderer. Shapes are
    /// numbered from zero in the order given.
    ///
    /// # Panics
    /// When the producer is in a renderer already, the shape has no triangle, an
    /// index is past its vertices, its indices are not whole triangles, a
    /// position or normal is not finite, or a normal's length is not one within
    /// a thousandth.
    pub fn shape(&mut self, shape: Shape) -> ShapeId {
        let id = self.shapes.len() as u32;
        self.unregistered("shape", id);
        assert!(
            id < 1 << 24,
            "shape {id} is past the 2^24 a producer draws: share shapes"
        );
        let vertices = shape.vertices.len() as u32;
        assert!(
            !shape.indices.is_empty() && shape.indices.len().is_multiple_of(3),
            "shape {id} has {} indices: give whole triangles, at least one",
            shape.indices.len()
        );
        assert!(
            shape.indices.iter().all(|index| *index < vertices),
            "shape {id} has an index past its {vertices} vertices: index the vertices given"
        );
        let finite = |v: Vec3| v.x.is_finite() && v.y.is_finite() && v.z.is_finite();
        assert!(
            shape
                .vertices
                .iter()
                .all(|v| finite(v.position) && finite(v.normal)),
            "shape {id} has a position or a normal that is not finite: give finite ones"
        );
        let (low, high) = ((1.0 - UNIT) * (1.0 - UNIT), (1.0 + UNIT) * (1.0 + UNIT));
        for (n, vertex) in shape.vertices.iter().enumerate() {
            let length = vertex.normal.length_squared();
            assert!(
                low <= length && length <= high,
                "shape {id}'s vertex {n} has a normal not of unit length (to a thousandth): \
                 give unit normals"
            );
        }
        let (indices, vertices) = self.shapes.iter().fold((0, 0), |(i, v), (shape, _)| {
            (i + shape.indices.len(), v + shape.vertices.len())
        });
        let held = Held {
            first_index: indices as u32,
            reversed: 0,
            count: shape.indices.len() as u32,
            base_vertex: vertices as i32,
            bounds: shape.bounds(),
        };
        self.shapes.push((shape, held));
        ShapeId(id)
    }

    /// Gives the producer a material, before it is added to a renderer.
    ///
    /// # Panics
    /// When the producer is in a renderer already, or a parameter is outside its
    /// range or not finite.
    pub fn material(&mut self, material: Material) -> MaterialId {
        let id = self.materials.len() as u32;
        self.unregistered("material", id);
        let cutoff = match material.alpha {
            AlphaMode::CutOut(cutoff) => cutoff,
            _ => 0.0,
        };
        check(&material, cutoff);
        self.materials.push((material, None));
        MaterialId(id)
    }

    /// Breaks a behaviour on purpose, for a check to refuse. A release build
    /// breaks nothing.
    #[doc(hidden)]
    pub fn inject(&mut self, fault: SolidsFault) {
        self.faults |= 1 << fault as u64;
    }

    /// Marks a pipeline lazy unless `SolidsFault::EagerPipelines` is seeded.
    fn lazy(&self, pipeline: Pipeline) -> Pipeline {
        match self.fault(SolidsFault::EagerPipelines) {
            true => pipeline,
            false => pipeline.lazy(),
        }
    }

    /// A colour pipeline of a kind, drawing with the fragment stage `entry`.
    /// The default opaque pipeline (`kind == 0`, `"lit_opaque"`) stays eager so each
    /// vertex layout (`shapes`, `models`) appears on frame 0 for shader baking; all
    /// other variants compile lazily on first draw.
    pub(crate) fn colour(&self, kind: usize, entry: &'static str) -> Pipeline {
        let pipeline = Pipeline::new(Role::Color, "lit_vertex", &LAYOUT)
            .fragment(entry)
            .linear();
        let pipeline = match kind == 0 && entry == "lit_opaque" {
            true => pipeline,
            false => self.lazy(pipeline),
        };
        self.face_cull(pipeline, kind)
    }

    /// A depth-only pipeline of one of the first four kinds: a cut-out's
    /// discards where its colour pipeline does.
    pub(crate) fn depth(&self, kind: usize) -> Pipeline {
        let mut pipeline = Pipeline::new(Role::DepthOnly, "lit_vertex", &LAYOUT);
        if kind >= 2 && !self.fault(SolidsFault::CutOutWholeInDepth) {
            pipeline = pipeline.fragment("lit_cutout_depth");
        }
        self.face_cull(self.lazy(pipeline), kind)
    }

    /// A pipeline of a kind that culls its back faces unless the kind is
    /// double-sided.
    fn face_cull(&self, pipeline: Pipeline, kind: usize) -> Pipeline {
        match kind & 1 == 1 && !self.fault(SolidsFault::CullAlways) {
            true => pipeline,
            false => pipeline.cull_back(),
        }
    }

    pub(crate) fn fault(&self, fault: SolidsFault) -> bool {
        cfg!(debug_assertions) && self.faults & 1 << fault as u64 != 0
    }

    /// The shader text: the crate's, with each seeded fault's change made.
    fn text(&self) -> String {
        let mut text = WGSL.to_owned();
        if let Some((shadows, parts)) = self.shadows {
            (parts.text)(&mut text, shadows.cascades);
        }
        if let Some(panes) = self.panes {
            (panes.text)(&mut text, self.shadows.is_some());
        }
        if let Some((models, hooks)) = &self.models {
            (hooks.text)(models, &mut text);
            if self.mip_grad_scale != 1.0 {
                models::patch_mip_bias(&mut text);
            }
        }
        if let Some((lamps, hooks)) = &self.lamps {
            (hooks.text)(lamps, &mut text);
        }
        if let Some(glows) = &self.glows {
            glows.text(&mut text);
        }
        if let Some(effects) = &self.effects {
            effects.text(self.models.is_some(), &mut text);
        }
        if let Some(ibl) = &self.ibl {
            ibl.text(&mut text);
        }
        #[cfg(all(exact_3d_seed_host, target_arch = "wasm32"))]
        {
            text = text.replace("3.14159265;", "3.1415926;");
        }
        #[cfg(debug_assertions)]
        for (fault, from, to) in [
            (
                SolidsFault::GlowPhaseIgnored,
                "let p = f32(k.z) / 256.0;",
                "let p = 0.0;",
            ),
            (SolidsFault::GlowTickLow, "k.x, k.y, p", "k.x, 0u, p"),
            (
                SolidsFault::ColourAfterEncoding,
                "c += lit_direct(n, v, l[0].xyz, l[1].rgb * l[0].w, base, metallic, alpha) * sun;",
                "c += pow(lit_direct(n, v, l[0].xyz, vec3f(l[0].w), base, metallic, alpha), \
                 vec3f(1.0 / 2.4)) * l[1].rgb * sun;",
            ),
            (
                SolidsFault::DiffuseWithoutPi,
                "let diffuse = (1.0 - metallic) * into * base / LIT_PI;",
                "let diffuse = (1.0 - metallic) * into * base;",
            ),
            (
                SolidsFault::DiffuseUnattenuated,
                "let diffuse = (1.0 - metallic) * into * base / LIT_PI;",
                "let diffuse = (1.0 - metallic) * base / LIT_PI;",
            ),
            (
                SolidsFault::DiffuseUnattenuated,
                "let diffuse = (1.0 - metallic) * (1.0 - ed) * base",
                "let diffuse = (1.0 - metallic) * base",
            ),
            (
                SolidsFault::GlossyUnfitted,
                "let ambient = diffuse + glossy * (f0 * ab.x + ab.y);",
                "let ambient = diffuse + glossy * f0;",
            ),
            (
                SolidsFault::FogPerspectiveOnly,
                "c = mix(c, l[5].rgb, 1.0 - exp(-optical));",
                "c = mix(c, l[5].rgb, select(0.0, 1.0 - exp(-optical), e.w > 0.0));",
            ),
            (
                SolidsFault::FogIgnoresHeight,
                "optical = l[5].w * exp(-l[6].w * (eye.y - l[7].x)) * far * spread;",
                "optical = l[5].w * far;",
            ),
            (
                SolidsFault::SkyLinear,
                "return mix(l[5].rgb, l[4].rgb, sqrt(d.y));",
                "return mix(l[5].rgb, l[4].rgb, d.y);",
            ),
            (
                SolidsFault::MetalAsDielectric,
                "let f0 = mix(vec3f(0.04), base, metallic);",
                "let f0 = vec3f(0.04);",
            ),
            (
                SolidsFault::NormalOverScale,
                "normal * vec3f(s.y * s.z, s.x * s.z, s.x * s.y) * outward",
                "normal / s",
            ),
            (
                SolidsFault::DeclinedReceives,
                "if (lit_payloads[in.material].v[2].z != 0.0) {",
                "if (false) {",
            ),
            (
                SolidsFault::MetalUnread,
                "if ((flags & 12u) != 0u) {",
                "if (false) {",
            ),
            (
                SolidsFault::FinestSkipped,
                "for (var i = 0u; i < LIT_CASCADES; i++) {",
                "for (var i = 1u; i < LIT_CASCADES; i++) {",
            ),
            (
                SolidsFault::ReceiverUnmoved,
                "let lean = 1.5 + sqrt(1.0 - cosine * cosine);",
                "let lean = 0.0;",
            ),
            (
                SolidsFault::FlipInterpolated,
                "let pose = lit_pose(record.pose);",
                "let pose = exact_pose(record.pose);",
            ),
            (
                SolidsFault::GrazingFloor,
                "let nv = max(dot(n, v), 1e-4);",
                "let nv = max(dot(n, v), 0.1);",
            ),
            (
                SolidsFault::PairClampedApart,
                "let e = clamp(dot(r, LIT_E * p), 0.0, 1.0);",
                "let e = dot(r, LIT_E * p);",
            ),
            (
                SolidsFault::PairClampedApart,
                "let b = clamp(k * k * k * k * k * dot(r, LIT_B * p), 0.0, e);",
                "let b = max(k * k * k * k * k * dot(r, LIT_B * p), 0.0);",
            ),
            (
                SolidsFault::PairClampedApart,
                "return vec2f(e - b, b);",
                "return vec2f(max(e - b, 0.0), b);",
            ),
            (
                SolidsFault::PairToOldEdge,
                "let e = clamp(dot(r, LIT_E * p), 0.0, 1.0);",
                "let e = dot(r, LIT_E * p);",
            ),
            (
                SolidsFault::PairToOldEdge,
                "let b = clamp(k * k * k * k * k * dot(r, LIT_B * p), 0.0, e);",
                "let b = max(k * k * k * k * k * dot(r, LIT_B * p), 0.0);",
            ),
            (
                SolidsFault::PairToOldEdge,
                "return vec2f(e - b, b);",
                "return vec2f(max(e - b, 0.0), b);",
            ),
            (
                SolidsFault::PairToOldEdge,
                "const LIT_E = mat4x4f(",
                "const LIT_E = mat4x4f(1.46717, -1.93106, 2.69265, -1.28295, -3.38518, 12.88923, \
                 -17.44724, 5.78917, 5.48483, -20.65887, 23.68640, -5.97623, -2.53396, 9.03558, \
                 -5.40193, -2.75730); const LIT_E_FITTED = mat4x4f(",
            ),
            (
                SolidsFault::PairToOldEdge,
                "const LIT_B = mat4x4f(",
                "const LIT_B = mat4x4f(1.31251, -4.31749, 5.13868, -2.09535, -1.58067, 9.95377, \
                 -16.00008, 7.59229, 2.37555, -13.27417, 13.89978, -2.92677, -1.12609, 8.07251, \
                 -1.85354, -1.19942); const LIT_B_FITTED = mat4x4f(",
            ),
            (
                SolidsFault::FlipWhole,
                "pose.scale = s1;",
                "pose.scale = s1; let p = &exact_pose_now; \
                 pose.translation = vec3f((*p)[i * 10u], (*p)[i * 10u + 1u], (*p)[i * 10u + 2u]); \
                 pose.rotation = normalize(vec4f((*p)[i * 10u + 3u], (*p)[i * 10u + 4u], \
                 (*p)[i * 10u + 5u], (*p)[i * 10u + 6u]));",
            ),
        ] {
            if self.fault(fault) {
                assert!(text.contains(from), "the seed {fault:?} finds its line");
                text = text.replace(from, to);
            }
        }
        text
    }

    /// A solid's pose between two ticks as `lit_pose` draws it: mixed at the
    /// phase, with the later tick's scale where its handedness changed.
    fn drawn(&self, posed: &Posed<'_>) -> Pose {
        let (before, now) = posed.pair();
        let mut pose = posed.pose;
        drawn_scale!(pose, before, now, {
            if self.fault(SolidsFault::FlipWhole) {
                pose = now;
            }
        });
        pose
    }

    /// The bytes of the world's lights.
    pub(crate) fn lights(&self) -> [u8; PAYLOAD] {
        let mut slots = [0.0f32; PAYLOAD / 4];
        let toward = |direction: Vec3| (-direction).normalize_or_zero();
        if let Some((_, sun)) = &self.sun {
            let to = toward(sun.direction);
            slots[0..4].copy_from_slice(&[to.x, to.y, to.z, sun.illuminance]);
            slots[4..7].copy_from_slice(&sun.colour);
        }
        if let Some((_, fill)) = &self.fill {
            let to = toward(fill.direction);
            slots[8..12].copy_from_slice(&[to.x, to.y, to.z, fill.illuminance]);
            slots[12..15].copy_from_slice(&fill.colour);
        }
        if let Some((_, env)) = &self.environment {
            slots[7] = env.sun_disc;
            for (at, colour, last) in [
                (16, env.zenith, env.ambient),
                (20, env.horizon, env.fog.density),
                (24, env.ground, env.fog.falloff),
            ] {
                slots[at..at + 3].copy_from_slice(&colour);
                slots[at + 3] = last;
            }
            slots[28] = env.fog.base;
        }
        slots[29] = self.mip_grad_scale;
        bytes(&slots)
    }

    /// Makes the record of `part` of `owner` the solid's, or removes it: its
    /// sort key a solid's with `key`'s bits added (a model's stand-in's).
    fn put(
        &mut self,
        changes: &Changes<'_>,
        out: &mut Records<'_>,
        (owner, part): (&Owner, u32),
        solid: Option<&Solid>,
        key: u64,
    ) {
        let had = out.record(owner, part);
        let mut own = had
            .filter(|had| had.words[1] & OWN != 0)
            .and_then(|had| had.payload);
        if self.fault(SolidsFault::OwnershipScanned) {
            let mut shared = |p: &PayloadId| {
                self.materials.iter().any(|(_, s)| {
                    self.visits += 1;
                    s.as_ref() == Some(p)
                })
            };
            own = had.and_then(|had| had.payload).filter(|p| !shared(p));
        }
        let Some(solid) = solid else {
            if had.is_some() {
                out.remove(owner, part);
            }
            if let Some(own) = own {
                out.free_payload(own);
            }
            return;
        };
        assert!(
            (solid.shape.0 as usize) < self.shapes.len()
                && (solid.material.0 as usize) < self.materials.len(),
            "a `Solid` names shape {} and material {}, and the producer was given {} and {}: \
             name ones given to `Solids::shape` and `Solids::material`",
            solid.shape.0,
            solid.material.0,
            self.shapes.len(),
            self.materials.len()
        );
        self.visits += 1;
        let payload = self.payload(out, (owner, solid), own);
        let (material, shared) = &self.materials[solid.material.0 as usize];
        let class = class(material);
        let index = match owner {
            Owner::Entity(entity) => entity.index,
            Owner::Instance { .. } => u32::MAX,
        };
        let sort = key | class << 56 | (solid.shape.0 as u64) << 32 | index as u64;
        let rule = self.drawn.as_ref().expect("a registered producer").rule;
        let pose = changes.pose(owner);
        let sort = rule(sort, &pose);
        let mine = (*shared != Some(payload)) as u32 * OWN;
        let mut words = [0, solid.shape.0 | mine];
        if self.fault(SolidsFault::WordZeroScribbled) {
            words[0] = u32::MAX;
        }
        let draw = Draw::new(sort).payload(payload).words(words).ordered_by_pose(true);
        self.shape_order.put(out, (owner, part), solid.shape.0, pose, draw, had);
        if let Some(own) = own.filter(|own| *own != payload) {
            out.free_payload(own);
        }
    }

    /// The batch of each class and shape of `pairs`, its keys a solid's with
    /// `key`'s bits added: the solids' (0), or a model's stand-ins', of the
    /// first 256 shapes. Returns how many it gave.
    pub(crate) fn batches(
        &self,
        (role, pass): (Role, &mut Pass<'_>),
        [sun, lit]: [usize; 2],
        key: u64,
        pairs: impl Iterator<Item = (u64, usize)>,
    ) -> u64 {
        let drawn = self.drawn.as_ref().expect("a registered producer");
        let colour = role == Role::Color;
        let casting = self.fault(SolidsFault::PaneCasts);
        let mut given = 0;
        for (class, shape) in pairs {
            let blended = class & BLENDED != 0;
            let declined = class & NO_CAST != 0 && !self.fault(SolidsFault::DeclinedCasts);
            if !colour && (blended && !casting || sun == 1 && declined) {
                continue;
            }
            let kind = match blended {
                true => 4 | class as usize & 1,
                false => class as usize & 3,
            };
            let pipeline = match (colour, kind >= 4) {
                (true, false) => drawn.pipelines[drawn.at[lit][0] + kind],
                (true, true) => drawn.pipelines[drawn.at[lit][2] + kind - 4],
                (false, _) => drawn.pipelines[drawn.at[sun][1] + (kind & 3)],
            };
            let held = &self.shapes[shape].1;
            let first = key | class << 56 | (shape as u64) << 32;
            let start = match class & MIRRORED {
                0 => held.first_index,
                _ => held.reversed,
            };
            let batch = Batch::new(pipeline, drawn.solids)
                .range(start, held.count)
                .base_vertex(held.base_vertex)
                .keys(first..first + (1 << 32));
            pass.draw(batch);
            given += 1;
        }
        given
    }

    /// The rectangle around a solid's box where its owner's pose puts it, and its
    /// base colour as linear bytes.
    pub(crate) fn place(&self, view: &ViewMath, posed: &Posed<'_>) -> Option<Placed> {
        let shape = posed.record.words[1] & SHAPE;
        let (low, high) = self.shapes[shape as usize].1.bounds;
        let pose = self.drawn(posed);
        let place = |at: Vec3| view.project(pose.transform(at));
        let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for corner in 0..8 {
            let pick = |bit: u32, low: f32, high: f32| match corner >> bit & 1 {
                0 => low,
                _ => high,
            };
            let at = Vec3::new(
                pick(0, low.x, high.x),
                pick(1, low.y, high.y),
                pick(2, low.z, high.z),
            );
            let [x, y, _] = place(at)?;
            rect = [
                rect[0].min(x),
                rect[1].min(y),
                rect[2].max(x),
                rect[3].max(y),
            ];
        }
        let depth = place((low + high) * 0.5)?[2];
        let p = posed.payload;
        let tint = [0, 1, 2, 3].map(|c| {
            let at = c * 4;
            let float = f32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]]);
            (float * 255.0 + 0.5) as u8
        });
        Some(Placed::new(rect, depth).tint(tint))
    }

    /// The payload a solid draws with: its material's, shared, or one of its own
    /// for an override, written into `own` when it has one.
    fn payload(
        &mut self,
        out: &mut Records<'_>,
        (owner, solid): (&Owner, &Solid),
        own: Option<PayloadId>,
    ) -> PayloadId {
        let index = solid.material.0 as usize;
        let into_shared = self.fault(SolidsFault::OverrideShared);
        let glows = self.glows.as_ref().filter(|glows| glows.has(owner));
        let plain = solid.over == Override::default() && glows.is_none();
        // Allocated at the material's first use, with an override or not, so a
        // solid that drops its override writes its record alone.
        let late = self.fault(SolidsFault::SharedAtPlainUse) && !plain;
        let (material, shared) = &mut self.materials[index];
        if shared.is_none() && !late {
            *shared = Some(out.payload(&encode(material)));
        }
        if plain {
            let bytes = encode(material);
            return *shared.get_or_insert_with(|| out.payload(&bytes));
        }
        let over = solid.over;
        let mut drawn = *material;
        drawn.base = over.base.unwrap_or(drawn.base);
        drawn.metallic = over.metallic.unwrap_or(drawn.metallic);
        drawn.roughness = over.roughness.unwrap_or(drawn.roughness);
        drawn.emissive = over.emissive.unwrap_or(drawn.emissive);
        let cutoff = match drawn.alpha {
            AlphaMode::CutOut(cutoff) => cutoff,
            _ => 0.0,
        };
        check(&drawn, cutoff);
        let mut bytes = encode(&drawn);
        if let Some(glows) = glows {
            glows.write(owner, &mut bytes);
        }
        if into_shared {
            let payload = *shared.get_or_insert_with(|| out.payload(&bytes));
            out.update_payload(payload, &bytes);
            return payload;
        }
        match own {
            Some(own) => {
                out.update_payload(own, &bytes);
                own
            }
            None => out.payload(&bytes),
        }
    }

    /// Refuses a changed light of one kind: its value, its scope, and an owner
    /// beside the one that holds it. Run for every kind before anything changes.
    fn check<L: Look>(
        changes: &Changes<'_>,
        out: &Records<'_>,
        held: &Option<(Owner, L)>,
        (name, check): (&str, fn(&L)),
    ) {
        let goes = |owner: &Owner| changes.of::<L>().any(|(by, v)| by == owner && v.is_none());
        let mut coming: Option<&Owner> = None;
        for (owner, value) in changes.of::<L>() {
            let Some(value) = value else {
                continue;
            };
            assert!(
                out.view().is_none(),
                "a view declares a `{name}`: declare it in the world's present (`Present::global`)"
            );
            check(value);
            let kept = held.as_ref().map(|(by, _)| by).filter(|by| !goes(by));
            if let Some(by) = kept.or(coming).filter(|by| *by != owner) {
                panic!("two owners declare a `{name}` ({by:?} and {owner:?}): declare one a world");
            }
            coming = Some(owner);
        }
    }

    /// Syncs one kind of light, checked, and the sky's record when `sky` names
    /// the lights' payload. Rows that go are taken first, so a light that moves
    /// from one owner to another is never two.
    fn light<L: Look + Clone>(
        changes: &Changes<'_>,
        out: &mut Records<'_>,
        held: &mut Option<(Owner, L)>,
        sky: Option<PayloadId>,
        (check, late): (fn(&L), bool),
    ) -> bool {
        let mut changed = false;
        for (owner, _) in changes.of::<L>().filter(|(_, value)| value.is_none()) {
            if held.as_ref().is_some_and(|(by, _)| by == owner) {
                *held = None;
                if sky.is_some() {
                    out.remove(owner, SKY_PART);
                }
                changed = true;
            }
        }
        for (owner, value) in changes.of::<L>() {
            let Some(value) = value else {
                continue;
            };
            if let Some(light) = sky.filter(|_| out.record(owner, SKY_PART).is_none()) {
                out.set(owner, SKY_PART, Draw::new(SKY << 56).payload(light));
            }
            *held = Some((owner.clone(), value.clone()));
            if late {
                check(value);
            }
            changed = true;
        }
        changed
    }
}
    };
}
solids!((), crate::cascade::PARTS, crate::panes::PANES;);
solids!(
    M,
    Parts::<M>::VALUE,
    Panes::<M>::VALUE
; <M: models::Moving>);

/// The class a material's solids are drawn in, before their handedness.
fn class(m: &Material) -> u64 {
    let cut = matches!(m.alpha, AlphaMode::CutOut(_)) as u64;
    let blended = matches!(m.alpha, AlphaMode::Blended);
    let cast = !m.casts as u64 * NO_CAST;
    (blended as u64 * BLENDED) | cast | cut << 1 | m.double_sided as u64
}

macro_rules! motion_until {
    (rigid) => {
        fn until(&self, _view: ViewId) -> Option<exact_game_core::Tick> {
            self.effects.as_ref().and_then(|fx| fx.until())
        }
    };
    (moving) => {
        fn until(&self, view: ViewId) -> Option<exact_game_core::Tick> {
            let a = self.models.as_ref().and_then(|(m, _)| m.until(view));
            let b = self.effects.as_ref().and_then(|fx| fx.until());
            match (a, b) {
                (Some(x), Some(y)) => Some(if x.0 >= y.0 { x } else { y }),
                (x, y) => x.or(y),
            }
        }
    };
}
macro_rules! motion_lamps {
    (rigid, $this:ident, $lamps:ident, $hooks:ident, $at:ident, $out:ident, $splits:ident) => {
        ($hooks.frame)($lamps, $at, $out, $splits)
    };
    (moving, $this:ident, $lamps:ident, $hooks:ident, $at:ident, $out:ident, $splits:ident) => {
        if let Some((models, _)) = &$this.models {
            models.lamps($lamps, $hooks, $at, $out, $splits);
        } else {
            ($hooks.frame)($lamps, $at, $out, $splits);
        }
    };
}
macro_rules! motion_time {
    (rigid, $out:ident, $scope:ident, $time:ident) => {};
    (moving, $out:ident, $scope:ident, $time:ident) => {
        let $scope = $out.view();
        let $time = $out.frame_time();
    };
}
macro_rules! motion_report {
    (rigid, $this:ident, $posed:ident, $view:ident, $scope:ident, $time:ident) => {};
    (moving, $this:ident, $posed:ident, $view:ident, $scope:ident, $time:ident) => {
        if $posed.record.sort >> 56 == crate::lamps::CLASS {
            if let Some((models, _)) = &$this.models {
                if let Some(matrix) = models.light($scope, $posed.owner, $time) {
                    let [x, y, depth] = $view.project(matrix?.point(Vec3::ZERO))?;
                    return Some(Placed::new([x - 2.0, y - 2.0, x + 2.0, y + 2.0], depth));
                }
            }
        }
    };
}

macro_rules! motion_stand {
    (rigid, $this:ident, $out:ident, $owner:ident, $part:ident) => {};
    (moving, $this:ident, $out:ident, $owner:ident, $part:ident) => {
        if let Some((models, _)) = &$this.models {
            let blended = $out
                .record($owner, $part)
                .is_some_and(|r| r.sort >> 56 & BLENDED != 0);
            models.stand($out.view(), $owner, blended);
        }
        if let (Some(model), Some(stand)) = ($out.record($owner, 1), $out.record($owner, $part)) {
            let words = [
                model.payload.expect("model payload").index(),
                stand.words[1] & !(1 << 29) | model.words[1] & (1 << 29),
            ];
            if stand.words != words {
                $out.set(
                    $owner,
                    $part,
                    Draw::new(stand.sort)
                        .ordered_by_pose(true)
                        .payload(stand.payload.expect("stand payload"))
                        .words(words),
                );
            }
        }
    };
}

macro_rules! motion_stand_changes {
    (rigid, $this:ident, $changes:ident, $out:ident, $part:ident) => {};
    (moving, $this:ident, $changes:ident, $out:ident, $part:ident) => {
        for (owner, _) in $changes.of::<crate::AtJoint>() {
            motion_stand!(moving, $this, $out, owner, $part);
        }
    };
}

macro_rules! producer {
    ($kind:ident, $mode:ty; $($generic:tt)*) => {
impl $($generic)* Producer for Solids<$mode> {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("solids");
        let sockets = self.sockets();
        self.shape_order.install(r, &self.shapes, sockets);
        r.look::<Solid>();
        r.look::<Sun>();
        r.look::<Fill>();
        r.look::<Environment>();
        // The shader's selection: its cascades, panes and lamps, and a development
        // build's seeds; model registration records an attached catalogue.
        let cascades = self.shadows.map_or(0, |(s, _)| s.cascades);
        let chosen = [
            cascades,
            u32::from(self.panes.is_some()),
            u32::from(self.lamps.is_some()),
        ];
        r.shader_part(1, &chosen);
        #[cfg(debug_assertions)]
        if self.faults != 0 {
            r.shader_part(9, &[self.faults as u32, (self.faults >> 32) as u32]);
        }
        #[cfg(debug_assertions)]
        if let Some(seed) = self.lamps.as_ref().and_then(|(lamps, _)| lamps.seed) {
            r.shader_part(10, &[seed as u32]);
        }
        r.payload(PAYLOAD);
        if let Some((_, hooks)) = &self.lamps {
            (hooks.register)(r);
        }
        if let Some(glows) = &self.glows {
            glows.register(r);
        }
        if let Some((mut models, mut hooks)) = self.models.take() {
            r.shader_part(2, &[]);
            if self.mip_grad_scale != 1.0 {
                r.shader_part(14, &[1]);
            }
            (hooks.register)(&mut models, self, r, &mut hooks);
            self.models = Some((models, hooks));
        }
        let initial = self.lights();
        if let Some(mut effects) = self.effects.take() {
            effects.register(r, &mut self.light, &initial);
            self.effects = Some(effects);
        }
        if let Some(mut ibl) = self.ibl.take() {
            ibl.register(r, &mut self.light, &initial);
            self.ibl = Some(ibl);
        }
        r.shader(crate::text::baked_or(|| self.text()));
        if self.fault(SolidsFault::RewriteEachSync) {
            r.poses();
        }
        let rule = match self.fault(SolidsFault::HandednessIgnored) {
            true => unhanded,
            false => handed,
        };
        r.pose_order(rule);
        assert!(
            !self.shapes.is_empty() || self.models.is_some(),
            "a `Solids` producer has no shape: give it one (`Solids::shape`) before it is added"
        );
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for (shape, _) in &self.shapes {
            shape.bytes(&mut vertices);
            indices.extend(&shape.indices);
        }
        // Then every shape's triangles again, each turned the other way, for
        // mirrored owners.
        for (shape, held) in &mut self.shapes {
            held.reversed = indices.len() as u32;
            let reversed = shape.indices.chunks(3).flat_map(|t| [t[0], t[2], t[1]]);
            indices.extend(reversed.collect::<Vec<_>>());
        }
        if vertices.is_empty() {
            vertices.resize(28, 0);
            indices.extend([0; 3]);
        }
        let solids = r.geometry(&LAYOUT, vertices, Some(indices));
        let corners = [-1.0f32, -1.0, 3.0, -1.0, -1.0, 3.0];
        let corners = corners.iter().flat_map(|f| f.to_le_bytes()).collect();
        let triangle = r.geometry(&[VertexFormat::Float32x2], corners, None);
        let classes = self.materials.iter().fold(0, |c, (m, _)| c | 1 << class(m));
        assert!(
            self.panes.is_some() || classes >> BLENDED == 0,
            "a material is blended and the producer draws no panes: tell it it does \
             (`Solids::panes`) before it is added"
        );
        // Colour by kind, then depth by kind, without the sun's shadow; then
        // the cascades' and the panes', where given.
        let mut pipelines = Vec::new();
        for kind in 0..4 {
            let entry = ["lit_opaque", "lit_cutout"][kind / 2];
            pipelines.push(r.pipeline(self.colour(kind, entry)));
        }
        for kind in 0..4 {
            pipelines.push(r.pipeline(self.depth(kind)));
        }
        let mut at = [[0, 4, 0]; 2];
        if let Some((shadows, parts)) = self.shadows {
            let filter = match self.fault(SolidsFault::ShadowUnfiltered) {
                true => Filter::Nearest,
                false => Filter::Linear,
            };
            at[1] = [pipelines.len(), pipelines.len() + 4, 0];
            (parts.declare)(self, r, (&shadows, filter), &mut pipelines);
        }
        if let Some(panes) = self.panes {
            (panes.declare)(self, r, &mut pipelines, &mut at);
        }
        let sky = Pipeline::new(Role::Color, "lit_sky_vertex", &[VertexFormat::Float32x2])
            .fragment("lit_sky_fragment")
            .depth_write(false)
            .linear();
        self.drawn = Some(Drawn {
            pipelines,
            at,
            sky: r.pipeline(sky),
            solids,
            triangle,
            rule,
            classes,
        });
    }

    fn fit(&mut self, at: &FrameAt, out: &mut Fitted<'_>) {
        if let Some((_, parts)) = self.shadows {
            (parts.fit)(self, at, out);
        }
    }

    fn frame(&mut self, at: &FrameAt, out: &mut exact_game_render_core::FrameData<'_>) {
        if let Some((models, _)) = &self.models {
            models.frame(at, out);
        }
        let splits = self.shadows.map(|s| s.0);
        if let Some((lamps, hooks)) = &mut self.lamps {
            motion_lamps!($kind, self, lamps, hooks, at, out, splits);
        }
    }

    motion_until!($kind);

    fn forget_view(&mut self, view: ViewId) {
        if let Some((models, _)) = &self.models {
            models.forget(view);
        }
        if let Some((lamps, hooks)) = &mut self.lamps {
            (hooks.forget)(lamps, view);
        }
        if let Some((_, parts)) = self.shadows {
            (parts.forget)(self, view);
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let late = self.fault(SolidsFault::LightsCheckedLate);
        if !late {
            Self::check(changes, out, &self.sun, ("Sun", check_sun));
            Self::check(changes, out, &self.fill, ("Fill", check_fill));
            let environment = ("Environment", check_environment as fn(&Environment));
            Self::check(changes, out, &self.environment, environment);
        }
        let casts = changes
            .of::<Sun>()
            .any(|(_, sun)| sun.is_some_and(|sun| sun.shadows));
        assert!(
            !casts || self.shadows.is_some(),
            "a `Sun` casts shadows and the producer has no cascades: give it some \
             (`Solids::shadows`), or declare the sun with `shadows(false)`"
        );
        if let Some((lamps, hooks)) = &mut self.lamps {
            (hooks.sync)(lamps, changes, out);
        }
        if let Some(effects) = &mut self.effects {
            effects.sync(changes, out);
        }
        let initial = self.lights();
        let light = *self.light.get_or_insert_with(|| out.payload(&initial));
        assert_eq!(
            light.index(),
            0,
            "the lights' payload is the producer's first, which the shader reads at 0"
        );
        let sun = (check_sun as fn(&Sun), late);
        let mut lit = Self::light(changes, out, &mut self.sun, None, sun);
        let fill = (check_fill as fn(&Fill), late);
        lit |= Self::light(changes, out, &mut self.fill, None, fill);
        let environment = (check_environment as fn(&Environment), late);
        let sky = Some(light);
        lit |= Self::light(changes, out, &mut self.environment, sky, environment);
        if lit && !self.fault(SolidsFault::LightsUnwritten) {
            out.update_payload(light, &self.lights());
        }
        if self.fault(SolidsFault::RewriteEachSync) {
            for (material, payload) in &self.materials {
                if let Some(payload) = payload {
                    out.update_payload(*payload, &encode(material));
                }
            }
        }
        let rule = self.drawn.as_ref().expect("a registered producer").rule;
        let mut stand_ins = Vec::new();
        if let Some((models, hooks)) = &self.models {
            (hooks.sync)(models, changes, out, rule, &mut stand_ins);
        }
        let part = [STAND_PART, SPOT_PART][usize::from(self.fault(SolidsFault::StandInOnSpot))];
        let stand = |out: &Records<'_>, owner| out.record(owner, part).map(|r| r.sort);
        let stand = |out: &Records<'_>, owner| stand(out, owner).filter(|s| s >> 63 == 1);
        for (owner, solid, key) in &stand_ins {
            let old = stand(out, owner);
            self.put(changes, out, (owner, part), solid.as_ref(), *key);
            motion_stand!($kind, self, out, owner, part);
            if let Some((models, hooks)) = &self.models {
                (hooks.count)(models, old, stand(out, owner));
            }
        }
        if let Some((models, hooks)) = &self.models {
            // A move that turns a stand-in's handedness, which the core re-sorts after.
            for (owner, pose) in changes.changed_poses() {
                if let Some(old) = stand(out, owner) {
                    (hooks.count)(models, Some(old), Some(rule(old, pose)));
                }
            }
        }
        motion_stand_changes!($kind, self, changes, out, part);
        // A solid whose glow changed is put again as it was last put, before
        // the solids that changed, which a changed one's put then replaces.
        let again = self.glows.as_mut().map(|glows| glows.sync(changes));
        let again = again.iter().flatten().map(|(owner, solid)| (owner, Some(solid)));
        for (owner, solid) in again.chain(changes.of::<Solid>()) {
            self.put(changes, out, (owner, SOLID_PART), solid, 0);
            if let Some(glows) = &mut self.glows {
                glows.solid(owner, solid);
            }
        }
    }

    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        let drawn = self.drawn.as_ref().expect("a registered producer");
        let colour = role == Role::Color;
        if colour && !matches!(pass.target(), PassTarget::Linear(..)) {
            // Solids draw only into a lit view's float scene.
            return;
        }
        // In one of the sun's cascades; in a scene pass that reads them.
        let sun = NAMES.contains(&pass.name()) as usize;
        let lit = (colour && pass.reads(NAMES[0])) as usize;
        if let Some((models, hooks)) = &self.models {
            (hooks.draw)(models, self, role, pass, [sun, lit]);
        }
        let classes = (0..SKY).filter(|class| drawn.classes >> (class & !MIRRORED) & 1 != 0);
        let all = classes.flat_map(|class| (0..self.shapes.len()).map(move |shape| (class, shape)));
        self.batches((role, pass), [sun, lit], 0, all);
        if colour {
            let sky = Batch::new(drawn.sky, drawn.triangle);
            pass.draw(sky.keys(SKY << 56..(SKY + 1) << 56));
        }
    }

    /// The rectangle around a solid's box where its owner's pose puts it, and its
    /// base colour as linear bytes. Neither the sky nor a light is reported.
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        if let Some((models, hooks)) = &self.models {
            (hooks.report)(models, self, view, out);
        }
        motion_time!($kind, out, scope, time);
        out.each(|posed| {
            if let Some((_, hooks)) = &self.lamps {
                motion_report!($kind, self, posed, view, scope, time);
                if let Some(placed) = (hooks.report)(posed, view) {
                    return Some(placed);
                }
            }
            match posed.record.sort >> 56 >= SKY {
                true => None,
                false => self.place(view, posed),
            }
        });
    }

    fn layer(&mut self, binding: u32, layer: u32) -> &mut [u8] {
        let (models, hooks) = self.models.as_mut().expect("registered model pool");
        (hooks.layer)(models, binding, layer)
    }
}
    };
}
producer!(rigid, (););
producer!(moving, M; <M: models::Moving>);
