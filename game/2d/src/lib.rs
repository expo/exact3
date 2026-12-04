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

mod font;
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
mod text;

pub use exact_game_asset::Picture;
pub use font::{builtin_glyph, builtin_glyph_bitmap, glyph_bitmap, FONT_ATLAS_SIZE, GLYPH_SIZE};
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
pub use text::{Alignment, Glyph, GlyphSet, GlyphSetId, Text, TEXT_BYTES};

#[cfg(debug_assertions)]
use exact_game_core::data::OrderedSet;
use exact_game_core::data::Replaced;
use exact_game_core::math::{Vec2, Vec3};
use exact_game_core::{components, Owner};
use exact_game_render_core::{
    Batch, Blend as CoreBlend, Changes, Draw, Filter, GeometryId, Pass, PayloadId, Pipeline,
    PipelineId, Producer, Records, Registrar, Reported, Role, VertexFormat, ViewMath,
};

/// How two records on the same layer are ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Order {
    /// Ordered by the owner's world `y` at the tick: lower on screen draws later.
    Y,
    /// Ordered by an explicit key: higher keys draw later.
    Key(i32),
}

impl Default for Order {
    fn default() -> Order {
        Order::Key(0)
    }
}

/// How a sprite or shape joins what the target already holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Blend {
    /// Replaces what is behind it and writes depth.
    #[default]
    Opaque,
    /// Covers what is behind it by alpha, drawn after opaque records without writing depth.
    Alpha,
    /// Adds source colour times its alpha; destination alpha stays unchanged.
    Add,
}

/// Which rectangle of the atlas a [`Sprite`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Region {
    /// A cell of the atlas's uniform grid, counted along rows from the top left.
    Cell(u16),
    /// A sub-rectangle in atlas pixels from the top left.
    Rect {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    /// A rectangle `[x, y, width, height]` in pixels of a layer of the array sampled
    /// by `filter` (`Sprites::layers`).
    Layer {
        filter: Filter,
        layer: u32,
        rect: [u32; 4],
    },
    /// Rectangle `frame` of a picture from a file ([`Sprite::of`]): its index,
    /// or a named rectangle's key ([`Rectangle::frame`](exact_game_asset::Rectangle::frame)).
    /// It is drawn from where it arrived (`Sprites::pictures`): a named
    /// rectangle about its own pivot, a grid's cell or a whole picture about
    /// `Sprite::pivot`. Until it has arrived, for a frame past its picture's
    /// last, and for a picture a producer keeps as its own texture, it draws
    /// its placeholder: nothing, and in a development build a rectangle of
    /// magenta.
    Picture { picture: Picture, frame: u32 },
}

/// A textured quad drawn at its owner's pose.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Sprite {
    pub region: Region,
    pub size: Vec2,
    pub tint: [u8; 4],
    pub layer: i16,
    pub order: Order,
    pub blend: Blend,
    /// Point in the unit square placed at the pose: `(0.5, 0.5)` centre, `(0, 0)` bottom-left.
    pub pivot: Vec2,
    /// Mirrors texels horizontally (`flip[0]`) and vertically (`flip[1]`).
    pub flip: [bool; 2],
}

impl Sprite {
    /// An opaque, centered, unflipped sprite showing atlas grid `cell`.
    pub fn cell(cell: u16, size: Vec2) -> Sprite {
        Sprite {
            region: Region::Cell(cell),
            size,
            tint: [255; 4],
            layer: 0,
            order: Order::Key(0),
            blend: Blend::Opaque,
            pivot: Vec2::new(0.5, 0.5),
            flip: [false, false],
        }
    }

    /// An opaque, centered, unflipped sprite showing a pixel sub-rectangle.
    pub fn rect(x: u32, y: u32, width: u32, height: u32, size: Vec2) -> Sprite {
        Sprite {
            region: Region::Rect {
                x,
                y,
                width,
                height,
            },
            ..Sprite::cell(0, size)
        }
    }

    /// An opaque, centered, unflipped sprite showing a picture from a file: its
    /// first rectangle (its whole, or the first cell of its grid:
    /// [`Sprite::frame`]), or a named rectangle
    /// ([`Rectangle`](exact_game_asset::Rectangle)) about the pivot it states.
    pub fn of(shown: impl Shown) -> Sprite {
        let (picture, frame) = shown.shown();
        Sprite {
            region: Region::Picture { picture, frame },
            ..Sprite::cell(0, Vec2::ONE)
        }
    }

    /// The sprite of rectangle `frame` of its picture, counted along rows from
    /// the top left; a sprite of no picture is unchanged.
    pub fn frame(mut self, frame: u32) -> Sprite {
        if let Region::Picture { picture, .. } = self.region {
            self.region = Region::Picture { picture, frame };
        }
        self
    }

    /// An opaque, centered, unflipped sprite showing a rectangle `[x, y, width,
    /// height]` of a layer of the array sampled by `filter`, in layer pixels.
    pub fn in_layer(filter: Filter, layer: u32, rect: [u32; 4], size: Vec2) -> Sprite {
        Sprite {
            region: Region::Layer {
                filter,
                layer,
                rect,
            },
            ..Sprite::cell(0, size)
        }
    }
}
setters!(Sprite, region: Region, size: Vec2, tint: [u8; 4], layer: i16, order: Order, blend: Blend, pivot: Vec2, flip: [bool; 2]);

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

/// A texture a game provides as RGBA bytes, optionally cut into a uniform grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Atlas {
    size: [u32; 2],
    grid: [u32; 2],
    rgba: Vec<u8>,
}

impl Atlas {
    /// An atlas of `size` pixels, `grid` cells across and down, from RGBA bytes.
    ///
    /// # Panics
    /// When the bytes are not `size`'s pixels, or `grid` does not divide `size`.
    pub fn new(size: [u32; 2], grid: [u32; 2], rgba: Vec<u8>) -> Atlas {
        let [w, h] = size;
        let pixels = w as usize * h as usize;
        if !(pixels > 0 && rgba.len() == pixels * 4) {
            refusal::atlas_size(w, h, pixels * 4, rgba.len());
        }
        let [gw, gh] = grid;
        if !(gw > 0 && gh > 0 && w.is_multiple_of(gw) && h.is_multiple_of(gh)) {
            refusal::atlas_grid(gw, gh, w, h);
        }
        Atlas { size, grid, rgba }
    }

    /// A non-grid atlas of `size` pixels for [`Region::Rect`] sub-rectangles.
    pub fn from_rgba(size: [u32; 2], rgba: Vec<u8>) -> Atlas {
        Atlas::new(size, [1, 1], rgba)
    }

    /// An atlas whose cells are flat colours, `cell` pixels square, `columns` across.
    pub fn flat(cell: u32, columns: u32, colours: &[[u8; 4]]) -> Atlas {
        let rows = (colours.len() as u32).div_ceil(columns).max(1);
        let size = [cell * columns, cell * rows];
        let mut rgba = Vec::with_capacity((size[0] * size[1] * 4) as usize);
        for y in 0..size[1] {
            for x in 0..size[0] {
                let index = (y / cell * columns + x / cell) as usize;
                rgba.extend(colours.get(index).copied().unwrap_or([0; 4]));
            }
        }
        Atlas::new(size, [columns, rows], rgba)
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn cells(&self) -> u32 {
        self.grid[0] * self.grid[1]
    }
    pub fn colour(&self, cell: u32) -> [u8; 4] {
        let step = [self.size[0] / self.grid[0], self.size[1] / self.grid[1]];
        self.pixel(cell % self.grid[0] * step[0], cell / self.grid[0] * step[1])
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * self.size[0] + x) * 4) as usize;
        self.rgba[at..at + 4].try_into().expect("rgba pixel")
    }

    fn region_uv_and_colour(&self, region: Region, flip: [bool; 2]) -> ([f32; 4], [u8; 4]) {
        let [aw, ah] = self.size;
        let (x, y, w, h) = match region {
            Region::Cell(c) => {
                if (c as u32) >= self.cells() {
                    refusal::cell(c, self.cells());
                }
                let (sw, sh) = (aw / self.grid[0], ah / self.grid[1]);
                (
                    (c as u32 % self.grid[0]) * sw,
                    (c as u32 / self.grid[0]) * sh,
                    sw,
                    sh,
                )
            }
            Region::Rect {
                x,
                y,
                width,
                height,
            } => {
                if !(width > 0
                    && height > 0
                    && x.checked_add(width).is_some_and(|e| e <= aw)
                    && y.checked_add(height).is_some_and(|e| e <= ah))
                {
                    refusal::region(x, y, width, height, aw, ah);
                }
                (x, y, width, height)
            }
            // Sprites that asked for no layers, or for no pictures, have no picture for it.
            Region::Layer { rect, .. } => refusal::region(rect[0], rect[1], rect[2], rect[3], 0, 0),
            Region::Picture { .. } => {
                #[cfg(debug_assertions)]
                panic!("a sprite names a picture, and its sprites were given no shelf: build them with `Sprites::pictures`");
                #[allow(unreachable_code)]
                refusal::region(0, 0, 0, 0, 0, 0)
            }
        };
        (uv([x, y, w, h], self.size, flip), self.pixel(x, y))
    }
}

/// The texture coordinates of a pixel rectangle of a picture of `size` pixels.
#[inline(always)]
fn uv([x, y, w, h]: [u32; 4], [aw, ah]: [u32; 2], flip: [bool; 2]) -> [f32; 4] {
    let (mut u0, mut u1) = (x as f32 / aw as f32, (x + w) as f32 / aw as f32);
    let (mut v0, mut v1) = (y as f32 / ah as f32, (y + h) as f32 / ah as f32);
    if flip[0] {
        std::mem::swap(&mut u0, &mut u1);
    }
    if flip[1] {
        std::mem::swap(&mut v0, &mut v1);
    }
    [u0, v0, u1, v1]
}

const PAYLOAD: usize = 48;
const QUAD: [[f32; 2]; 6] = [
    [-0.5, -0.5],
    [0.5, -0.5],
    [0.5, 0.5],
    [-0.5, -0.5],
    [0.5, 0.5],
    [-0.5, 0.5],
];

pub(crate) fn encode_payload(
    a: [f32; 4],
    b: [f32; 4],
    c: [f32; 2],
    aux: u32,
    extra: u32,
) -> [u8; PAYLOAD] {
    let words = [
        a[0].to_bits(),
        a[1].to_bits(),
        a[2].to_bits(),
        a[3].to_bits(),
        b[0].to_bits(),
        b[1].to_bits(),
        b[2].to_bits(),
        b[3].to_bits(),
        c[0].to_bits(),
        c[1].to_bits(),
        aux,
        extra,
    ];
    let mut out = [0u8; PAYLOAD];
    for i in 0..12 {
        out[i * 4..i * 4 + 4].copy_from_slice(&words[i].to_le_bytes());
    }
    out
}

pub(crate) fn pack_word1(kind: u32, blend: Blend, order: Order, glyph: u8, layer: i16) -> u32 {
    let blend_bits = blend as u32;
    let y_flag = u32::from(matches!(order, Order::Y)) << 6;
    (kind & 0xF)
        | (blend_bits << 4)
        | y_flag
        | ((glyph as u32) << 8)
        | ((layer as u16 as u32) << 16)
}

pub(crate) fn opaque_alpha(name: &'static str, blend: Blend, alpha: u8) {
    if blend == Blend::Opaque && alpha != 255 {
        refusal::alpha(name);
    }
}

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

#[derive(Default)]
pub(crate) struct GlyphCache {
    #[cfg(debug_assertions)]
    indexed: Vec<u8>,
    slots: Vec<(PayloadId, [u8; PAYLOAD])>,
}

impl GlyphCache {
    pub(crate) fn get(&self, id: PayloadId) -> Option<&[u8; PAYLOAD]> {
        self.slots
            .binary_search_by_key(&id, |(held, _)| *held)
            .ok()
            .map(|at| &self.slots[at])
            .map(|(_, bytes)| bytes)
    }

    pub(crate) fn insert(&mut self, id: PayloadId, bytes: [u8; PAYLOAD], _indexed: bool) {
        #[cfg(debug_assertions)]
        if _indexed {
            self.indexed.resize(id.index() as usize + 1, 0);
        }
        match self.slots.binary_search_by_key(&id, |(held, _)| *held) {
            Ok(at) => self.slots[at] = (id, bytes),
            Err(at) => self.slots.insert(at, (id, bytes)),
        }
    }

    pub(crate) fn remove(&mut self, id: PayloadId) {
        if let Ok(at) = self.slots.binary_search_by_key(&id, |(held, _)| *held) {
            self.slots.remove(at);
        }
        if self.slots.is_empty() {
            self.slots.shrink_to_fit();
            #[cfg(debug_assertions)]
            {
                self.indexed = Vec::new();
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn allocated(&self) -> usize {
        self.slots.capacity() + self.indexed.capacity()
    }

    #[cfg(debug_assertions)]
    pub(crate) fn digest(&self) -> u64 {
        self.slots
            .iter()
            .flat_map(|(_, bytes)| bytes)
            .fold(0, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
            })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct GlyphStyle {
    pub blend: Blend,
    pub order: Order,
    pub layer: i16,
    pub sort: u64,
    pub parallax: u32,
}

pub(crate) struct GlyphRecord {
    pub part: u32,
    pub kind: u32,
    pub aux: u8,
    pub word0: [u8; 4],
    pub size_pivot: [f32; 4],
    pub uv: [f32; 4],
    pub offset: [f32; 2],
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

impl SyncState<'_> {
    fn fault(&self, fault: Fault2d) -> bool {
        has_fault(self.faults, fault)
    }

    fn faults(&self) -> u32 {
        self.faults
    }

    #[cfg(debug_assertions)]
    fn report_glyph_cache(&self, live: usize, allocated: usize, digest: u64) {
        if let Some(count) = &self.debug.glyph_cache {
            count.set(match self.debug.glyph_metric {
                1 => allocated,
                2 => digest as usize,
                _ => live,
            });
        }
    }

    pub(crate) fn sort_key(&self, blend: Blend, layer: i16, order: Order, y: f32) -> u64 {
        let faults = self.faults();
        let (eff_layer, eff_order) =
            if has_fault(faults, Fault2d::BlendedEntityOrder) && blend != Blend::Opaque {
                (0, Order::Key(0))
            } else if has_fault(faults, Fault2d::OrderByEntityIndex) && matches!(order, Order::Y) {
                (layer, Order::Key(0))
            } else {
                (layer, order)
            };
        if has_fault(faults, Fault2d::TruncatedOrder) {
            let order = match eff_order {
                Order::Key(k) => Order::Key(k.clamp(-16_777_216, 16_777_215)),
                Order::Y => Order::Y,
            };
            return sort::pack(blend, eff_layer, order, y) & !127;
        }
        sort::pack(blend, eff_layer, eff_order, y)
    }

    pub(crate) fn parallax_bits(&self, pixel: Option<&dyn Kind2d>, layer: i16) -> u32 {
        pixel.map_or(0, |p| p.parallax(layer, self.faults()).to_bits())
    }

    fn set_part(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
        sort: u64,
        payload: PayloadId,
        words: [u32; 2],
    ) {
        #[cfg(debug_assertions)]
        if self.fault(Fault2d::OneDrawPerRecord) {
            self.debug.keys.insert(sort);
        }
        let faults = self.faults();
        out.set(
            owner,
            part,
            Draw::new(sort)
                .payload(payload)
                .words(words)
                .ordered_by_pose(
                    (words[1] & FLAG_ORDER_Y) != 0
                        && !has_fault(faults, Fault2d::FullResort)
                        && !has_fault(faults, Fault2d::OwnerPoseNotifications),
                ),
        );
    }

    pub(crate) fn note_y(&mut self, order: Order, owner: &Owner) {
        #[cfg(debug_assertions)]
        if matches!(order, Order::Y) {
            self.debug.y_owners.insert(owner.clone());
        }
        #[cfg(not(debug_assertions))]
        let _ = (order, owner);
    }

    fn remove_part(out: &mut Records<'_>, owner: &Owner, part: u32) {
        if let Some(id) = out.remove(owner, part).and_then(|r| r.payload) {
            out.free_payload(id);
        }
    }

    pub(crate) fn glyph_style(
        &self,
        blend: Blend,
        order: Order,
        layer: i16,
        pixel: Option<&dyn Kind2d>,
        y: f32,
    ) -> GlyphStyle {
        GlyphStyle {
            blend,
            order,
            layer,
            sort: self.sort_key(blend, layer, order, y),
            parallax: self.parallax_bits(pixel, layer),
        }
    }

    #[inline(never)]
    pub(crate) fn put_glyph(
        &mut self,
        cache: &mut GlyphCache,
        out: &mut Records<'_>,
        owner: &Owner,
        style: &GlyphStyle,
        rec: &GlyphRecord,
    ) -> PayloadId {
        let bytes = encode_payload(rec.size_pivot, rec.uv, rec.offset, 0, style.parallax);
        let words = [
            u32::from_le_bytes(rec.word0),
            pack_word1(rec.kind, style.blend, style.order, rec.aux, style.layer),
        ];
        let existing = out.record(owner, rec.part);
        let rewrite = self.fault(if rec.kind == KIND_DIGIT {
            Fault2d::RewriteAllGlyphs
        } else {
            Fault2d::RewriteAllText
        });
        let same = !rewrite
            && existing.is_some_and(|r| {
                r.sort == style.sort
                    && r.words == words
                    && r.payload.and_then(|id| cache.get(id)) == Some(&bytes)
            });
        if !same {
            let payload = Self::upsert(out, existing.and_then(|r| r.payload), &bytes);
            cache.insert(payload, bytes, self.fault(Fault2d::PayloadIndexedText));
            self.set_part(out, owner, rec.part, style.sort, payload, words);
            payload
        } else {
            existing.and_then(|r| r.payload).expect("glyph payload")
        }
    }

    pub(crate) fn remove_glyph_part(
        &mut self,
        cache: &mut GlyphCache,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
    ) {
        if let Some(id) = out.remove(owner, part).and_then(|r| r.payload) {
            if !self.fault(Fault2d::LeakTextCache) {
                cache.remove(id);
            }
            out.free_payload(id);
        }
    }

    fn sync_sprite(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        sprite: Option<&Sprite>,
        extra: u32,
        extras: Option<&dyn Extras>,
        y: f32,
    ) {
        self.sprite_part(
            out,
            owner,
            PART_SPRITE,
            sprite,
            Vec2::ZERO,
            y,
            extra,
            extras,
        );
    }

    /// Writes an atlas sprite for a producer's stable part at a local offset.
    /// The producer owns the part namespace and removes every part it retires.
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
        extras: Option<&dyn Extras>,
    ) -> Option<PayloadId> {
        let held = out.record(owner, part).and_then(|r| r.payload);
        let pending = self.layers.and_then(|l| l.pending());
        if let (Some(pending), Some(id)) = (pending, held) {
            pending.replace(out, id, None, sprite.is_none());
        }
        let Some(s) = sprite else {
            Self::remove_part(out, owner, part);
            return None;
        };
        if !self.fault(Fault2d::SkipRefusals) {
            opaque_alpha("Sprite tint", s.blend, s.tint[3]);
        }
        let (region, mut pivot, flip) = if self.fault(Fault2d::IgnoreFlipPivotRegion) {
            (Region::Cell(0), Vec2::new(0.5, 0.5), [false, false])
        } else {
            (s.region, s.pivot, s.flip)
        };
        // A layer's sprite adds its kind and its layer to the record's word; a
        // picture's is placed where it arrived, and draws nothing until it has.
        let placed = self.resolve_region(region, flip, &mut pivot);
        let (uv, sample, picture) = placed.unwrap_or_else(|| {
            let picture = self.layers.map_or(13, |l| l.picture_word(region));
            (
                [
                    0.0,
                    0.0,
                    0.0,
                    if cfg!(debug_assertions) { 1.0 } else { 0.0 },
                ],
                [0; 4],
                picture,
            )
        });
        let extra_word = if extra != 0 {
            extra
        } else if let Some(extras) = extras {
            extras.parallax(s.layer, self.faults()).to_bits()
        } else {
            0
        };
        let bytes = encode_payload(
            [s.size.x, s.size.y, pivot.x, pivot.y],
            uv,
            [offset.x, offset.y],
            u32::from_le_bytes(sample),
            extra_word,
        );
        let payload = Self::upsert(out, held, &bytes);
        if let Some(pending) = pending.filter(|_| placed.is_none()) {
            pending.replace(
                out,
                payload,
                Some(late::PicturePayload {
                    region,
                    flip,
                    bytes,
                }),
                false,
            );
        }
        let mut sort = self.sort_key(s.blend, s.layer, s.order, y);
        if self.fault(Fault2d::BatchPerBinding) {
            sort |= u64::from((picture & 0xF).saturating_sub(10)) << 46;
        }
        let words = [
            u32::from_le_bytes(s.tint),
            pack_word1(KIND_SPRITE, s.blend, s.order, 0, s.layer) | picture,
        ];
        self.set_part(out, owner, part, sort, payload, words);
        self.note_y(s.order, owner);
        Some(payload)
    }

    fn upsert(out: &mut Records<'_>, held: Option<PayloadId>, bytes: &[u8; PAYLOAD]) -> PayloadId {
        match held {
            Some(id) => {
                out.update_payload(id, bytes);
                id
            }
            None => out.payload(bytes),
        }
    }

    #[cfg(debug_assertions)]
    fn rekey_part(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
        y: f32,
        force: bool,
        ignore_y: bool,
    ) -> bool {
        let Some(rec) = out.record(owner, part) else {
            return false;
        };
        if (rec.words[1] & FLAG_ORDER_Y) != 0 {
            let next = if ignore_y {
                rec.sort
            } else {
                sort::rekey_y(rec.sort, y)
            };
            if force || next != rec.sort {
                self.set_part(
                    out,
                    owner,
                    part,
                    next,
                    rec.payload.expect("payload"),
                    rec.words,
                );
            }
        }
        true
    }

    #[cfg(debug_assertions)]
    fn rekey_owner_y(
        &mut self,
        extras: Option<&dyn Extras>,
        out: &mut Records<'_>,
        owner: &Owner,
        y: f32,
        force: bool,
    ) {
        let ignore = self.fault(Fault2d::OrderByEntityIndex);
        self.rekey_part(out, owner, PART_SPRITE, y, force, ignore);
        self.rekey_part(out, owner, PART_SHAPE, y, force, ignore);
        self.rekey_part(out, owner, PART_RIM, y, force, ignore);
        let mut idx = 0;
        while self.rekey_part(out, owner, PART_NUMBER_BASE + idx, y, force, ignore) {
            idx += 1;
        }
        if let Some(meta) = out.record(owner, PART_TEXT_META).and_then(|r| r.payload) {
            self.rekey_part(out, owner, PART_TEXT_META, y, force, ignore);
            if let Some(parts) = extras.and_then(|e| e.text_parts(meta)) {
                for part in parts {
                    self.rekey_part(out, owner, part, y, force, ignore);
                }
            }
        }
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
        let mut wgsl = shader::source(parts);
        if let Some(extras) = &self.extras {
            wgsl = extras.patch_shader(wgsl, faults);
        }
        if let Some(layers) = &self.layers {
            wgsl = layers.register(r, wgsl, self.layer_kinds);
        }
        if cutout {
            wgsl = wgsl.replaced(
                "return select(s, vec4f(s.rgb, 1.0), blend == 0u);",
                "if (blend == 0u && s.a < 0.5) { discard; } return select(s, vec4f(s.rgb, 1.0), blend == 0u);",
            );
        }
        #[cfg(debug_assertions)]
        if let Some(seed) = self.debug.depth_seed {
            wgsl = shader::seed_depth(wgsl, seed);
        }
        r.shader(wgsl);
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

#[allow(clippy::too_many_arguments)]
fn sync_parts(
    atlas: &Atlas,
    layers: Option<&dyn layers::Pictures>,
    debug: &mut DebugState,
    extras: &mut Option<Box<dyn Extras>>,
    faults: u32,
    extra: u32,
    changes: &Changes<'_>,
    out: &mut Records<'_>,
) {
    let mut state = SyncState {
        atlas,
        layers,
        faults,
        debug,
    };
    for (owner, sprite) in changes.of::<Sprite>() {
        state.sync_sprite(
            out,
            owner,
            sprite,
            extra,
            extras.as_deref(),
            changes.translation(owner).y,
        );
    }
    if let Some(extras) = extras {
        extras.sync(&mut state, changes, out);
    }
    #[cfg(debug_assertions)]
    if state.fault(Fault2d::FullResort) && changes.changed_poses().next().is_some() {
        for owner in state.debug.y_owners.iter().cloned().collect::<Vec<_>>() {
            state.rekey_owner_y(extras.as_deref(), out, &owner, 0.0, true);
        }
        return;
    }
    #[cfg(debug_assertions)]
    for (owner, _) in changes.changed_poses() {
        let y = changes.translation(owner).y;
        state.rekey_owner_y(extras.as_deref(), out, owner, y, false);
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
