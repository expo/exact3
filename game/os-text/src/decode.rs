//! Fail-closed little-endian binary decoders for host OS text bridge packets:
//! - `"EXSL"` (`shape_line`): shaped line metrics + positioned glyph entries
//! - `"EXOG"` (`rasterize_glyph`): rasterized `Alpha8` or premultiplied `Rgba8` glyph bitmap
#![forbid(unsafe_code)]

use exact_gpu_painter::{GlyphBitmap, GlyphFormat};

pub const EXSL_MAGIC: [u8; 4] = *b"EXSL";
pub const EXOG_MAGIC: [u8; 4] = *b"EXOG";

/// Maximum glyph bitmap width/height fitting inside `GLYPH_ATLAS_DIM = 256` with 1 px gutter.
pub const MAX_GLYPH_DIM: u32 = 254;
/// Maximum glyphs accepted in one shaped line packet to bound allocation.
pub const MAX_LINE_GLYPHS: usize = 4096;
/// Flag bit 0 on a shaped glyph indicating its resolved face is a color font (e.g. emoji).
pub const GLYPH_FLAG_COLOR: u16 = 1;

const EXSL_HEADER_BYTES: usize = 24;
const EXSL_GLYPH_BYTES: usize = 20;
const EXOG_HEADER_BYTES: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodedShapedGlyph {
    pub face_index: u32,
    pub gid: u16,
    pub flags: u16,
    pub x: f32,
    pub y: f32,
    pub advance: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedShapedLine {
    pub ascent: f32,
    pub descent: f32,
    pub leading: f32,
    pub total_advance: f32,
    pub glyphs: Vec<DecodedShapedGlyph>,
}

fn read_u16(bytes: &[u8], at: &mut usize) -> Option<u16> {
    let end = at.checked_add(2)?;
    let s = bytes.get(*at..end)?;
    *at = end;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn read_i16(bytes: &[u8], at: &mut usize) -> Option<i16> {
    let end = at.checked_add(2)?;
    let s = bytes.get(*at..end)?;
    *at = end;
    Some(i16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(bytes: &[u8], at: &mut usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    let s = bytes.get(*at..end)?;
    *at = end;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_finite_f32(bytes: &[u8], at: &mut usize) -> Option<f32> {
    let v = f32::from_bits(read_u32(bytes, at)?);
    v.is_finite().then_some(v)
}

/// Decodes a packed `"EXSL"` shaped-line buffer, failing closed on bad magic,
/// truncation, trailing bytes, non-finite floats, or negative metrics.
pub fn decode_shaped_line(bytes: &[u8]) -> Option<DecodedShapedLine> {
    if bytes.len() < EXSL_HEADER_BYTES || bytes[0..4] != EXSL_MAGIC {
        return None;
    }
    let mut at = 4usize;
    let ascent = read_finite_f32(bytes, &mut at)?;
    let descent = read_finite_f32(bytes, &mut at)?;
    let leading = read_finite_f32(bytes, &mut at)?;
    let total_advance = read_finite_f32(bytes, &mut at)?;
    if ascent < 0.0 || descent < 0.0 || leading < 0.0 || total_advance < 0.0 {
        return None;
    }
    let glyph_count = usize::try_from(read_u32(bytes, &mut at)?).ok()?;
    if glyph_count > MAX_LINE_GLYPHS {
        return None;
    }
    let expected_len = EXSL_HEADER_BYTES.checked_add(glyph_count.checked_mul(EXSL_GLYPH_BYTES)?)?;
    if bytes.len() != expected_len {
        return None;
    }
    let mut glyphs = Vec::with_capacity(glyph_count);
    for _ in 0..glyph_count {
        let face_index = read_u32(bytes, &mut at)?;
        let gid = read_u16(bytes, &mut at)?;
        let flags = read_u16(bytes, &mut at)?;
        let x = read_finite_f32(bytes, &mut at)?;
        let y = read_finite_f32(bytes, &mut at)?;
        let advance = read_finite_f32(bytes, &mut at)?;
        if advance < 0.0 {
            return None;
        }
        glyphs.push(DecodedShapedGlyph {
            face_index,
            gid,
            flags,
            x,
            y,
            advance,
        });
    }
    if at != bytes.len() {
        return None;
    }
    Some(DecodedShapedLine {
        ascent,
        descent,
        leading,
        total_advance,
        glyphs,
    })
}

/// Decodes a packed `"EXOG"` rasterized-glyph buffer, failing closed on bad magic,
/// invalid format, zero or `> MAX_GLYPH_DIM` dimensions, or mismatched pixel byte length.
pub fn decode_rasterized_glyph(bytes: &[u8]) -> Option<GlyphBitmap> {
    if bytes.len() < EXOG_HEADER_BYTES || bytes[0..4] != EXOG_MAGIC {
        return None;
    }
    let mut at = 4usize;
    let width = read_u32(bytes, &mut at)?;
    let height = read_u32(bytes, &mut at)?;
    if width == 0 || height == 0 || width > MAX_GLYPH_DIM || height > MAX_GLYPH_DIM {
        return None;
    }
    let bearing_x = read_i16(bytes, &mut at)?;
    let bearing_y = read_i16(bytes, &mut at)?;
    let fmt_byte = *bytes.get(at)?;
    at += 1;
    // Reserved 3 bytes must exist (validated by EXOG_HEADER_BYTES).
    at += 3;
    let (format, bpp) = match fmt_byte {
        0 => (GlyphFormat::Alpha8, 1usize),
        1 => (GlyphFormat::Rgba8, 4usize),
        _ => return None,
    };
    let pixel_len = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(bpp)?;
    let expected_len = EXOG_HEADER_BYTES.checked_add(pixel_len)?;
    if bytes.len() != expected_len {
        return None;
    }
    let pixels = bytes[at..expected_len].to_vec();
    Some(GlyphBitmap {
        width,
        height,
        bearing_x,
        bearing_y,
        format,
        pixels,
    })
}

/// Encodes a shaped line into `"EXSL"` bytes (used by tests and host bridges).
pub fn encode_shaped_line(line: &DecodedShapedLine) -> Vec<u8> {
    let mut out = Vec::with_capacity(EXSL_HEADER_BYTES + line.glyphs.len() * EXSL_GLYPH_BYTES);
    out.extend_from_slice(&EXSL_MAGIC);
    out.extend_from_slice(&line.ascent.to_le_bytes());
    out.extend_from_slice(&line.descent.to_le_bytes());
    out.extend_from_slice(&line.leading.to_le_bytes());
    out.extend_from_slice(&line.total_advance.to_le_bytes());
    out.extend_from_slice(&(line.glyphs.len() as u32).to_le_bytes());
    for g in &line.glyphs {
        out.extend_from_slice(&g.face_index.to_le_bytes());
        out.extend_from_slice(&g.gid.to_le_bytes());
        out.extend_from_slice(&g.flags.to_le_bytes());
        out.extend_from_slice(&g.x.to_le_bytes());
        out.extend_from_slice(&g.y.to_le_bytes());
        out.extend_from_slice(&g.advance.to_le_bytes());
    }
    out
}

/// Encodes a `GlyphBitmap` into `"EXOG"` bytes (used by tests and host bridges).
pub fn encode_rasterized_glyph(bmp: &GlyphBitmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(EXOG_HEADER_BYTES + bmp.pixels.len());
    out.extend_from_slice(&EXOG_MAGIC);
    out.extend_from_slice(&bmp.width.to_le_bytes());
    out.extend_from_slice(&bmp.height.to_le_bytes());
    out.extend_from_slice(&bmp.bearing_x.to_le_bytes());
    out.extend_from_slice(&bmp.bearing_y.to_le_bytes());
    let fmt = match bmp.format {
        GlyphFormat::Alpha8 => 0u8,
        GlyphFormat::Rgba8 => 1u8,
    };
    out.push(fmt);
    out.extend_from_slice(&[0u8; 3]);
    out.extend_from_slice(&bmp.pixels);
    out
}
