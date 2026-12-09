//! 2D sprites, signed-distance shapes, text and numeric counters (LLP 1183 D7;
//! LLP 1183.000 C1). A game adds `Sprites::new(atlas)` and the capabilities it uses.
//!
//! Draw order is blend class, layer, mode, then world y or key; the core breaks ties.
//!
//! # Depth
//!
//! A 2D look is drawn at the depth of its world `z` times `1 + layer / 2^22`, its
//! layer clamped to -127..=127, and never past the near plane. Every 2D producer
//! draws through this one rule (`depth_2d` in the shader), the tile producer too, so
//! at one `z` a higher layer is in front of a lower one whichever producer drew it:
//! opaque and cutout looks write depth, and the depth test orders them across
//! producers. A layer past ±127 draws as ±127. Layers tie on a view's two planes: a
//! positive layer never carries a look past the near plane, so a look on or just
//! inside it is drawn there, tied with the layers above, and every layer of a look on
//! the far plane draws at depth zero. The 255 layers span a fraction 254 / 2^22 of a
//! depth. In an orthographic view that is under an eighth of a world unit of `z`
//! anywhere (0.121 at the near end of its range, 0.061 at the camera's plane), so
//! looks an eighth of a unit apart in `z` keep their `z` order whatever their layers.
//! In a perspective view it is 1/16,500 of the distance, so looks keep their `z`
//! order when they are farther apart than 1/16,500 of their distance from the camera:
//! an eighth of a unit only up to about 2,060 units away. A coarser step would lose
//! the orthographic eighth, and a finer one ties adjacent layers.
//! Depth is a reversed 32-bit float, so its precision is
//! relative and the same at both ends of a range: adjacent layers are 2 to 4
//! representable depths apart in an orthographic view and at least 1 in a
//! perspective one, whose division rounds once more. Layer zero is drawn at exactly
//! its `z`'s depth. `Order` does not enter depth: a key
//! has 32 bits the record has no room for, and `Order::Y` has no stated range to map
//! into the room between two layers; within a producer it orders as above. Looks of
//! different producers on one layer at one `z` tie, and a tie draws in the order the
//! producers were added. Blended looks test depth and do not write it, so an opaque
//! or cutout look in front of one, nearer or on a higher layer at its `z`, hides it
//! from any producer, and otherwise they draw in producer order. `Text` and `Number` are blended unless made opaque.
//!
//! [`Number`] uses a generated 5x7 bitmap atlas and retains one record per glyph.
//! Built-in text and numbers place their baseline at the owner's local `y = 0`.
//! `size` is the eight-row line height; capitals and digits occupy seven rows.
//! Text aligns its pen by `Alignment`; numbers anchor their advance at the right.
#![forbid(unsafe_code)]

macro_rules! setters {
    ($ty:ident, $($field:ident : $fty:ty),* $(,)?) => {
        impl $ty {
            $(pub fn $field(mut self, $field: $fty) -> $ty { self.$field = $field; self })*
        }
    };
}

mod atlas;
mod encode;
mod font;
mod hud;
mod kinds;
mod late;
mod layers;
mod numbers;
mod particles;
mod pictures;
mod pixel;
pub mod refusal;
mod report;
mod shader;
mod shapes;
mod sort;
mod sync;
mod text;

pub use atlas::{Atlas, Blend, Order, Region, Sprite};
pub use exact_game_asset::Picture;
pub use font::{builtin_glyph, builtin_glyph_bitmap, glyph_bitmap, FONT_ATLAS_SIZE, GLYPH_SIZE};
pub use hud::{list as hud_list, HudAnchor, HudNumber, HudRect, HudSprite, HudText, ScreenHud};
pub use layers::{arrive, write, write_rows, MAX_LAYERS};
pub use numbers::Number;
pub use particles::ParticleOptions;
pub use pictures::Shown;
pub use pixel::PixelArt;
pub use report::{
    describe, describe_text, text_layout_digest, DrawnKind, Reported2d, ReportedText,
};
#[cfg(test)]
use shapes::geometry as shape_geometry;
pub use shapes::{Outline, Shape, ShapeKind};
use sync::sync_parts;
pub(crate) use sync::{GlyphCache, GlyphRecord};
pub use text::{Alignment, Glyph, GlyphSet, GlyphSetId, Text, TEXT_BYTES};

#[cfg(debug_assertions)]
use exact_game_core::data::OrderedSet;
use exact_game_core::math::{Vec2, Vec3};
use exact_game_core::{components, Owner};
use exact_game_render_core::{
    Batch, Blend as CoreBlend, Changes, Draw, Filter, GeometryId, Pass, PayloadId, Pipeline,
    PipelineId, Producer, Records, Registrar, Reported, Role, VertexFormat, ViewMath,
};

components! { looks: [Sprite, Shape, Number, Text], }

const KIND_SPRITE: u32 = 0;
const KIND_DIGIT: u32 = 1;
const KIND_CIRCLE: u32 = 2;
const KIND_RING: u32 = 3;
const KIND_ARC: u32 = 4;
const KIND_BOX: u32 = 5;
const KIND_LINE: u32 = 6;
const KIND_CAPSULE: u32 = 7;
const KIND_CIRCLE_AS_BOX: u32 = 8;
pub(crate) const KIND_TEXT: u32 = 9;
pub(crate) const KIND_TEXT_META: u32 = 10;
const FLAG_ORDER_Y: u32 = 1 << 6;
const PART_SPRITE: u32 = 0;
const PART_SHAPE: u32 = 1;
const PART_RIM: u32 = 2;
const PART_NUMBER_BASE: u32 = 3;
pub(crate) const PART_TEXT_META: u32 = 1023;
const FLAG_RIM: u32 = 1 << 7;

/// A behaviour broken on purpose, for an acceptance check to refuse.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault2d {
    OrderByEntityIndex,
    FullResort,
    OwnerPoseNotifications,
    BlendedEntityOrder,
    IgnoreFlipPivotRegion,
    CircleAsBox,
    RewriteAllGlyphs,
    OneDrawPerRecord,
    AddressInPayload,
    GlyphsFromLeft,
    NarrowEdge,
    RimWritesDepth,
    UnwrappedArc,
    IgnoreFormats,
    AlwaysKinds,
    TruncatedOrder,
    AddAsOpaque,
    AddAlphaChanges,
    SkipRefusals,
    RadialCaps,
    TextStarts,
    RewriteAllText,
    FractionalScale,
    BilinearPlacement,
    NoParallax,
    LeakTextCache,
    FixedDigitStrip,
    ParallaxZ,
    TakeExtras,
    PayloadIndexedText,
    /// Sprites are drawn binding by binding, as one batch a binding would draw them.
    BatchPerBinding,
    ArrivalAsleep,
}

/// The layer's depth broken on purpose, for an acceptance check to refuse.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerDepthSeed {
    /// The layer is left out of depth.
    Omitted,
    /// A higher layer is drawn behind a lower one.
    Reversed,
    /// Every layer is distinct, so the span of layers outgrows a `z` step.
    Unclamped,
    /// A layer adds a sixteenth of the depth it should: adjacent layers round together.
    Fine,
    /// A positive layer carries a look on or just inside the near plane past it.
    PastPlane,
}

pub(crate) use encode::{encode_payload, opaque_alpha, pack_word1, uv, PAYLOAD, QUAD};

fn pos(v: f32) -> bool {
    v.is_finite() && v > 0.0
}

#[derive(Default)]
struct DebugState {
    #[cfg(debug_assertions)]
    arrival_seed: std::rc::Rc<std::cell::Cell<u8>>,
    #[cfg(debug_assertions)]
    number_metrics: bool,
    #[cfg(debug_assertions)]
    builtin_advance: Option<f32>,
    #[cfg(debug_assertions)]
    separate_number_metrics: bool,
    #[cfg(debug_assertions)]
    faults: u32,
    #[cfg(debug_assertions)]
    y_owners: OrderedSet<Owner>,
    #[cfg(debug_assertions)]
    keys: OrderedSet<u64>,
    #[cfg(debug_assertions)]
    glyph_cache: Option<std::rc::Rc<std::cell::Cell<usize>>>,
    #[cfg(debug_assertions)]
    glyph_metric: u8,
    #[cfg(debug_assertions)]
    depth_seed: Option<LayerDepthSeed>,
}
struct SyncState<'a> {
    atlas: &'a Atlas,
    layers: Option<&'a dyn layers::Pictures>,
    faults: u32,
    #[allow(dead_code)]
    debug: &'a mut DebugState,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KindTag {
    Pixel = 0,
    Shapes = 1,
    Text = 2,
    Numbers = 3,
}

pub(crate) trait Kind2d: 'static {
    fn register(
        &mut self,
        r: &mut Registrar<'_>,
        parts: &mut shader::Parts,
        faults: u32,
        shared_text_atlas: bool,
    ) -> bool;
    #[cfg(not(exact_baked_shaders))]
    fn patch_shader(&self, wgsl: String, _: u32) -> String {
        wgsl
    }
    fn sync(
        &mut self,
        sprites: &mut SyncState<'_>,
        pixel: Option<&dyn Kind2d>,
        changes: &Changes<'_>,
        out: &mut Records<'_>,
    );
    fn parallax(&self, _: i16, _: u32) -> f32 {
        0.0
    }
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>, _: Option<&dyn layers::Pictures>) -> bool {
        false
    }
    fn activate_text(&mut self) {}
    fn custom_sets(&mut self) -> Option<&mut Option<Box<dyn text::CustomSets>>> {
        None
    }
    #[cfg(debug_assertions)]
    fn text_parts(&self, _: PayloadId) -> Option<Vec<u32>> {
        None
    }
}

trait Extras: 'static {
    fn pixel_art(&self) -> bool {
        false
    }
    fn batch(&self, batch: Batch, _: Blend) -> Batch {
        batch
    }
    fn until(&self, _: exact_game_core::ViewId) -> Option<exact_game_core::Tick> {
        None
    }
    fn forget(&mut self, _: exact_game_core::ViewId) {}
    fn register(&mut self, r: &mut Registrar<'_>, parts: &mut shader::Parts, faults: u32);
    #[cfg(not(exact_baked_shaders))]
    fn patch_shader(&self, wgsl: String, faults: u32) -> String;
    fn sync(&mut self, sprites: &mut SyncState<'_>, changes: &Changes<'_>, out: &mut Records<'_>);
    fn parallax(&self, layer: i16, faults: u32) -> f32;
    fn report(
        &self,
        view: &ViewMath,
        out: &mut Reported<'_>,
        layers: Option<&dyn layers::Pictures>,
    ) -> bool;
    fn ensure(&mut self, tag: KindTag, make: fn() -> Box<dyn Kind2d>) -> &mut dyn Kind2d;
    fn set_pixel(&mut self, kind: Box<dyn Kind2d>) -> bool;
    #[cfg(debug_assertions)]
    fn text_parts(&self, meta: PayloadId) -> Option<Vec<u32>>;
}

#[derive(Default)]
struct KindList([Option<Box<dyn Kind2d>>; 4]);

impl Extras for KindList {
    fn pixel_art(&self) -> bool {
        self.0[KindTag::Pixel as usize].is_some()
    }
    fn register(&mut self, r: &mut Registrar<'_>, parts: &mut shader::Parts, faults: u32) {
        let mut shared_atlas = false;
        for kind in self.0.iter_mut().flatten() {
            shared_atlas |= kind.register(r, parts, faults, shared_atlas);
        }
    }

    #[cfg(not(exact_baked_shaders))]
    fn patch_shader(&self, mut wgsl: String, faults: u32) -> String {
        for kind in self.0.iter().flatten() {
            wgsl = kind.patch_shader(wgsl, faults);
        }
        wgsl
    }

    fn sync(&mut self, sprites: &mut SyncState<'_>, changes: &Changes<'_>, out: &mut Records<'_>) {
        let (first, rest) = self.0.split_at_mut(1);
        let pixel = first[0].as_deref();
        for kind in rest.iter_mut().flatten() {
            kind.sync(sprites, pixel, changes, out);
        }
    }

    fn parallax(&self, layer: i16, faults: u32) -> f32 {
        self.0[KindTag::Pixel as usize]
            .as_deref()
            .map_or(0.0, |k| k.parallax(layer, faults))
    }

    fn report(
        &self,
        view: &ViewMath,
        out: &mut Reported<'_>,
        layers: Option<&dyn layers::Pictures>,
    ) -> bool {
        self.0[KindTag::Pixel as usize]
            .as_deref()
            .is_some_and(|k| k.report(view, out, layers))
    }

    fn ensure(&mut self, tag: KindTag, make: fn() -> Box<dyn Kind2d>) -> &mut dyn Kind2d {
        self.0[tag as usize].get_or_insert_with(make).as_mut()
    }

    fn set_pixel(&mut self, kind: Box<dyn Kind2d>) -> bool {
        let slot = &mut self.0[KindTag::Pixel as usize];
        if slot.is_some() {
            return false;
        }
        *slot = Some(kind);
        true
    }

    #[cfg(debug_assertions)]
    fn text_parts(&self, meta: PayloadId) -> Option<Vec<u32>> {
        self.0[KindTag::Text as usize]
            .as_deref()
            .and_then(|k| k.text_parts(meta))
    }
}

pub(crate) fn has_fault(faults: u32, fault: Fault2d) -> bool {
    cfg!(debug_assertions) && (faults & (1 << (fault as u32))) != 0
}

/// The producer that draws [`Sprite`], [`Shape`] and [`Number`] looks.
pub struct Sprites {
    atlas: Atlas,
    layers: Option<Box<dyn layers::Pictures>>,
    layer_kinds: Option<layers::LayerKinds>,
    drawn: Option<([PipelineId; 3], GeometryId)>,
    extras: Option<Box<dyn Extras>>,
    debug: DebugState,
}

impl Sprites {
    /// Restores the separate number metrics for the baseline acceptance check.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seed_number_metrics(&mut self) {
        self.debug.number_metrics = true;
    }
    /// Changes built-in advance for the shared-metrics acceptance check.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seed_builtin_advance(&mut self, advance: f32, separate_numbers: bool) {
        self.debug.builtin_advance = Some(advance);
        self.debug.separate_number_metrics = separate_numbers;
    }
    /// Breaks the layer's depth in this producer's shader.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seed_layer_depth(&mut self, seed: LayerDepthSeed) {
        self.debug.depth_seed = Some(seed);
    }
    /// A producer drawing sprites alone from `atlas`.
    #[allow(unexpected_cfgs)]
    pub fn new(atlas: Atlas) -> Sprites {
        let producer = Sprites {
            atlas,
            layers: None,
            layer_kinds: None,
            drawn: None,
            extras: None,
            debug: DebugState::default(),
        };
        #[cfg(exact_2d_seed_module)]
        text::seeded_module_helper();
        #[cfg(exact_2d_seed_shape)]
        return producer.shapes();
        #[cfg(all(not(exact_2d_seed_shape), exact_2d_seed_text))]
        return producer.text();
        #[cfg(all(not(exact_2d_seed_shape), not(exact_2d_seed_text), exact_2d_seed_pixel))]
        return producer.pixel_art(
            PixelArt::new([16, 8])
                .integer_scale([0, 0, 0, 255])
                .snapping(),
        );
        #[cfg(not(any(exact_2d_seed_shape, exact_2d_seed_text, exact_2d_seed_pixel)))]
        producer
    }

    fn extras_mut(&mut self) -> &mut dyn Extras {
        self.extras
            .get_or_insert_with(|| Box::new(KindList::default()))
            .as_mut()
    }

    fn ensure_kind(&mut self, tag: KindTag, make: fn() -> Box<dyn Kind2d>) -> &mut dyn Kind2d {
        self.extras_mut().ensure(tag, make)
    }

    /// Adds the shape looks and distance shader to this ordered stream.
    pub fn shapes(mut self) -> Self {
        self.ensure_kind(KindTag::Shapes, || Box::new(shapes::ShapesState));
        self
    }
    /// Adds number looks, their bitmap font, and shader to this ordered stream.
    pub fn numbers(mut self) -> Self {
        self.ensure_kind(KindTag::Numbers, || {
            Box::new(numbers::NumbersState::default())
        });
        self
    }
    /// Adds bounded world-space text and the built-in printable-ASCII set.
    pub fn text(mut self) -> Self {
        self.ensure_kind(KindTag::Text, || Box::new(text::TextState::default()))
            .activate_text();
        self
    }
    /// Adds a baked glyph image and its metrics to the text registration.
    pub fn glyph_set(mut self, set: GlyphSet) -> Self {
        if set.id == GlyphSetId::BUILTIN {
            refusal::glyph_set_builtin();
        }
        let slot = self
            .ensure_kind(KindTag::Text, || Box::new(text::TextState::default()))
            .custom_sets()
            .expect("text kind");
        text::push_custom_set(slot, set);
        self
    }
    /// States this producer's view-wide pixel-art rules once.
    pub fn pixel_art(mut self, pixel_art: PixelArt) -> Self {
        if !self
            .extras_mut()
            .set_pixel(Box::new(pixel::PixelState::new(pixel_art)))
        {
            refusal::pixel_art_twice();
        }
        self
    }
    /// A white atlas for a producer whose selected kinds need no game texture.
    pub fn without_atlas() -> Sprites {
        Sprites::new(Atlas::flat(1, 1, &[[255; 4]]))
    }
    /// The shared unit quad once registered.
    pub fn quad(&self) -> Option<GeometryId> {
        self.drawn.map(|(_, quad)| quad)
    }
    /// Publishes the retained cache count after each text synchronization.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn watch_glyph_cache(mut self, count: std::rc::Rc<std::cell::Cell<usize>>) -> Self {
        self.debug.glyph_cache = Some(count);
        self
    }
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn watch_glyph_storage(mut self, count: std::rc::Rc<std::cell::Cell<usize>>) -> Self {
        self.debug.glyph_metric = 1;
        self.watch_glyph_cache(count)
    }
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn watch_glyph_payloads(mut self, digest: std::rc::Rc<std::cell::Cell<usize>>) -> Self {
        self.debug.glyph_metric = 2;
        self.watch_glyph_cache(digest)
    }
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject(&mut self, fault: Fault2d) {
        self.debug.faults |= 1 << (fault as u32);
        if fault == Fault2d::AlwaysKinds {
            self.ensure_kind(KindTag::Shapes, || Box::new(shapes::ShapesState));
            self.ensure_kind(KindTag::Numbers, || {
                Box::new(numbers::NumbersState::default())
            });
            self.ensure_kind(KindTag::Text, || Box::new(text::TextState::default()))
                .activate_text();
        }
    }

    pub(crate) fn fault(&self, _fault: Fault2d) -> bool {
        #[cfg(debug_assertions)]
        return self.debug.faults & (1 << (_fault as u32)) != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    fn faults(&self) -> u32 {
        #[cfg(debug_assertions)]
        return self.debug.faults;
        #[cfg(not(debug_assertions))]
        0
    }
}

impl Sprites {
    /// Writes an atlas sprite for a producer's stable part at a local offset.
    #[allow(clippy::too_many_arguments)]
    pub fn sprite_part(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
        sprite: Option<&Sprite>,
        offset: Vec2,
        y: f32,
        extra: u32,
    ) -> Option<PayloadId> {
        let faults = self.faults();
        SyncState {
            atlas: &self.atlas,
            layers: self.layers.as_deref(),
            faults,
            debug: &mut self.debug,
        }
        .sprite_part(
            out,
            owner,
            part,
            sprite,
            offset,
            y,
            extra,
            self.extras.as_deref(),
        )
    }
    /// Registers the shared atlas pipeline for another producer's look type.
    pub fn register_for<L: exact_game_core::Look>(
        &mut self,
        r: &mut Registrar<'_>,
        name: &'static str,
    ) {
        self.register_shared::<L, false>(r, name);
    }

    /// Registers atlas cutout for opaque records; blended records keep atlas alpha.
    pub fn register_cutout_for<L: exact_game_core::Look>(
        &mut self,
        r: &mut Registrar<'_>,
        name: &'static str,
    ) {
        self.register_shared::<L, true>(r, name);
    }

    fn register_shared<L: exact_game_core::Look, const CUTOUT: bool>(
        &mut self,
        r: &mut Registrar<'_>,
        name: &'static str,
    ) {
        r.name(name);
        r.look::<L>();
        if self.fault(Fault2d::FullResort) || self.fault(Fault2d::OwnerPoseNotifications) {
            r.poses();
        } else if self.fault(Fault2d::OrderByEntityIndex) {
            r.pose_order(|sort, _| sort);
        } else {
            r.pose_order_y(|sort, pose| sort::rekey_y(sort, pose.translation.y));
        }
        let mut parts = shader::Parts::default();
        let faults = self.faults();
        // The shader's selection: whether the atlas cuts out, each kind's part as
        // it registers, the layers' and the seeds a development build was given.
        let cutout = CUTOUT && self.atlas.rgba.chunks_exact(4).any(|p| p[3] != 255);
        r.shader_part(1, &[u32::from(cutout)]);
        #[cfg(debug_assertions)]
        if faults != 0 || self.debug.depth_seed.is_some() {
            let depth = self.debug.depth_seed.map_or(0, |seed| seed as u32 + 1);
            r.shader_part(10, &[faults, depth]);
        }
        if let Some(extras) = &mut self.extras {
            extras.register(r, &mut parts, faults);
        }
        if let Some(layers) = &self.layers {
            layers.register_resources(r, self.layer_kinds.is_some());
        }
        exact_game_render_core::shader_baked_or!(
            r,
            shader::assemble(
                parts,
                cutout,
                #[cfg(debug_assertions)]
                self.debug.depth_seed,
                |s| match &self.extras {
                    Some(extras) => extras.patch_shader(s, faults),
                    None => s,
                },
                |s| match &self.layers {
                    Some(layers) => layers.patch_shader(s, self.layer_kinds),
                    None => s,
                },
            )
        );
        r.payload(PAYLOAD);
        r.texture(1, self.atlas.size, self.atlas.rgba.clone());
        r.sampler(
            2,
            if self.fault(Fault2d::BilinearPlacement) {
                Filter::Linear
            } else {
                Filter::Nearest
            },
        );

        let layout = [VertexFormat::Float32x2];
        let mut quad = Vec::with_capacity(QUAD.len() * 8);
        for [x, y] in QUAD {
            quad.extend_from_slice(&x.to_le_bytes());
            quad.extend_from_slice(&y.to_le_bytes());
        }
        let quad = r.geometry(&layout, quad, None);
        let base = || {
            Pipeline::new(Role::Color, "sprite_vertex", &layout)
                .fragment("sprite_fragment")
                .blend(CoreBlend::Alpha)
        };
        self.drawn = Some((
            [
                r.pipeline(base().depth_write(true)),
                r.pipeline(base().depth_write(false)),
                r.pipeline(base().blend(CoreBlend::Add).depth_write(false).lazy()),
            ],
            quad,
        ));
    }
}

impl Producer for Sprites {
    fn until(&self, view: exact_game_core::ViewId) -> Option<exact_game_core::Tick> {
        self.extras.as_ref().and_then(|e| e.until(view))
    }
    fn forget_view(&mut self, view: exact_game_core::ViewId) {
        if let Some(pending) = self.layers.as_ref().and_then(|l| l.pending()) {
            pending.clear(Some(view));
        }
        if let Some(e) = &mut self.extras {
            e.forget(view);
        }
    }
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.register_for::<Sprite>(r, "sprites");
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let extra = if self.fault(Fault2d::AddressInPayload) {
            self as *const Sprites as usize as u32
        } else {
            0
        };
        let faults = self.faults();
        #[cfg(debug_assertions)]
        if self.fault(Fault2d::TakeExtras) {
            let mut extras = self.extras.take();
            sync_parts(
                &self.atlas,
                self.layers.as_deref(),
                &mut self.debug,
                &mut extras,
                faults,
                extra,
                changes,
                out,
            );
            self.extras = extras;
            self.sync_pictures(out);
            return;
        }
        sync_parts(
            &self.atlas,
            self.layers.as_deref(),
            &mut self.debug,
            &mut self.extras,
            faults,
            extra,
            changes,
            out,
        );
        self.sync_pictures(out);
    }

    fn draw(&self, _: Role, pass: &mut Pass<'_>) {
        let ([opaque, alpha, add], quad) = self.drawn.expect("a registered producer");
        #[cfg(debug_assertions)]
        if self.fault(Fault2d::OneDrawPerRecord) {
            let keys: Vec<_> = self.debug.keys.iter().copied().collect();
            for key in keys.iter().cycle().take(pass.records() as usize) {
                let key = *key;
                let pipe = if key < sort::ALPHA_KEYS.start {
                    opaque
                } else {
                    alpha
                };
                pass.draw(Batch::new(pipe, quad).keys(key..key + 1));
            }
            return;
        }
        pass.draw(Batch::new(opaque, quad).keys(sort::OPAQUE_KEYS));
        pass.draw(
            self.particle_batch(Batch::new(alpha, quad).keys(sort::ALPHA_KEYS), Blend::Alpha),
        );
        pass.draw(self.particle_batch(Batch::new(add, quad).keys(sort::ADD_KEYS), Blend::Add));
    }

    fn layer(&mut self, binding: u32, layer: u32) -> &mut [u8] {
        match &mut self.layers {
            Some(layers) => layers.pixels(binding, layer),
            None => &mut [],
        }
    }

    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        let layers = self.layers.as_deref();
        if self
            .extras
            .as_deref()
            .is_some_and(|extras| extras.report(view, out, layers))
        {
            return;
        }
        match layers {
            Some(layers) => layers.report(view, out, false),
            None => report::place(view, out, &()),
        }
    }
}

#[cfg(test)]
#[path = "../tests/fields/mod.rs"]
mod fields;
