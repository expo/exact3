//! Pictures a host writes after start, in layers of two array textures (LLP 1183.006
//! B9): one sampled nearest and one linear, each bound only when a game asks for it.
//! A record's kind names the array and its glyph byte the layer, so sprites of
//! either array and of the computed atlas are one ordered batch.
//!
//! A picture a producer keeps as its own texture (a tile atlas, a glyph set's
//! image: B4) is an array of one layer of its own, the size of its file. The
//! producer names it on the shelf as it is added ([`Shelf::keep`]), registers
//! that array and no other producer's, and arrival writes the picture into
//! every array it is kept in. A tile atlas is sampled where the computed atlas
//! would be; a glyph picture's cells are placed past the text kind's atlas,
//! where the vertex stage finds them and samples the picture instead.

use crate::{Region, refusal};
use exact_game_asset::record::ReadSeed;
use exact_game_asset::{Arrival, Missed, NAMED, Place, Sampling, Shelf, Target};
use exact_game_core::data::Replaced;
#[cfg(not(exact_baked_shaders))]
use exact_game_core::data::{decimal, text};
use exact_game_core::math::Vec2;
use exact_game_render_core::{Filter, Registrar, Renderer, Reported, ViewMath};
use std::cell::RefCell;
use std::rc::Rc;

/// The most layers an array holds: WebGPU's least limit, and what a record's byte names.
pub const MAX_LAYERS: u32 = 256;
/// A record's kind for a sprite of the nearest array, then of the linear one.
pub(crate) const KIND_NEAREST: u32 = 11;
pub(crate) const KIND_LINEAR: u32 = 12;
/// A record's kind for the placeholder a development build draws: a rectangle
/// of its tint, sampling nothing (the shader's `kind == 13u`).
#[cfg(debug_assertions)]
pub(crate) const KIND_PLACEHOLDER: u32 = 13;
/// The region a development build's placeholder is drawn as: no picture's.
#[cfg(debug_assertions)]
pub(crate) const PLACEHOLDER: Region = Region::Picture {
    picture: exact_game_asset::Picture(u64::MAX),
    frame: u32::MAX,
};
const BINDINGS: [u32; 2] = [6, 7];
const NAMES: [&str; 2] = ["sprites.nearest", "sprites.linear"];
/// The binding of the array a kept tile atlas is sampled from, and of the
/// first glyph picture's.
const ATLAS: u32 = 9;
const GLYPHS: u32 = 10;
/// The glyph pictures one producer's text kind draws from, at most.
const MOST_GLYPH_PICTURES: usize = 4;
/// How far apart, in pixels past the text kind's atlas and a pixel more, the
/// cells of two glyph pictures are placed: the largest glyph image.
pub(crate) const GLYPH_STRIDE: u32 = 8_192;

/// What only sprites that ask for layers reach (`Sprites::layers`): a page whose
/// sprites ask for none links none of it.
pub(crate) trait Pictures: crate::report::Sample + 'static {
    fn ask(&mut self, filter: Filter, layers: Layers);
    fn shelve(&mut self, shelf: Shelf);
    fn waiting(&mut self, pending: Box<dyn crate::late::PendingPictures>);
    fn pending(&self) -> Option<&dyn crate::late::PendingPictures>;
    fn picture_word(&self, region: Region) -> u32;
    fn shelf(&self) -> Option<(&Shelf, &Rc<RefCell<GlyphPictures>>)>;
    /// States that the producer's computed atlas is the picture `handle`.
    fn keep_atlas(&mut self, handle: u64, size: [u32; 2]);
    /// States that the text kind draws glyphs from the picture `handle`: the
    /// sets its pictures' glyph sets are given to, and whether it is the
    /// producer's first glyph picture.
    fn keep_glyphs(&mut self, handle: u64, size: [u32; 2]) -> (Rc<RefCell<GlyphPictures>>, u32);
    /// Registers the arrays and returns the shader that samples them.
    fn register(&self, r: &mut Registrar<'_>, source: String, hook: Option<LayerKinds>) -> String;
    /// A sprite of a layer or a picture: none for a picture not arrived. A
    /// named rectangle sets `pivot` to its own, mirrored with its texels.
    fn place(
        &self,
        region: Region,
        flip: [bool; 2],
        pivot: &mut Vec2,
    ) -> Option<([f32; 4], [u8; 4], u32)>;
    /// The pixels kept of a layer.
    fn pixels(&mut self, binding: u32, layer: u32) -> &mut [u8];
    /// The look report of the sprites, plain or pixel art, reading a layered
    /// sprite's colour from the pixels kept now.
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>, pixel_art: bool);
}

/// A picture a producer keeps as its own texture, and its pixels.
pub(crate) struct Kept {
    handle: u64,
    size: [u32; 2],
    pixels: Vec<u8>,
}

impl Kept {
    fn new(handle: u64, size: [u32; 2]) -> Kept {
        let pixels = vec![0; size[0] as usize * size[1] as usize * 4];
        Kept {
            handle,
            size,
            pixels,
        }
    }
}

/// What the text kind's glyph sets from pictures share with the arrays: each
/// set, the place of its picture among the producer's glyph pictures and the
/// picture's size; and the text kind's computed atlas, past which the
/// pictures' cells are placed.
#[derive(Default)]
pub(crate) struct GlyphPictures {
    pub sets: Vec<crate::pictures::Pending>,
    pub atlas: [u32; 2],
}

/// The nearest array's layers and the linear array's, each where asked for, and
/// the shelf that places pictures by handle in them; and the pictures this
/// producer keeps as its own.
#[derive(Default)]
pub(crate) struct Arrays {
    layers: [Option<Layers>; 2],
    shelf: Option<Shelf>,
    pending: Option<Box<dyn crate::late::PendingPictures>>,
    atlas: Option<Kept>,
    glyphs: Vec<Kept>,
    glyph_sets: Rc<RefCell<GlyphPictures>>,
    /// The named rectangles a sprite named and its picture did not have.
    #[cfg(debug_assertions)]
    warned: RefCell<Vec<(u64, u32)>>,
}

impl Pictures for Arrays {
    fn waiting(&mut self, pending: Box<dyn crate::late::PendingPictures>) {
        self.pending = Some(pending);
    }
    fn pending(&self) -> Option<&dyn crate::late::PendingPictures> {
        self.pending.as_deref()
    }
    fn picture_word(&self, region: Region) -> u32 {
        let Region::Picture { picture, .. } = region else {
            return 0;
        };
        if self.pending.is_none() && self.shelf.as_ref().is_some_and(|s| !s.ready()) {
            refusal::picture_wait();
        }
        let Some(entry) = self.shelf.as_ref().and_then(|s| s.entry(picture.0)) else {
            return 13;
        };
        match entry.place {
            Place::Own if self.atlas.as_ref().is_some_and(|k| k.handle == picture.0) => 0,
            Place::Nearest => KIND_NEAREST | entry.layer << 8,
            Place::Linear => KIND_LINEAR | entry.layer << 8,
            _ => 13,
        }
    }

    fn shelf(&self) -> Option<(&Shelf, &Rc<RefCell<GlyphPictures>>)> {
        self.shelf.as_ref().map(|shelf| (shelf, &self.glyph_sets))
    }

    fn ask(&mut self, filter: Filter, layers: Layers) {
        self.layers[of(filter)] = Some(layers);
    }

    fn shelve(&mut self, shelf: Shelf) {
        self.shelf = Some(shelf);
    }

    fn keep_atlas(&mut self, handle: u64, size: [u32; 2]) {
        self.atlas = Some(Kept::new(handle, size));
    }

    fn keep_glyphs(&mut self, handle: u64, size: [u32; 2]) -> (Rc<RefCell<GlyphPictures>>, u32) {
        let at = match self.glyphs.iter().position(|g| g.handle == handle) {
            Some(at) => at,
            None if self.glyphs.len() < MOST_GLYPH_PICTURES => {
                self.glyphs.push(Kept::new(handle, size));
                self.glyphs.len() - 1
            }
            None => panic!(
                "one producer's text draws glyph sets from four pictures at most: bake the glyphs of several sets into one picture"
            ),
        };
        (self.glyph_sets.clone(), at as u32)
    }

    /// Registers each array asked for, the linear sampler with the linear array, and
    /// the shader that declares them and samples a sprite of either at its layer, by
    /// explicit level so the choice may be made per fragment; and the arrays of
    /// the pictures this producer keeps, each named on the shelf as it is.
    fn register(&self, r: &mut Registrar<'_>, source: String, hook: Option<LayerKinds>) -> String {
        if let Some(pending) = &self.pending {
            pending.register(r);
        }
        let layers = &self.layers;
        for (i, l) in layers.iter().enumerate() {
            if let Some(l) = l {
                r.array(BINDINGS[i], NAMES[i], l.size, l.count);
            }
        }
        if layers[1].is_some() {
            r.sampler(8, Filter::Linear);
        }
        let shelf = self.shelf.as_ref();
        let kept = self.atlas.is_some() && shelf.is_some();
        let present = [
            layers[0].is_some(),
            layers[1].is_some(),
            kept,
            hook.is_some(),
        ];
        r.shader_part(7, &present.map(u32::from));
        #[cfg(debug_assertions)]
        if shelf.is_some_and(|s| s.seeded(ReadSeed::PlaceholderSampled)) {
            r.shader_part(10, &[]);
        }
        #[cfg(debug_assertions)]
        if shelf.is_some_and(|s| s.seeded(ReadSeed::GlyphIndexEachVertex)) {
            r.shader_part(11, &[]);
        }
        if let (false, true) = (self.glyphs.is_empty(), shelf.is_some()) {
            r.shader_part(8, &self.glyph_sets.borrow().atlas);
            for g in &self.glyphs {
                r.shader_part(9, &g.size);
            }
        }
        #[cfg(not(exact_baked_shaders))]
        let mut source = {
            let mut declared = String::from("@group(1) @binding(2) var sprite_sampler: sampler;");
            let mut sampled = String::new();
            let arrays = [
                ("sprite_nearest", "sprite_sampler", KIND_NEAREST),
                ("sprite_linear", "sprite_linear_sampler", KIND_LINEAR),
            ];
            for (i, (texture, sampler, kind)) in arrays.into_iter().enumerate() {
                if layers[i].is_none() {
                    continue;
                }
                let binding = BINDINGS[i];
                let (binding, kind) = (decimal(binding.into()), decimal(kind.into()));
                declared += &text(&[
                    "\n@group(1) @binding(",
                    &binding,
                    ") var ",
                    texture,
                    ": texture_2d_array<f32>;",
                ]);
                sampled += &text(&[
                    "    if (kind == ",
                    &kind,
                    "u) { let s = textureSampleLevel(",
                    texture,
                    ", ",
                    sampler,
                    ", in.uv_or_local, (in.meta_word >> 8u) & 0xffu, 0.0) * in.colour; return select(s, vec4f(s.rgb, 1.0), blend == 0u); }\n",
                ]);
            }
            if layers[1].is_some() {
                declared += "\n@group(1) @binding(8) var sprite_linear_sampler: sampler;";
            }
            // The placeholder's path, in every build so a delivery's shader is a
            // development build's: only a development build draws one.
            let placeholder = "    if (kind == 13u) { return in.colour; }\n";
            #[cfg(debug_assertions)]
            let placeholder = match self
                .shelf
                .as_ref()
                .filter(|s| s.seeded(ReadSeed::PlaceholderSampled))
            {
                Some(_) => {
                    "    if (kind == 13u) { return textureSampleLevel(sprite_atlas, sprite_sampler, in.uv_or_local, 0.0) * in.colour; }\n"
                }
                None => placeholder,
            };
            sampled += placeholder;
            sampled += "    if (kind == 0u) {";
            let source = layer_kinds(source, hook).replaced(
            "    out.meta_word = record.word1;",
            "    out.meta_word = record.word1;\n    if ((kind == 0u || kind == 11u || kind == 12u || kind == 13u) && p.b.x == p.b.z) {\n        out.colour = vec4f(1.0, 0.0, 1.0, out.colour.a);\n        out.meta_word = (record.word1 & ~15u) | 13u;\n        if (p.b.w == 0.0) { out.position = vec4f(2.0, 2.0, 2.0, 1.0); }\n    }",
        );
            let source = source
                .replaced(
                    "@group(1) @binding(2) var sprite_sampler: sampler;",
                    &declared,
                )
                .replaced("    if (kind == 0u) {", &sampled);
            source
        };
        #[cfg(exact_baked_shaders)]
        let _ = (&source, hook);
        let shelf = self.shelf.as_ref();
        #[cfg(debug_assertions)]
        if let Some(shelf) = shelf.filter(|s| s.seeded(ReadSeed::SecondRegistration)) {
            for (i, o) in shelf.kept().into_iter().enumerate() {
                r.array(20 + i as u32, o.name, o.size, 1);
            }
        }
        // Each pattern is a literal: a pattern known only at run time would
        // link the standard library's one-byte replacement into every page.
        if let (Some(kept), Some(shelf)) = (&self.atlas, shelf) {
            r.array(ATLAS, shelf.keep(kept.handle, kept.size), kept.size, 1);
            #[cfg(not(exact_baked_shaders))]
            {
                source = source
                    .replaced(
                        "textureSampleLevel(sprite_atlas, sprite_sampler, in.uv_or_local, 0.0)",
                        "textureSampleLevel(sprite_atlas_kept, sprite_sampler, in.uv_or_local, 0, 0.0)",
                    )
                    .replaced(
                        "struct VertexOut",
                        "@group(1) @binding(9) var sprite_atlas_kept: texture_2d_array<f32>;\nstruct VertexOut",
                    );
            }
        }
        if let (false, Some(shelf)) = (self.glyphs.is_empty(), shelf) {
            #[cfg(not(exact_baked_shaders))]
            {
                source = self.register_glyphs(r, shelf, source);
            }
            #[cfg(exact_baked_shaders)]
            {
                for (i, g) in self.glyphs.iter().enumerate() {
                    r.array(GLYPHS + i as u32, shelf.keep(g.handle, g.size), g.size, 1);
                }
            }
        }
        #[cfg(not(exact_baked_shaders))]
        {
            source
        }
        #[cfg(exact_baked_shaders)]
        {
            String::new()
        }
    }

    /// A sprite of a layer: its texture coordinates, its rectangle's first pixel
    /// (`x | y << 16`, where the look report reads its colour), and its record's
    /// kind and layer byte as they are added to the record's word. A named
    /// rectangle is drawn about its pivot, a point from its top left corner in
    /// its pixels, mirrored where its texels are. A picture this producer keeps
    /// as its atlas is drawn as the atlas is; one another producer keeps draws
    /// the placeholder.
    fn place(
        &self,
        region: Region,
        flip: [bool; 2],
        pivot: &mut Vec2,
    ) -> Option<([f32; 4], [u8; 4], u32)> {
        let (filter, layer, rect) = match region {
            Region::Layer {
                filter,
                layer,
                rect,
            } => (filter, layer, rect),
            #[cfg(debug_assertions)]
            PLACEHOLDER => return Some(([0.0, 0.0, 1.0, 1.0], [255; 4], KIND_PLACEHOLDER)),
            Region::Picture { picture, frame } => {
                let shelf = self.shelf.as_ref()?;
                let Some(found) = shelf.find(picture.0, frame) else {
                    #[cfg(debug_assertions)]
                    self.missing(shelf, picture.0, frame);
                    return None;
                };
                let r = found.rect;
                if frame & NAMED != 0 || shelf.seeded(ReadSeed::PivotEveryPicture) {
                    let at = [
                        r.pivot[0] as f32 / r.w as f32,
                        1.0 - r.pivot[1] as f32 / r.h as f32,
                    ];
                    let [x, y] = [0, 1].map(|i| [at[i], 1.0 - at[i]][usize::from(flip[i])]);
                    *pivot = Vec2::new(x, y);
                }
                let rect = [r.x, r.y, r.w, r.h];
                if found.place == Place::Own {
                    let kept = self.atlas.as_ref().filter(|k| k.handle == picture.0)?;
                    let at = (r.y as usize * kept.size[0] as usize + r.x as usize) * 4;
                    let colour = kept.pixels.get(at..at + 4)?.try_into().ok()?;
                    return Some((crate::uv(rect, kept.size, flip), colour, 0));
                }
                let linear = found.sampling == Sampling::Linear;
                (
                    [Filter::Nearest, Filter::Linear][usize::from(linear)],
                    found.layer,
                    rect,
                )
            }
            _ => unreachable!("a sprite of the atlas is placed by the atlas"),
        };
        let [x, y, w, h] = rect;
        let l = self.layers[of(filter)].as_ref();
        let (count, size) = l.map_or((0, [0, 0]), |l| (l.count, l.size));
        let inside = |at: u32, len: u32, side: u32| {
            len > 0 && at.checked_add(len).is_some_and(|e| e <= side)
        };
        if !(layer < count && inside(x, w, size[0]) && inside(y, h, size[1])) {
            refusal::layer(layer, count, size[0], size[1]);
        }
        let kind = [KIND_NEAREST, KIND_LINEAR][of(filter)];
        let at = (x | y << 16).to_le_bytes();
        Some((crate::uv(rect, size, flip), at, kind | layer << 8))
    }

    fn report(&self, view: &ViewMath, out: &mut Reported<'_>, pixel_art: bool) {
        match pixel_art {
            true => crate::pixel::report(view, out, self),
            false => crate::report::place(view, out, self),
        }
    }

    /// The pixels kept of a layer, for the core to write into and copy from.
    fn pixels(&mut self, binding: u32, layer: u32) -> &mut [u8] {
        let kept = match binding {
            ATLAS => self.atlas.as_mut(),
            b if b >= GLYPHS => self.glyphs.get_mut((b - GLYPHS) as usize),
            _ => None,
        };
        if let Some(kept) = kept {
            return &mut kept.pixels;
        }
        let i = BINDINGS.iter().position(|&b| b == binding);
        let Some(l) = i.and_then(|i| self.layers[i].as_mut()) else {
            return &mut [];
        };
        let bytes = l.size[0] as usize * l.size[1] as usize * 4;
        let at = layer as usize * bytes;
        &mut l.pixels[at..at + bytes]
    }
}

impl Arrays {
    /// Registers an array for each glyph picture and the shader that samples
    /// one: the vertex stage finds a glyph's cell a pixel past the text kind's
    /// atlas (`GLYPH_STRIDE` apart a picture), recovers its pixels exactly,
    /// and hands the fragment stage the picture's coordinates and which it is.
    #[cfg(not(exact_baked_shaders))]
    fn register_glyphs(&self, r: &mut Registrar<'_>, shelf: &Shelf, source: String) -> String {
        let [aw, ah] = self.glyph_sets.borrow().atlas;
        let mut declared = String::new();
        let mut sizes = String::new();
        let mut sampled = String::new();
        for (i, g) in self.glyphs.iter().enumerate() {
            let binding = GLYPHS + i as u32;
            r.array(binding, shelf.keep(g.handle, g.size), g.size, 1);
            let [w, h] = g.size;
            let (binding, n) = (decimal(binding.into()), decimal(i as u64 + 1));
            declared += &text(&[
                "@group(1) @binding(",
                &binding,
                ") var glyph_kept_",
                &n,
                ": texture_2d_array<f32>;\n",
            ]);
            sizes += &text(&[
                "vec2f(",
                &decimal(w.into()),
                ".0, ",
                &decimal(h.into()),
                ".0), ",
            ]);
            sampled += &text(&[
                "        if (in.glyph_kept == ",
                &n,
                "u) { s = textureSampleLevel(glyph_kept_",
                &n,
                ", sprite_sampler, in.uv_or_local, 0, 0.0); }\n",
            ]);
        }
        let last = self.glyphs.len() - 1;
        // The picture is the one the cell's left edge is in, the same at every
        // corner: a cell may end on its picture's right edge, where the next
        // picture's place begins.
        let (aw, ah, stride) = (
            decimal(aw.into()),
            decimal(ah.into()),
            decimal(GLYPH_STRIDE.into()),
        );
        let vertex = text(&[
            "    let left = round(p.b.x * ",
            &aw,
            ".0) - (",
            &aw,
            ".0 + 1.0);\n    if (kind == 9u && left >= 0.0) {\n        let i = min(u32(left) / ",
            &stride,
            "u, ",
            &decimal(last as u64),
            "u);\n        var sizes = array<vec2f, ",
            &decimal(last as u64 + 1),
            ">(",
            &sizes,
            ");\n        let kept = round(out.uv_or_local * vec2f(",
            &aw,
            ".0, ",
            &ah,
            ".0)) - vec2f(",
            &aw,
            ".0 + 1.0 + f32(i * ",
            &stride,
            "u), 0.0);\n        out.glyph_kept = i + 1u;\n        out.uv_or_local = kept / sizes[i];\n    }\n    out.position = depth_2d(out.position, record.word1);",
        ]);
        #[cfg(debug_assertions)]
        let vertex = match shelf.seeded(ReadSeed::GlyphIndexEachVertex) {
            true => vertex.replaced(
                "u32(left)",
                &text(&[
                    "u32(round(out.uv_or_local.x * ",
                    &aw,
                    ".0) - (",
                    &aw,
                    ".0 + 1.0))",
                ]),
            ),
            false => vertex,
        };
        source
            .replaced("struct VertexOut", &text(&[&declared, "struct VertexOut"]))
            .replaced(
                "    @location(3) @interpolate(flat) meta_word: u32,",
                "    @location(3) @interpolate(flat) meta_word: u32,\n    @location(4) @interpolate(flat) glyph_kept: u32,",
            )
            .replaced(
                "    out.position = depth_2d(out.position, record.word1);",
                &vertex,
            )
            .replaced(
                "        let s = textureSampleLevel(text_atlas, sprite_sampler, in.uv_or_local, 0.0) * in.colour;",
                &text(&[
                    "        var s = textureSampleLevel(text_atlas, sprite_sampler, in.uv_or_local, 0.0);\n",
                    &sampled,
                    "        s = s * in.colour;",
                ]),
            )
    }

    /// Warns, once each, of a frame its picture does not have once the picture
    /// has arrived: a saved frame past a sheet baked again smaller, or a saved
    /// name its picture's rectangles no longer hold. A picture that has not
    /// arrived is no warning.
    #[cfg(debug_assertions)]
    fn missing(&self, shelf: &Shelf, picture: u64, frame: u32) {
        let arrived = shelf.find(picture, 0).is_some() || shelf.seeded(ReadSeed::WarnUnarrived);
        let mut warned = self.warned.borrow_mut();
        if !arrived || warned.contains(&(picture, frame)) {
            return;
        }
        warned.push((picture, frame));
        match frame & NAMED != 0 {
            true => eprintln!(
                "warning: a sprite names a rectangle (key {:#x}) that the picture {picture:#018x} does not have, and draws its placeholder: the rectangle was renamed or removed since the name was saved; name one the picture has",
                frame & !NAMED
            ),
            false => eprintln!(
                "warning: a sprite shows frame {frame} of the picture {picture:#018x}, past its last, and draws its placeholder: the picture was baked again with fewer frames since the frame was saved; show a frame the picture has"
            ),
        }
    }
}

/// A layered sprite's colour is the pixel kept now at the place its payload holds
/// (`x | y << 16`); any other record's is the sample its payload holds.
impl crate::report::Sample for Arrays {
    fn bounds(
        &self,
        posed: &exact_game_render_core::Posed<'_>,
    ) -> Option<([f32; 4], i32, [u8; 4], f32)> {
        let p: &[u8; 48] = posed.payload.try_into().ok()?;
        let pending =
            matches!(posed.record.words[1] & 15, 0 | 11 | 12 | 13) && p[16..20] == p[24..28];
        if pending && !cfg!(debug_assertions) {
            return None;
        }
        let mut bounds = crate::report::local_bounds(posed, self)?;
        if pending {
            bounds.2 = [255, 0, 255, posed.record.words[0].to_le_bytes()[3]];
        }
        Some(bounds)
    }
    fn sample(&self, word1: u32, held: [u8; 4]) -> [u8; 4] {
        let kind = word1 & 0xF;
        let l = self.layers[usize::from(kind == KIND_LINEAR)].as_ref();
        let Some(l) = l.filter(|_| kind == KIND_NEAREST || kind == KIND_LINEAR) else {
            return held;
        };
        let (layer, at) = ((word1 >> 8) & 0xFF, u32::from_le_bytes(held));
        let [x, y] = [at & 0xFFFF, at >> 16];
        let at = ((layer * l.size[1] + y) as usize * l.size[0] as usize + x as usize) * 4;
        l.pixels[at..at + 4].try_into().expect("rgba pixel")
    }
}

/// The layers of one kind, and the pixels the producer keeps of them.
pub(crate) struct Layers {
    size: [u32; 2],
    count: u32,
    pixels: Vec<u8>,
}

/// The nearest array's place, then the linear one's.
fn of(filter: Filter) -> usize {
    usize::from(filter == Filter::Linear)
}

impl Layers {
    /// `count` layers of `size` pixels, transparent.
    pub(crate) fn new(count: u32, size: [u32; 2]) -> Layers {
        if count == 0 || count > MAX_LAYERS || size.contains(&0) {
            refusal::layers(count, MAX_LAYERS, size[0], size[1]);
        }
        let bytes = size[0] as usize * size[1] as usize * 4 * count as usize;
        let pixels = vec![0; bytes];
        Layers {
            size,
            count,
            pixels,
        }
    }
}

/// Writes `rgba`, four bytes a pixel row by row, into the rectangle `[x, y, width,
/// height]` of a layer of the `filter` array of the renderer's sprites: they keep
/// it, and the frames that follow write it to the device, at most the renderer's
/// bound a frame (`Renderer::layer_bound`).
///
/// # Panics
/// As `Renderer::write_layer`: when the sprites asked for no such layer, or the
/// rectangle or the bytes do not fit it.
pub fn write(renderer: &mut Renderer, filter: Filter, layer: u32, rect: [u32; 4], rgba: &[u8]) {
    renderer.write_layer(NAMES[of(filter)], layer, rect, rgba);
}

/// One step of `arrival` into the renderer's sprites ([`write`]), and into the
/// producers that keep pictures as their own: true once every record of
/// `start` is written.
pub fn arrive(renderer: &mut Renderer, arrival: &mut Arrival) -> Result<bool, Missed> {
    arrival.step(&mut |target, rect, rows| write_rows(renderer, target, rect, rows))
}

/// Writes rows arrival gives into where they go: a layer of an array of
/// pictures, or an array a producer keeps a picture in.
pub fn write_rows(renderer: &mut Renderer, target: Target, rect: [u32; 4], rows: &[u8]) {
    match target {
        Target::Array(sampling, layer) => {
            renderer.write_layer(NAMES[sampling as usize], layer, rect, rows)
        }
        Target::Own(name) => renderer.write_layer(name, 0, rect, rows),
    }
}

pub(crate) type LayerKinds = fn(String) -> String;

impl crate::Sprites {
    /// Installs the layer shader hook for a producer whose shader has a particle vertex.
    #[doc(hidden)]
    pub fn particle_layers(mut self) -> Self {
        self.layer_kinds = Some(particle_layer_kinds);
        self
    }
}

#[cfg(any(not(exact_baked_shaders), test))]
fn layer_kinds(source: String, hook: Option<LayerKinds>) -> String {
    match hook {
        Some(hook) => hook(source),
        None => source.replaced("if (kind <= 1u", "if (kind <= 1u || kind >= 11u"),
    }
}

/// Particle kinds follow the layer kinds; their vertex entry is the opt-in marker.
fn particle_layer_kinds(source: String) -> String {
    let marker = b"fn particle_vertex(";
    if source
        .as_bytes()
        .windows(marker.len())
        .any(|part| part == marker)
    {
        source.replaced(
            "if (kind <= 1u",
            "if (kind <= 1u || kind == 11u || kind == 12u",
        )
    } else {
        source.replaced("if (kind <= 1u", "if (kind <= 1u || kind >= 11u")
    }
}

#[cfg(test)]
mod seam_tests {
    fn check(seed: u8) -> Result<(), &'static str> {
        let plain = "if (kind <= 1u) { layer(); }";
        let old = "if (kind <= 1u || kind >= 11u) { layer(); }";
        let input = if seed == 1 {
            format!("{plain}\nfn particle_vertex() {{}}")
        } else {
            plain.into()
        };
        let producer =
            crate::Sprites::new(crate::Atlas::new([1, 1], [1, 1], vec![255; 4])).particle_layers();
        let hook = producer.layer_kinds;
        let found = super::layer_kinds(input, if seed == 1 { hook } else { None });
        if found.lines().next() != Some(old) {
            return Err("a layered shader without particles changed");
        }
        let particle = if seed == 2 {
            plain.into()
        } else {
            format!("{plain}\nfn particle_vertex() {{}}")
        };
        let expected =
            "if (kind <= 1u || kind == 11u || kind == 12u) { layer(); }\nfn particle_vertex() {}";
        if super::layer_kinds(particle, hook) != expected {
            return Err("the particle vertex is mistaken for a layer");
        }
        Ok(())
    }
    #[test]
    fn a_marker_without_installation_keeps_layer_kinds() {
        let plain = "if (kind <= 1u) { layer(); }";
        let found = super::layer_kinds(format!("{plain}\nfn particle_vertex() {{}}"), None);
        assert_eq!(
            found.lines().next(),
            Some("if (kind <= 1u || kind >= 11u) { layer(); }")
        );
    }
    #[test]
    fn only_particle_shaders_narrow_the_layer_kinds() {
        check(0).unwrap();
    }
    #[cfg(debug_assertions)]
    #[test]
    fn seeded_missing_particle_marker_is_refused() {
        assert_eq!(check(2), Err("the particle vertex is mistaken for a layer"));
    }
    #[cfg(debug_assertions)]
    #[test]
    fn seeded_narrowing_every_layered_shader_is_refused() {
        assert_eq!(check(1), Err("a layered shader without particles changed"));
    }
}
