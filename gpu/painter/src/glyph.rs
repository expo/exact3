//! EXGL v1-v3 decoder, host-pluggable glyph rasterizer trait, and dual-atlas
//! shelf-packing glyph cache (alpha R8 + color RGBA8) with in-flight eviction safety.
#![forbid(unsafe_code)]

use crate::Color;
use std::collections::HashMap;

pub const EXGL_MAGIC: [u8; 4] = *b"EXGL";
pub const EXGL_FLAG_RTL: u16 = 1;
pub const EXGL_DECO_UNDERLINE: u8 = 1;
pub const EXGL_DECO_LINE_THROUGH: u8 = 2;
pub const EXGL_MIN_VERSION: u16 = 1;
pub const EXGL_MAX_VERSION: u16 = 3;

const HEADER_BASE_BYTES: usize = 12;
const LINE_BYTES: usize = 24;
const RUN_V1_BYTES: usize = 12;
const RUN_V3_BYTES: usize = 17;
const GLYPH_V1_BYTES: usize = 10;
const GLYPH_V2_BYTES: usize = 22;

/// Side length of both the R8 alpha atlas (64 KiB) and RGBA8 color atlas (256 KiB).
pub const GLYPH_ATLAS_DIM: u32 = 256;
/// Transparent 1px gutter kept between packed glyphs and shelf edges.
const GUTTER: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExglGlyph {
    pub gid: u16,
    pub x: f32,
    pub y: f32,
    pub advance: f32,
    pub source_start: u32,
    pub source_end: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExglRun {
    pub face_index: u32,
    pub size_bits: u32,
    pub color_rgba: u32,
    pub decorations: u8,
    pub glyphs: Vec<ExglGlyph>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExglLine {
    pub origin_x: f32,
    pub origin_y: f32,
    pub baseline: f32,
    pub used: f32,
    pub height: f32,
    pub runs: Vec<ExglRun>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExglDoc {
    pub version: u16,
    pub flags: u16,
    pub rtl: bool,
    pub source_text: String,
    pub lines: Vec<ExglLine>,
}

/// Strictly fail-closed EXGL v1-v3 binary decoder matching `scene/tables/exgl.json`.
pub fn decode_exgl(bytes: &[u8]) -> Result<ExglDoc, &'static str> {
    if bytes.len() < HEADER_BASE_BYTES {
        return Err("truncated exgl header");
    }
    if bytes[0..4] != EXGL_MAGIC {
        return Err("bad exgl magic");
    }
    let mut at = 4usize;
    let read_u8 = |at: &mut usize| -> Result<u8, &'static str> {
        let b = *bytes.get(*at).ok_or("truncated u8")?;
        *at += 1;
        Ok(b)
    };
    let read_u16 = |at: &mut usize| -> Result<u16, &'static str> {
        let end = at.checked_add(2).ok_or("offset overflow")?;
        let s = bytes.get(*at..end).ok_or("truncated u16")?;
        *at = end;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    };
    let read_u32 = |at: &mut usize| -> Result<u32, &'static str> {
        let end = at.checked_add(4).ok_or("offset overflow")?;
        let s = bytes.get(*at..end).ok_or("truncated u32")?;
        *at = end;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let read_f32 = |at: &mut usize| -> Result<f32, &'static str> {
        let v = f32::from_bits(read_u32(at)?);
        if !v.is_finite() {
            return Err("non-finite exgl float");
        }
        Ok(v)
    };

    let version = read_u16(&mut at)?;
    if !(EXGL_MIN_VERSION..=EXGL_MAX_VERSION).contains(&version) {
        return Err("unsupported exgl version");
    }
    let flags = read_u16(&mut at)?;
    let rtl = (flags & EXGL_FLAG_RTL) != 0;
    let line_count = usize::try_from(read_u32(&mut at)?).map_err(|_| "line_count overflow")?;
    let has_rich = version >= 2;
    let has_v3 = version >= 3;

    let source_text = if has_rich {
        let text_len = usize::try_from(read_u32(&mut at)?).map_err(|_| "text_len overflow")?;
        let end = at.checked_add(text_len).ok_or("text_len overflow")?;
        let slice = bytes.get(at..end).ok_or("truncated source_text")?;
        at = end;
        let text = std::str::from_utf8(slice).map_err(|_| "invalid utf-8 source_text")?;
        String::from(text)
    } else {
        String::new()
    };
    let text_len_u32 = u32::try_from(source_text.len()).map_err(|_| "text_len overflow")?;

    let min_lines = line_count
        .checked_mul(LINE_BYTES)
        .ok_or("line_count overflow")?;
    if bytes.len().saturating_sub(at) < min_lines {
        return Err("truncated exgl lines");
    }
    let mut lines = Vec::with_capacity(line_count);
    let run_bytes = if has_v3 { RUN_V3_BYTES } else { RUN_V1_BYTES };
    let glyph_bytes = if has_rich {
        GLYPH_V2_BYTES
    } else {
        GLYPH_V1_BYTES
    };
    for _ in 0..line_count {
        let origin_x = read_f32(&mut at)?;
        let origin_y = read_f32(&mut at)?;
        let baseline = read_f32(&mut at)?;
        let used = read_f32(&mut at)?;
        let height = read_f32(&mut at)?;
        let run_count = usize::try_from(read_u32(&mut at)?).map_err(|_| "run_count overflow")?;
        let min_runs = run_count
            .checked_mul(run_bytes)
            .ok_or("run_count overflow")?;
        if bytes.len().saturating_sub(at) < min_runs {
            return Err("truncated exgl runs");
        }
        let mut runs = Vec::with_capacity(run_count);
        for _ in 0..run_count {
            let face_index = read_u32(&mut at)?;
            let size_bits = read_u32(&mut at)?;
            if !f32::from_bits(size_bits).is_finite() {
                return Err("non-finite exgl font size");
            }
            let (color_rgba, decorations) = if has_v3 {
                (read_u32(&mut at)?, read_u8(&mut at)?)
            } else {
                (0, 0)
            };
            let glyph_count =
                usize::try_from(read_u32(&mut at)?).map_err(|_| "glyph_count overflow")?;
            let needed = glyph_count
                .checked_mul(glyph_bytes)
                .ok_or("glyph_count overflow")?;
            if bytes.len().saturating_sub(at) < needed {
                return Err("truncated exgl glyphs");
            }
            let mut glyphs = Vec::with_capacity(glyph_count);
            for _ in 0..glyph_count {
                let gid = read_u16(&mut at)?;
                let x = read_f32(&mut at)?;
                let y = read_f32(&mut at)?;
                let (advance, source_start, source_end) = if has_rich {
                    let adv = read_f32(&mut at)?;
                    let s0 = read_u32(&mut at)?;
                    let s1 = read_u32(&mut at)?;
                    if s0 > s1 || s1 > text_len_u32 {
                        return Err("invalid exgl glyph source range");
                    }
                    (adv, s0, s1)
                } else {
                    (0.0, 0, 0)
                };
                glyphs.push(ExglGlyph {
                    gid,
                    x,
                    y,
                    advance,
                    source_start,
                    source_end,
                });
            }
            runs.push(ExglRun {
                face_index,
                size_bits,
                color_rgba,
                decorations,
                glyphs,
            });
        }
        lines.push(ExglLine {
            origin_x,
            origin_y,
            baseline,
            used,
            height,
            runs,
        });
    }
    if at != bytes.len() {
        return Err("trailing exgl bytes");
    }
    Ok(ExglDoc {
        version,
        flags,
        rtl,
        source_text,
        lines,
    })
}

/// Encode an `ExglDoc` into raw little-endian EXGL v3 bytes (useful for tools and tests).
pub fn encode_exgl_v3(doc: &ExglDoc) -> Vec<u8> {
    let text = doc.source_text.as_bytes();
    let mut out = Vec::new();
    out.extend_from_slice(&EXGL_MAGIC);
    out.extend_from_slice(&EXGL_MAX_VERSION.to_le_bytes());
    let flags = doc.flags | if doc.rtl { EXGL_FLAG_RTL } else { 0 };
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&(doc.lines.len() as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text);
    for line in &doc.lines {
        out.extend_from_slice(&line.origin_x.to_le_bytes());
        out.extend_from_slice(&line.origin_y.to_le_bytes());
        out.extend_from_slice(&line.baseline.to_le_bytes());
        out.extend_from_slice(&line.used.to_le_bytes());
        out.extend_from_slice(&line.height.to_le_bytes());
        out.extend_from_slice(&(line.runs.len() as u32).to_le_bytes());
        for run in &line.runs {
            out.extend_from_slice(&run.face_index.to_le_bytes());
            out.extend_from_slice(&run.size_bits.to_le_bytes());
            out.extend_from_slice(&run.color_rgba.to_le_bytes());
            out.push(run.decorations);
            out.extend_from_slice(&(run.glyphs.len() as u32).to_le_bytes());
            for g in &run.glyphs {
                out.extend_from_slice(&g.gid.to_le_bytes());
                out.extend_from_slice(&g.x.to_le_bytes());
                out.extend_from_slice(&g.y.to_le_bytes());
                out.extend_from_slice(&g.advance.to_le_bytes());
                out.extend_from_slice(&g.source_start.to_le_bytes());
                out.extend_from_slice(&g.source_end.to_le_bytes());
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlyphFormat {
    Alpha8,
    Rgba8,
}

#[derive(Clone, Debug)]
pub struct GlyphBitmap {
    pub width: u32,
    pub height: u32,
    pub bearing_x: i16,
    pub bearing_y: i16,
    pub format: GlyphFormat,
    pub pixels: Vec<u8>,
}

pub trait GlyphRasterizer {
    fn rasterize(&mut self, face_index: u32, gid: u16, size_bits: u32) -> Option<GlyphBitmap>;
}

/// Cache key identifying one rasterized glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub face_index: u32,
    pub gid: u16,
    pub size_bits: u32,
}

/// Packed location of a glyph inside either the alpha or color atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedGlyph {
    pub format: GlyphFormat,
    pub atlas_x: u16,
    pub atlas_y: u16,
    pub width: u16,
    pub height: u16,
    pub bearing_x: i16,
    pub bearing_y: i16,
    shelf: usize,
}

/// Pending upload from CPU glyph bitmap into one of the two GPU glyph atlases.
#[derive(Clone, Debug)]
pub struct GlyphUpload {
    pub format: GlyphFormat,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

/// One positioned glyph quad ready to be packed into the glyph atlas at encode time.
#[derive(Clone, Debug)]
pub(crate) struct PreparedGlyph {
    pub key: GlyphKey,
    pub screen_x: f32,
    pub screen_y: f32,
    pub color: [f32; 4],
    pub bitmap: GlyphBitmap,
}

/// Result of attempting to place a glyph into the shelf atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CacheOutcome {
    Hit(CachedGlyph),
    /// Atlas shelves are all referenced by currently in-flight submissions; caller
    /// must finish the current submission / wait for a slot before retrying.
    Busy,
    /// Glyph exceeds the atlas dimension even with gutter.
    TooLarge,
}

struct Shelf {
    y: u32,
    height: u32,
    cursor_x: u32,
    last_submission: u64,
    last_use: u64,
    keys: Vec<GlyphKey>,
}

struct ShelfAtlas {
    dim: u32,
    format: GlyphFormat,
    next_y: u32,
    shelves: Vec<Shelf>,
    entries: HashMap<GlyphKey, CachedGlyph>,
    use_clock: u64,
}

impl ShelfAtlas {
    fn new(dim: u32, format: GlyphFormat) -> Self {
        Self {
            dim,
            format,
            next_y: GUTTER,
            shelves: Vec::new(),
            entries: HashMap::new(),
            use_clock: 0,
        }
    }

    fn clear(&mut self) {
        self.next_y = GUTTER;
        self.shelves.clear();
        self.entries.clear();
        self.use_clock = 0;
    }

    fn quantize_height(h: u32) -> u32 {
        match h {
            0..=16 => 16,
            17..=24 => 24,
            25..=32 => 32,
            33..=48 => 48,
            49..=64 => 64,
            65..=96 => 96,
            97..=128 => 128,
            other => other.next_multiple_of(32),
        }
    }

    fn touch(&mut self, shelf: usize, submission: u64) {
        self.use_clock += 1;
        let s = &mut self.shelves[shelf];
        s.last_submission = s.last_submission.max(submission);
        s.last_use = self.use_clock;
    }

    fn get(&mut self, key: GlyphKey, submission: u64) -> Option<CachedGlyph> {
        let entry = *self.entries.get(&key)?;
        self.touch(entry.shelf, submission);
        Some(entry)
    }

    fn insert(
        &mut self,
        key: GlyphKey,
        bitmap: &GlyphBitmap,
        submission: u64,
        in_flight: &[u64],
        uploads: &mut Vec<GlyphUpload>,
    ) -> CacheOutcome {
        if let Some(hit) = self.get(key, submission) {
            return CacheOutcome::Hit(hit);
        }
        let max_glyph = self.dim.saturating_sub(2 * GUTTER);
        if bitmap.width == 0 || bitmap.height == 0 {
            return CacheOutcome::TooLarge;
        }
        if bitmap.width > max_glyph || bitmap.height > max_glyph {
            return CacheOutcome::TooLarge;
        }
        let need_w = bitmap.width + GUTTER;
        let shelf_h = Self::quantize_height(bitmap.height).min(max_glyph);

        // 1. Try an existing shelf with matching height that still has horizontal room.
        let mut chosen = self.shelves.iter().position(|s| {
            s.height >= bitmap.height && s.height <= shelf_h && s.cursor_x + need_w <= self.dim
        });

        // 2. Allocate a brand new shelf if vertical space remains.
        if chosen.is_none() && self.next_y + shelf_h + GUTTER <= self.dim {
            let idx = self.shelves.len();
            self.shelves.push(Shelf {
                y: self.next_y,
                height: shelf_h,
                cursor_x: GUTTER,
                last_submission: 0,
                last_use: 0,
                keys: Vec::new(),
            });
            self.next_y += shelf_h + GUTTER;
            chosen = Some(idx);
        }

        // 3. Evict the least-recently-used shelf tall enough for this glyph that is NOT
        //    referenced by any currently in-flight submission nor by the current submission.
        if chosen.is_none() {
            let busy = |sub: u64| sub == submission || in_flight.contains(&sub);
            let victim = self
                .shelves
                .iter()
                .enumerate()
                .filter(|(_, s)| s.height >= bitmap.height && !busy(s.last_submission))
                .min_by_key(|(_, s)| (s.height, s.last_use))
                .map(|(idx, _)| idx);
            if let Some(idx) = victim {
                let evicted_keys = std::mem::take(&mut self.shelves[idx].keys);
                for k in evicted_keys {
                    self.entries.remove(&k);
                }
                self.shelves[idx].cursor_x = GUTTER;
                chosen = Some(idx);
            } else {
                // Fallback: if all existing shelves are too short, try resetting the whole
                // atlas once zero shelves are busy (no in-flight submission and nothing
                // placed yet in this submission).
                let any_busy = self.shelves.iter().any(|s| busy(s.last_submission));
                if !any_busy {
                    self.clear();
                    self.shelves.push(Shelf {
                        y: self.next_y,
                        height: shelf_h,
                        cursor_x: GUTTER,
                        last_submission: 0,
                        last_use: 0,
                        keys: Vec::new(),
                    });
                    self.next_y += shelf_h + GUTTER;
                    chosen = Some(0);
                } else {
                    return CacheOutcome::Busy;
                }
            }
        }

        let shelf_idx = chosen.expect("shelf selected");
        let (x, y) = {
            let s = &mut self.shelves[shelf_idx];
            let x = s.cursor_x;
            let y = s.y;
            s.cursor_x += need_w;
            s.keys.push(key);
            (x, y)
        };
        self.touch(shelf_idx, submission);

        let bpp = match self.format {
            GlyphFormat::Alpha8 => 1usize,
            GlyphFormat::Rgba8 => 4usize,
        };
        let expected = bitmap.width as usize * bitmap.height as usize * bpp;
        let pad_w = bitmap.width + GUTTER;
        let pad_h = bitmap.height + GUTTER;
        let mut padded = vec![0u8; (pad_w * pad_h) as usize * bpp];
        let src_row = bitmap.width as usize * bpp;
        let dst_row = pad_w as usize * bpp;
        let pixels = if bitmap.pixels.len() >= expected {
            &bitmap.pixels[..expected]
        } else {
            &bitmap.pixels[..]
        };
        for row in 0..bitmap.height as usize {
            let src_start = row * src_row;
            if src_start >= pixels.len() {
                break;
            }
            let copy_len = src_row.min(pixels.len() - src_start);
            let dst_start = row * dst_row;
            padded[dst_start..dst_start + copy_len]
                .copy_from_slice(&pixels[src_start..src_start + copy_len]);
        }
        uploads.push(GlyphUpload {
            format: self.format,
            x,
            y,
            width: pad_w,
            height: pad_h,
            bytes: padded,
        });

        let cached = CachedGlyph {
            format: self.format,
            atlas_x: x as u16,
            atlas_y: y as u16,
            width: bitmap.width as u16,
            height: bitmap.height as u16,
            bearing_x: bitmap.bearing_x,
            bearing_y: bitmap.bearing_y,
            shelf: shelf_idx,
        };
        self.entries.insert(key, cached);
        CacheOutcome::Hit(cached)
    }
}

/// Dual-atlas shelf-packing glyph cache (R8 alpha + RGBA8 color) with in-flight eviction safety.
pub struct GlyphAtlasCache {
    alpha: ShelfAtlas,
    color: ShelfAtlas,
    pending_uploads: Vec<GlyphUpload>,
}

impl Default for GlyphAtlasCache {
    fn default() -> Self {
        Self::new(GLYPH_ATLAS_DIM)
    }
}

impl GlyphAtlasCache {
    pub fn new(dim: u32) -> Self {
        Self {
            alpha: ShelfAtlas::new(dim, GlyphFormat::Alpha8),
            color: ShelfAtlas::new(dim, GlyphFormat::Rgba8),
            pending_uploads: Vec::new(),
        }
    }

    pub fn dim(&self) -> u32 {
        self.alpha.dim
    }

    pub fn clear(&mut self) {
        self.alpha.clear();
        self.color.clear();
        self.pending_uploads.clear();
    }

    pub fn cached_count(&self) -> usize {
        self.alpha.entries.len() + self.color.entries.len()
    }

    pub fn take_uploads(&mut self) -> Vec<GlyphUpload> {
        std::mem::take(&mut self.pending_uploads)
    }

    /// Look up or pack a glyph for `submission`, never evicting shelves referenced by `in_flight`.
    pub(crate) fn place(
        &mut self,
        key: GlyphKey,
        bitmap: &GlyphBitmap,
        submission: u64,
        in_flight: &[u64],
    ) -> CacheOutcome {
        let atlas = match bitmap.format {
            GlyphFormat::Alpha8 => &mut self.alpha,
            GlyphFormat::Rgba8 => &mut self.color,
        };
        atlas.insert(
            key,
            bitmap,
            submission,
            in_flight,
            &mut self.pending_uploads,
        )
    }

    /// Public helper to pack a glyph directly via a `GlyphRasterizer` for tests or hosts.
    pub fn insert_with(
        &mut self,
        key: GlyphKey,
        rasterizer: &mut dyn GlyphRasterizer,
        submission: u64,
        in_flight: &[u64],
    ) -> Option<CachedGlyph> {
        if let Some(hit) = self.alpha.get(key, submission) {
            return Some(hit);
        }
        if let Some(hit) = self.color.get(key, submission) {
            return Some(hit);
        }
        let bmp = rasterizer.rasterize(key.face_index, key.gid, key.size_bits)?;
        match self.place(key, &bmp, submission, in_flight) {
            CacheOutcome::Hit(c) => Some(c),
            CacheOutcome::Busy | CacheOutcome::TooLarge => None,
        }
    }
}

/// Unpack a run's `color_rgba` (packed `0xRRGGBBAA`, falling back to `default_color` when 0)
/// into premultiplied linear-channel `[r, g, b, a]` floats in `0..=1`.
pub(crate) fn run_premul_color(color_rgba: u32, default_color: Color) -> [f32; 4] {
    let c = if color_rgba == 0 {
        default_color
    } else {
        Color {
            r: ((color_rgba >> 24) & 0xff) as u8,
            g: ((color_rgba >> 16) & 0xff) as u8,
            b: ((color_rgba >> 8) & 0xff) as u8,
            a: (color_rgba & 0xff) as u8,
        }
    };
    let a = f32::from(c.a) / 255.0;
    [
        f32::from(c.r) / 255.0 * a,
        f32::from(c.g) / 255.0 * a,
        f32::from(c.b) / 255.0 * a,
        a,
    ]
}

/// Compute horizontal span `[x0, x1]` for a run's decoration line.
pub(crate) fn decoration_span(line: &ExglLine, run: &ExglRun, origin_x: f32) -> Option<(f32, f32)> {
    let first = run.glyphs.first()?;
    let last = run.glyphs.last()?;
    let mut x0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    for g in &run.glyphs {
        let gx = origin_x + line.origin_x + g.x;
        let adv = if g.advance > 0.0 {
            g.advance
        } else {
            f32::from_bits(run.size_bits).max(1.0) * 0.6
        };
        x0 = x0.min(gx);
        x1 = x1.max(gx + adv);
    }
    let _ = (first, last);
    if !x0.is_finite() || !x1.is_finite() || x1 <= x0 {
        return None;
    }
    Some((x0, x1))
}

/// Solid decoration rectangle `(x, y, width, height)` with premultiplied RGBA color.
pub(crate) struct DecoRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: [f32; 4],
}

/// Prepare positioned glyphs and decoration rectangles for an `ExglDoc`.
pub(crate) fn prepare_doc(
    origin: [f32; 2],
    doc: &ExglDoc,
    default_color: Color,
    rast: &mut dyn GlyphRasterizer,
    raster_cache: &mut HashMap<GlyphKey, Option<GlyphBitmap>>,
) -> (Vec<PreparedGlyph>, Vec<DecoRect>) {
    let mut prepared = Vec::new();
    let mut decos = Vec::new();
    for line in &doc.lines {
        let base_y = origin[1] + line.origin_y + line.baseline;
        for run in &line.runs {
            let color = run_premul_color(run.color_rgba, default_color);
            if color[3] <= 0.0 {
                continue;
            }
            let font_px = f32::from_bits(run.size_bits).max(1.0);
            for g in &run.glyphs {
                let key = GlyphKey {
                    face_index: run.face_index,
                    gid: g.gid,
                    size_bits: run.size_bits,
                };
                let bmp = raster_cache
                    .entry(key)
                    .or_insert_with(|| rast.rasterize(run.face_index, g.gid, run.size_bits))
                    .clone();
                if let Some(bitmap) = bmp
                    && bitmap.width > 0
                    && bitmap.height > 0
                {
                    let sx =
                        (origin[0] + line.origin_x + g.x + f32::from(bitmap.bearing_x)).floor();
                    let sy = (base_y + g.y - f32::from(bitmap.bearing_y)).floor();
                    prepared.push(PreparedGlyph {
                        key,
                        screen_x: sx,
                        screen_y: sy,
                        color,
                        bitmap,
                    });
                }
            }
            if run.decorations != 0
                && let Some((x0, x1)) = decoration_span(line, run, origin[0])
            {
                let thick = (font_px / 14.0).clamp(1.0, 4.0).round();
                if run.decorations & EXGL_DECO_UNDERLINE != 0 {
                    let uy = (base_y + (font_px * 0.12).max(1.0)).round();
                    decos.push(DecoRect {
                        x: x0.floor(),
                        y: uy,
                        w: (x1 - x0).ceil(),
                        h: thick,
                        color,
                    });
                }
                if run.decorations & EXGL_DECO_LINE_THROUGH != 0 {
                    let sy = (base_y - font_px * 0.30).round();
                    decos.push(DecoRect {
                        x: x0.floor(),
                        y: sy,
                        w: (x1 - x0).ceil(),
                        h: thick,
                        color,
                    });
                }
            }
        }
    }
    (prepared, decos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_doc() -> ExglDoc {
        ExglDoc {
            version: 3,
            flags: 0,
            rtl: false,
            source_text: "Hi!".into(),
            lines: vec![ExglLine {
                origin_x: 10.0,
                origin_y: 20.0,
                baseline: 14.0,
                used: 30.0,
                height: 18.0,
                runs: vec![ExglRun {
                    face_index: 1,
                    size_bits: 16.0f32.to_bits(),
                    color_rgba: 0x1122_33FF,
                    decorations: EXGL_DECO_UNDERLINE | EXGL_DECO_LINE_THROUGH,
                    glyphs: vec![ExglGlyph {
                        gid: 42,
                        x: 0.0,
                        y: 0.0,
                        advance: 9.5,
                        source_start: 0,
                        source_end: 1,
                    }],
                }],
            }],
        }
    }

    #[test]
    fn exgl_v3_roundtrip_and_malformed_rejection() {
        let doc = sample_doc();
        let bytes = encode_exgl_v3(&doc);
        assert_eq!(decode_exgl(&bytes).unwrap(), doc);
        // Every strict prefix must fail closed.
        for cut in 0..bytes.len() {
            assert!(decode_exgl(&bytes[..cut]).is_err(), "cut at {cut} accepted");
        }
        // Trailing bytes rejected.
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(decode_exgl(&trailing).is_err());
        // Bad magic rejected.
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(decode_exgl(&bad_magic).is_err());
        // Unsupported version rejected.
        let mut bad_ver = bytes;
        bad_ver[4] = 4;
        assert!(decode_exgl(&bad_ver).is_err());
    }

    #[test]
    fn shelf_eviction_respects_in_flight_submissions() {
        let mut cache = GlyphAtlasCache::new(64);
        let bmp = GlyphBitmap {
            width: 28,
            height: 28,
            bearing_x: 0,
            bearing_y: 20,
            format: GlyphFormat::Alpha8,
            pixels: vec![255; 28 * 28],
        };
        // 64px atlas with 1px gutter and shelf_h = 32 holds 1 shelf of 2 glyphs (2*(28+1)=58 <= 63).
        let k1 = GlyphKey {
            face_index: 0,
            gid: 1,
            size_bits: 16.0f32.to_bits(),
        };
        let k2 = GlyphKey {
            face_index: 0,
            gid: 2,
            size_bits: 16.0f32.to_bits(),
        };
        let k3 = GlyphKey {
            face_index: 0,
            gid: 3,
            size_bits: 16.0f32.to_bits(),
        };
        assert!(matches!(
            cache.place(k1, &bmp, 1, &[]),
            CacheOutcome::Hit(_)
        ));
        assert!(matches!(
            cache.place(k2, &bmp, 1, &[]),
            CacheOutcome::Hit(_)
        ));
        // While submission 1 is in flight, placing k3 for submission 2 must report Busy.
        assert_eq!(cache.place(k3, &bmp, 2, &[1]), CacheOutcome::Busy);
        // Once submission 1 retires, eviction succeeds cleanly.
        assert!(matches!(
            cache.place(k3, &bmp, 2, &[]),
            CacheOutcome::Hit(_)
        ));
    }
}
