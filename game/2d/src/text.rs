//! Baked glyph-set data and bounded world-space text.
#![allow(unexpected_cfgs)]

use crate::{
    font, opaque_alpha, shader, Blend, Fault2d, GlyphCache, GlyphRecord, Kind2d, Order, SyncState,
    KIND_TEXT, KIND_TEXT_META, PART_TEXT_META,
};
use exact_game_core::math::Vec2;
use exact_game_render_core::{Changes, PayloadId, Records, Registrar};

pub const TEXT_BYTES: usize = 128;

#[cfg(exact_2d_seed_module)]
#[inline(never)]
pub(crate) fn seeded_module_helper() {
    std::hint::black_box(());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlyphSetId(u16);

impl GlyphSetId {
    pub const BUILTIN: Self = Self(0);
    pub const fn new(id: u16) -> Self {
        Self(id)
    }
    pub(crate) const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub character: char,
    pub cell: [u32; 4],
    pub advance: f32,
    pub offset: Vec2,
}

impl Glyph {
    pub const fn new(character: char, cell: [u32; 4], advance: f32, offset: Vec2) -> Self {
        Self {
            character,
            cell,
            advance,
            offset,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphSet {
    pub id: GlyphSetId,
    pub image_size: [u32; 2],
    pub rgba: Vec<u8>,
    pub line_height: f32,
    pub baseline: f32,
    pub replacement: char,
    pub glyphs: Vec<Glyph>,
    pub kerning: Vec<((char, char), f32)>,
}

impl GlyphSet {
    pub fn new(
        id: GlyphSetId,
        image_size: [u32; 2],
        rgba: Vec<u8>,
        line_height: f32,
        baseline: f32,
        replacement: char,
        glyphs: Vec<Glyph>,
    ) -> Self {
        Self {
            id,
            image_size,
            rgba,
            line_height,
            baseline,
            replacement,
            glyphs,
            kerning: Vec::new(),
        }
    }
    pub fn kerning(mut self, kerning: Vec<((char, char), f32)>) -> Self {
        self.kerning = kerning;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, PartialEq)]
/// A short baked world label. An edit writes glyphs whose cell or position changed,
/// at most the resulting character count plus its summary; an unchanged value writes nothing.
pub struct Text {
    bytes: [u8; TEXT_BYTES],
    len: u8,
    pub size: f32,
    pub colour: [u8; 4],
    pub layer: i16,
    pub order: Order,
    pub blend: Blend,
    pub alignment: Alignment,
    pub line_gap: f32,
    pub set: GlyphSetId,
}

impl core::fmt::Debug for Text {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Text")
            .field("string", &self.string())
            .field("size", &self.size)
            .field("colour", &self.colour)
            .field("layer", &self.layer)
            .field("order", &self.order)
            .field("blend", &self.blend)
            .field("alignment", &self.alignment)
            .field("line_gap", &self.line_gap)
            .field("set", &self.set)
            .finish()
    }
}

impl Text {
    pub fn new(string: &str, size: f32, colour: [u8; 4]) -> Self {
        if string.len() > TEXT_BYTES {
            crate::refusal::text_length(string.len(), TEXT_BYTES);
        }
        let mut bytes = [0; TEXT_BYTES];
        bytes[..string.len()].copy_from_slice(string.as_bytes());
        Self {
            bytes,
            len: string.len() as u8,
            size,
            colour,
            layer: 0,
            order: Order::Key(0),
            blend: Blend::Alpha,
            alignment: Alignment::Start,
            line_gap: 0.0,
            set: GlyphSetId::BUILTIN,
        }
    }
    pub fn string(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len as usize]).expect("Text stores UTF-8")
    }
    pub fn size(mut self, v: f32) -> Self {
        self.size = v;
        self
    }
    pub fn colour(mut self, v: [u8; 4]) -> Self {
        self.colour = v;
        self
    }
    pub fn layer(mut self, v: i16) -> Self {
        self.layer = v;
        self
    }
    pub fn order(mut self, v: Order) -> Self {
        self.order = v;
        self
    }
    pub fn blend(mut self, v: Blend) -> Self {
        self.blend = v;
        self
    }
    pub fn alignment(mut self, v: Alignment) -> Self {
        self.alignment = v;
        self
    }
    pub fn line_gap(mut self, v: f32) -> Self {
        self.line_gap = v;
        self
    }
    pub fn set(mut self, v: GlyphSetId) -> Self {
        self.set = v;
        self
    }
}

#[derive(Clone)]
pub(crate) struct PreparedSet {
    pub id: GlyphSetId,
    pub line_height: f32,
    pub baseline: f32,
    pub replacement: usize,
    pub glyphs: Vec<Glyph>,
    pub kerning: Vec<((char, char), f32)>,
}

pub(crate) struct Prepared {
    pub size: [u32; 2],
    pub rgba: Vec<u8>,
    pub sets: Vec<PreparedSet>,
}

pub(crate) fn prepare(source: &[GlyphSet]) -> Prepared {
    const LIMIT: u32 = 8_192;
    for set in source {
        validate(set);
    }
    for (at, set) in source.iter().enumerate() {
        if source[..at].iter().any(|held| held.id == set.id) {
            crate::refusal::glyph_set_id(set.id.get());
        }
    }
    let (mut x, mut y, mut row, mut width) = (0u32, 0u32, 0u32, 0u32);
    let mut places = Vec::with_capacity(source.len());
    for set in source {
        let [w, h] = set.image_size;
        if w > LIMIT || h > LIMIT {
            crate::refusal::glyph_image_limit(set.id.get(), w, h, LIMIT);
        }
        if x.checked_add(w).is_none_or(|end| end > LIMIT) {
            y = y
                .checked_add(row)
                .unwrap_or_else(|| crate::refusal::glyph_atlas_limit(LIMIT));
            x = 0;
            row = 0;
        }
        if y.checked_add(h).is_none_or(|end| end > LIMIT) {
            crate::refusal::glyph_atlas_limit(LIMIT);
        }
        places.push([x, y]);
        x += w;
        row = row.max(h);
        width = width.max(x);
    }
    let height = y
        .checked_add(row)
        .unwrap_or_else(|| crate::refusal::glyph_atlas_limit(LIMIT))
        .max(1);
    let bytes = width.max(1) as usize * height as usize * 4;
    let mut rgba = vec![0; bytes];
    let mut sets = Vec::new();
    for (set, [x_at, y_at]) in source.iter().zip(places) {
        for y in 0..set.image_size[1] {
            let from = (y * set.image_size[0] * 4) as usize;
            let to = (((y_at + y) * width.max(1) + x_at) * 4) as usize;
            let len = (set.image_size[0] * 4) as usize;
            rgba[to..to + len].copy_from_slice(&set.rgba[from..from + len]);
        }
        let mut glyphs = set.glyphs.clone();
        for i in 1..glyphs.len() {
            let mut at = i;
            while at > 0 && glyphs[at - 1].character > glyphs[at].character {
                glyphs.swap(at - 1, at);
                at -= 1;
            }
        }
        for glyph in &mut glyphs {
            glyph.cell[0] += x_at;
            glyph.cell[1] += y_at;
        }
        let replacement = glyphs
            .binary_search_by_key(&set.replacement, |g| g.character)
            .unwrap_or_else(|_| {
                crate::refusal::glyph_replacement(set.id.get(), set.replacement as u32)
            });
        sets.push(PreparedSet {
            id: set.id,
            line_height: set.line_height,
            baseline: set.baseline,
            replacement,
            glyphs,
            kerning: set.kerning.clone(),
        });
    }
    Prepared {
        size: [width.max(1), height],
        rgba,
        sets,
    }
}

fn validate(set: &GlyphSet) {
    let [w, h] = set.image_size;
    let bytes = u64::from(w)
        .checked_mul(u64::from(h))
        .and_then(|n| n.checked_mul(4));
    if w == 0 || h == 0 || bytes != Some(set.rgba.len() as u64) {
        crate::refusal::glyph_image(set.id.get(), w, h, set.rgba.len());
    }
    if !(set.line_height.is_finite() && set.line_height > 0.0 && set.baseline.is_finite()) {
        crate::refusal::glyph_lines(set.id.get());
    }
    for (at, glyph) in set.glyphs.iter().enumerate() {
        if set.glyphs[..at]
            .iter()
            .any(|held| held.character == glyph.character)
        {
            crate::refusal::glyph_duplicate(set.id.get());
        }
    }
    for glyph in &set.glyphs {
        let [x, y, gw, gh] = glyph.cell;
        if gw == 0
            || gh == 0
            || x.checked_add(gw).is_none_or(|v| v > w)
            || y.checked_add(gh).is_none_or(|v| v > h)
        {
            crate::refusal::glyph_cell(set.id.get(), glyph.character as u32);
        }
        if !glyph.advance.is_finite() || glyph.advance < 0.0 {
            crate::refusal::glyph_advance(set.id.get(), glyph.character as u32);
        }
        if !glyph.offset.x.is_finite() || !glyph.offset.y.is_finite() {
            crate::refusal::glyph_offset(set.id.get(), glyph.character as u32);
        }
    }
    let mut last = None;
    for &(pair, amount) in &set.kerning {
        if !amount.is_finite() || last.is_some_and(|p| p >= pair) {
            crate::refusal::glyph_kerning(set.id.get());
        }
        last = Some(pair);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LaidGlyph {
    pub part: u32,
    pub glyph: Glyph,
    pub at: Vec2,
    pub replacement: bool,
}

pub(crate) struct Layout {
    pub glyphs: Vec<LaidGlyph>,
    pub rect: [f32; 4],
    pub lines: u8,
    pub characters: u8,
    pub replaced: u8,
}

pub(crate) trait GlyphSource {
    fn line_height(&self) -> f32;
    fn baseline(&self) -> f32;
    fn glyph(&self, ch: char) -> (Glyph, bool);
    fn kern(&self, prev: char, ch: char) -> f32;
}

pub(crate) struct BuiltinSet {
    #[cfg(debug_assertions)]
    advance: Option<f32>,
}

impl GlyphSource for BuiltinSet {
    fn line_height(&self) -> f32 {
        font::LINE_HEIGHT
    }

    fn baseline(&self) -> f32 {
        font::BASELINE
    }

    fn glyph(&self, ch: char) -> (Glyph, bool) {
        match font::builtin_glyph(ch) {
            Some(glyph) => {
                #[cfg(debug_assertions)]
                let glyph = font::seed_advance(glyph, self.advance);
                (glyph, false)
            }
            None => (Glyph::new('?', [31 * 5, 0, 5, 7], 6.0, Vec2::ZERO), true),
        }
    }

    fn kern(&self, _: char, _: char) -> f32 {
        0.0
    }
}

impl GlyphSource for PreparedSet {
    fn line_height(&self) -> f32 {
        self.line_height
    }

    fn baseline(&self) -> f32 {
        self.baseline
    }

    fn glyph(&self, ch: char) -> (Glyph, bool) {
        match self.glyphs.binary_search_by_key(&ch, |g| g.character) {
            Ok(index) => (self.glyphs[index], false),
            Err(_) => (self.glyphs[self.replacement], true),
        }
    }

    fn kern(&self, prev: char, ch: char) -> f32 {
        kern(self, (prev, ch))
    }
}

pub(crate) trait CustomSets: 'static {
    fn push(&mut self, set: GlyphSet);
    fn prepare(&mut self) -> ([u32; 2], Vec<u8>);
    fn find(&self, id: GlyphSetId) -> Option<&dyn GlyphSource>;
}

#[derive(Default)]
struct CustomSetsState {
    sets: Vec<GlyphSet>,
    prepared: Vec<PreparedSet>,
}

impl CustomSets for CustomSetsState {
    fn push(&mut self, set: GlyphSet) {
        self.sets.push(set);
    }

    fn prepare(&mut self) -> ([u32; 2], Vec<u8>) {
        let mut all = Vec::with_capacity(self.sets.len() + 1);
        all.push(font::ascii_set());
        all.append(&mut self.sets);
        let prepared = prepare(&all);
        self.prepared = prepared.sets;
        (prepared.size, prepared.rgba)
    }

    fn find(&self, id: GlyphSetId) -> Option<&dyn GlyphSource> {
        self.prepared
            .iter()
            .find(|s| s.id == id)
            .map(|s| s as &dyn GlyphSource)
    }
}

/// The state computed custom sets keep, holding `set`, for a state that
/// holds them beside sets of its own.
pub(crate) fn computed_sets(set: GlyphSet) -> Box<dyn CustomSets> {
    Box::new(CustomSetsState {
        sets: vec![set],
        prepared: Vec::new(),
    })
}

pub(crate) fn push_custom_set(slot: &mut Option<Box<dyn CustomSets>>, set: GlyphSet) {
    slot.get_or_insert_with(|| Box::new(CustomSetsState::default()))
        .push(set);
}

pub(crate) struct TextSummary {
    pub rect: [f32; 4],
    pub lines: u8,
    pub characters: u8,
    pub replaced: u8,
}

pub(crate) fn layout_each(
    text: &Text,
    set: &dyn GlyphSource,
    emit: &mut dyn FnMut(LaidGlyph),
) -> TextSummary {
    validate_text(text);
    let scale = text.size / set.line_height();
    let set_baseline = set.baseline();
    let full = text.string();
    let bytes = full.as_bytes();
    let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut replaced = 0u8;
    let mut characters = 0u8;
    let mut start = 0usize;
    let mut line = 0u32;
    loop {
        let mut end = start;
        while end < bytes.len() && bytes[end] != b'\n' {
            end += 1;
        }
        let slice = &full[start..end];
        let (mut width, mut count, mut prev) = (0.0f32, 0usize, None);
        for ch in slice.chars() {
            if let Some(p) = prev {
                width += set.kern(p, ch);
            }
            width += set.glyph(ch).0.advance;
            prev = Some(ch);
            count += 1;
        }
        let origin = match text.alignment {
            Alignment::Start => 0.0,
            Alignment::Center => -width * 0.5,
            Alignment::End => -width,
        };
        let baseline = -(line as f32) * (text.size + text.line_gap);
        let (mut pen, mut prev) = (origin, None);
        for (column, ch) in slice.chars().enumerate() {
            if let Some(p) = prev {
                pen += set.kern(p, ch);
            }
            let (glyph, replacement) = set.glyph(ch);
            replaced += u8::from(replacement);
            characters += 1;
            let stable = match text.alignment {
                Alignment::Start => column,
                Alignment::Center => 64 + column - count / 2,
                Alignment::End => 127 - (count - 1 - column),
            };
            let at = font::place_glyph(scale, set_baseline, Vec2::new(pen, baseline), &glyph);
            let (w, h) = (glyph.cell[2] as f32 * scale, glyph.cell[3] as f32 * scale);
            rect = [
                rect[0].min(at.x),
                rect[1].min(at.y),
                rect[2].max(at.x + w),
                rect[3].max(at.y + h),
            ];
            emit(LaidGlyph {
                part: 1024 + line * 256 + stable as u32,
                glyph,
                at,
                replacement,
            });
            pen += glyph.advance;
            prev = Some(ch);
        }
        line += 1;
        if end == bytes.len() {
            break;
        }
        start = end + 1;
    }
    if rect[0] == f32::MAX {
        rect = [0.0, 0.0, 0.0, 0.0];
    }
    TextSummary {
        rect,
        lines: line as u8,
        characters,
        replaced,
    }
}

fn validate_text(text: &Text) {
    if !(text.size.is_finite() && text.size > 0.0) {
        crate::refusal::text_size(text.size);
    }
    if !(text.line_gap.is_finite() && text.line_gap >= 0.0) {
        crate::refusal::text_gap(text.line_gap);
    }
}

pub(crate) fn layout(text: &Text, sets: &[PreparedSet]) -> Layout {
    let set = sets
        .iter()
        .find(|s| s.id == text.set)
        .unwrap_or_else(|| crate::refusal::text_set(text.set.get()));
    let mut glyphs = Vec::new();
    let summary = layout_each(text, set, &mut |g| glyphs.push(g));
    Layout {
        glyphs,
        rect: summary.rect,
        lines: summary.lines,
        characters: summary.characters,
        replaced: summary.replaced,
    }
}

fn kern(set: &PreparedSet, pair: (char, char)) -> f32 {
    set.kerning
        .binary_search_by_key(&pair, |entry| entry.0)
        .ok()
        .map_or(0.0, |i| set.kerning[i].1)
}

pub(crate) struct TextState {
    active: bool,
    cache: GlyphCache,
    custom: Option<Box<dyn CustomSets>>,
    atlas_size: [u32; 2],
    parts: Vec<(PayloadId, Vec<u32>)>,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            active: false,
            cache: GlyphCache::default(),
            custom: None,
            atlas_size: [1, 1],
            parts: Vec::new(),
        }
    }
}

impl TextState {
    fn take_parts(parts: &mut Vec<(PayloadId, Vec<u32>)>, meta: PayloadId) -> Vec<u32> {
        let found = parts
            .binary_search_by_key(&meta, |(held, _)| *held)
            .ok()
            .map_or_else(Vec::new, |at| parts.remove(at).1);
        if parts.is_empty() {
            parts.shrink_to_fit();
        }
        found
    }

    fn store_parts(&mut self, meta: PayloadId, parts: Vec<u32>) {
        match self.parts.binary_search_by_key(&meta, |(held, _)| *held) {
            Ok(at) => self.parts[at] = (meta, parts),
            Err(at) => self.parts.insert(at, (meta, parts)),
        }
    }
}

impl Kind2d for TextState {
    fn activate_text(&mut self) {
        self.active = true;
    }

    fn custom_sets(&mut self) -> Option<&mut Option<Box<dyn CustomSets>>> {
        Some(&mut self.custom)
    }

    fn register(&mut self, r: &mut Registrar<'_>, _: &mut shader::Parts, _: u32, _: bool) -> bool {
        if !self.active {
            return false;
        }
        let (size, rgba) = match &mut self.custom {
            Some(custom) => custom.prepare(),
            None => (font::ASCII_ATLAS_SIZE, font::ascii_atlas_rgba()),
        };
        self.atlas_size = size;
        r.texture(4, size, rgba);
        r.look::<Text>();
        r.shader_part(4, &[]);
        true
    }

    #[cfg(not(exact_baked_shaders))]
    fn patch_shader(&self, wgsl: String, _: u32) -> String {
        if self.active {
            shader::patch_text(wgsl)
        } else {
            wgsl
        }
    }

    fn sync(
        &mut self,
        sprites: &mut SyncState<'_>,
        pixel: Option<&dyn Kind2d>,
        changes: &Changes<'_>,
        out: &mut Records<'_>,
    ) {
        if !self.active {
            return;
        }
        for (owner, value) in changes.of::<Text>() {
            let old_meta = out.record(owner, PART_TEXT_META).and_then(|r| r.payload);
            let Some(value) = value else {
                if let Some(meta) = old_meta {
                    for part in Self::take_parts(&mut self.parts, meta) {
                        sprites.remove_glyph_part(&mut self.cache, out, owner, part);
                    }
                    sprites.remove_glyph_part(&mut self.cache, out, owner, PART_TEXT_META);
                }
                continue;
            };
            opaque_alpha("Text colour", value.blend, value.colour[3]);
            let mut fixed;
            let value = if sprites.fault(Fault2d::TextStarts) {
                fixed = value.clone();
                fixed.alignment = Alignment::Start;
                &fixed
            } else {
                value
            };
            validate_text(value);
            let source: &dyn GlyphSource = if value.set == GlyphSetId::BUILTIN {
                &BuiltinSet {
                    #[cfg(debug_assertions)]
                    advance: sprites.debug.builtin_advance,
                }
            } else {
                self.custom
                    .as_deref()
                    .and_then(|c| c.find(value.set))
                    .unwrap_or_else(|| crate::refusal::text_set(value.set.get()))
            };
            let old_parts = old_meta
                .map(|meta| Self::take_parts(&mut self.parts, meta))
                .unwrap_or_default();
            let scale = value.size / source.line_height();
            let [aw, ah] = [self.atlas_size[0] as f32, self.atlas_size[1] as f32];
            let style = sprites.glyph_style(
                value.blend,
                value.order,
                value.layer,
                pixel,
                changes.translation(owner).y,
            );
            let cache = &mut self.cache;
            let mut parts = Vec::new();
            let summary = layout_each(value, source, &mut |laid| {
                let [x, y, w, h] = laid.glyph.cell;
                sprites.put_glyph(
                    cache,
                    out,
                    owner,
                    &style,
                    &GlyphRecord {
                        part: laid.part,
                        kind: KIND_TEXT,
                        aux: u8::from(laid.replacement) << 7,
                        word0: value.colour,
                        size_pivot: [w as f32 * scale, h as f32 * scale, 0.0, 0.0],
                        uv: [
                            x as f32 / aw,
                            y as f32 / ah,
                            (x + w) as f32 / aw,
                            (y + h) as f32 / ah,
                        ],
                        offset: [laid.at.x, laid.at.y],
                    },
                );
                parts.push(laid.part);
            });
            let [x0, y0, x1, y1] = summary.rect;
            let meta = sprites.put_glyph(
                &mut self.cache,
                out,
                owner,
                &style,
                &GlyphRecord {
                    part: PART_TEXT_META,
                    kind: KIND_TEXT_META,
                    aux: 0,
                    word0: [summary.characters, summary.lines, summary.replaced, 0],
                    size_pivot: [x1 - x0, y1 - y0, 0.0, 0.0],
                    uv: [0.0; 4],
                    offset: [x0, y0],
                },
            );
            for part in old_parts {
                if !parts.contains(&part) {
                    sprites.remove_glyph_part(&mut self.cache, out, owner, part);
                }
            }
            self.store_parts(meta, parts);
            sprites.note_y(value.order, owner);
        }
        #[cfg(debug_assertions)]
        sprites.report_glyph_cache(
            self.cache.slots.len(),
            self.cache.allocated()
                + self.parts.capacity()
                + self
                    .parts
                    .iter()
                    .map(|(_, parts)| parts.capacity())
                    .sum::<usize>(),
            self.cache.digest(),
        );
    }
    #[cfg(debug_assertions)]
    fn text_parts(&self, meta: PayloadId) -> Option<Vec<u32>> {
        self.parts
            .binary_search_by_key(&meta, |(held, _)| *held)
            .ok()
            .map(|at| &self.parts[at])
            .map(|(_, parts)| parts.clone())
    }
}
