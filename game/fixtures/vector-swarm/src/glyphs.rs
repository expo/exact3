//! Built-in deterministic bitmap `GlyphRasterizer` for Vector Swarm (LLP 1239).
//!
//! Supplies both:
//! - `GlyphFormat::Alpha8` crisp 2×-scaled `5×7` bitmap font glyphs for HUD telemetry
//!   and EXGL v3 text runs (ASCII digits, uppercase letters, symbols).
//! - `GlyphFormat::Rgba8` vibrant color badge glyphs (`gid >= COLOR_BADGE_BASE`:
//!   neon shield core, lightning pulse emblem, star wave badge) proving the dual-atlas
//!   alpha + RGBA8 color emoji pipeline end-to-end with zero external font files.
#![forbid(unsafe_code)]

use exact_gpu_painter::{
    ExglDoc, ExglGlyph, ExglLine, ExglRun, GlyphBitmap, GlyphFormat, GlyphRasterizer,
    EXGL_DECO_LINE_THROUGH, EXGL_DECO_UNDERLINE, EXGL_MAX_VERSION,
};

pub const COLOR_BADGE_BASE: u16 = 0xE000;
pub const BADGE_CORE: u16 = COLOR_BADGE_BASE;
pub const BADGE_BOLT: u16 = COLOR_BADGE_BASE + 1;
pub const BADGE_STAR: u16 = COLOR_BADGE_BASE + 2;

/// Deterministic pixel-art + color-badge glyph rasterizer.
#[derive(Default)]
pub struct SwarmGlyphRasterizer;

impl GlyphRasterizer for SwarmGlyphRasterizer {
    fn rasterize(&mut self, _face_index: u32, gid: u16, size_bits: u32) -> Option<GlyphBitmap> {
        if gid >= COLOR_BADGE_BASE {
            return Some(rasterize_color_badge(gid));
        }
        let ch = char::from_u32(u32::from(gid))?;
        let pattern = bitmap_5x7(ch)?;
        let size_px = f32::from_bits(size_bits);
        let scale = if size_px >= 20.0 { 3usize } else { 2usize };
        let w = 5 * scale;
        let h = 7 * scale;
        let mut pixels = vec![0u8; w * h];
        for (row, &bits) in pattern.iter().enumerate() {
            for col in 0..5 {
                let on = (bits >> (4 - col)) & 1 != 0;
                if on {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = col * scale + dx;
                            let py = row * scale + dy;
                            pixels[py * w + px] = 255;
                        }
                    }
                }
            }
        }
        Some(GlyphBitmap {
            format: GlyphFormat::Alpha8,
            width: w as u32,
            height: h as u32,
            bearing_x: 0,
            bearing_y: h as i16,
            pixels,
        })
    }
}

/// Build an EXGL v3 document containing a color-badge + uppercase text banner with
/// optional underline/line-through decorations so `exact-gpu-painter`'s `decode_exgl`
/// and dual-atlas glyph shaders are exercised on every frame.
pub fn build_exgl_banner(
    badge_gid: u16,
    headline: &str,
    subline: &str,
    size_px: f32,
    color_rgba: u32,
    sub_color_rgba: u32,
) -> ExglDoc {
    let scale = if size_px >= 20.0 { 3.0 } else { 2.0 };
    let adv = 6.0 * scale;
    let line_h = 9.0 * scale;
    let baseline = 7.5 * scale;

    let mut head_runs = vec![ExglRun {
        face_index: 1,
        size_bits: size_px.to_bits(),
        color_rgba: 0xFFFF_FFFF,
        decorations: 0,
        glyphs: vec![ExglGlyph {
            gid: badge_gid,
            x: 0.0,
            y: 0.0,
            advance: 20.0,
            source_start: 0,
            source_end: 0,
        }],
    }];
    let mut head_glyphs = Vec::new();
    let mut pen = 24.0f32;
    for (i, ch) in headline.chars().enumerate() {
        let up = ch.to_ascii_uppercase();
        if up != ' ' {
            head_glyphs.push(ExglGlyph {
                gid: up as u16,
                x: pen,
                y: 0.0,
                advance: adv,
                source_start: i as u32,
                source_end: (i + 1) as u32,
            });
        }
        pen += adv;
    }
    head_runs.push(ExglRun {
        face_index: 0,
        size_bits: size_px.to_bits(),
        color_rgba,
        decorations: EXGL_DECO_UNDERLINE,
        glyphs: head_glyphs,
    });

    let mut sub_glyphs = Vec::new();
    let mut sub_pen = 4.0f32;
    let sub_size = 14.0f32;
    let sub_adv = 12.0f32;
    for (i, ch) in subline.chars().enumerate() {
        let up = ch.to_ascii_uppercase();
        if up != ' ' {
            sub_glyphs.push(ExglGlyph {
                gid: up as u16,
                x: sub_pen,
                y: 0.0,
                advance: sub_adv,
                source_start: i as u32,
                source_end: (i + 1) as u32,
            });
        }
        sub_pen += sub_adv;
    }
    let sub_runs = vec![
        ExglRun {
            face_index: 1,
            size_bits: sub_size.to_bits(),
            color_rgba: 0xFFFF_FFFF,
            decorations: 0,
            glyphs: vec![ExglGlyph {
                gid: BADGE_STAR,
                x: sub_pen + 4.0,
                y: 0.0,
                advance: 18.0,
                source_start: 0,
                source_end: 0,
            }],
        },
        ExglRun {
            face_index: 0,
            size_bits: sub_size.to_bits(),
            color_rgba: sub_color_rgba,
            decorations: if subline.contains("OFF") {
                EXGL_DECO_LINE_THROUGH
            } else {
                0
            },
            glyphs: sub_glyphs,
        },
    ];

    ExglDoc {
        version: EXGL_MAX_VERSION,
        flags: 0,
        rtl: false,
        source_text: format!("{headline}\n{subline}"),
        lines: vec![
            ExglLine {
                origin_x: 0.0,
                origin_y: 0.0,
                baseline,
                used: pen,
                height: line_h,
                runs: head_runs,
            },
            ExglLine {
                origin_x: 0.0,
                origin_y: line_h + 6.0,
                baseline: 15.0,
                used: sub_pen + 22.0,
                height: 18.0,
                runs: sub_runs,
            },
        ],
    }
}

fn rasterize_color_badge(gid: u16) -> GlyphBitmap {
    let dim = 16usize;
    let mut bytes = vec![0u8; dim * dim * 4];
    for y in 0..dim {
        for x in 0..dim {
            let fx = x as f32 - 7.5;
            let fy = y as f32 - 7.5;
            let r = (fx * fx + fy * fy).sqrt();
            let px = match gid {
                BADGE_CORE => {
                    if r <= 7.2 {
                        let ring = (r - 5.2).abs() < 1.3;
                        let core = r < 2.8;
                        if core {
                            [255, 255, 255, 255]
                        } else if ring {
                            [45, 240, 255, 255]
                        } else {
                            [18, 95, 190, 230]
                        }
                    } else {
                        [0, 0, 0, 0]
                    }
                }
                BADGE_BOLT => {
                    if r <= 7.2 {
                        let bolt = (fx + fy * 0.45).abs() < 1.8 && fy.abs() < 5.2;
                        if bolt {
                            [255, 232, 68, 255]
                        } else {
                            [225, 45, 155, 235]
                        }
                    } else {
                        [0, 0, 0, 0]
                    }
                }
                _ => {
                    // Star badge
                    let diamond = fx.abs() + fy.abs();
                    if diamond <= 6.8 {
                        if diamond <= 2.6 {
                            [255, 255, 255, 255]
                        } else {
                            [255, 198, 42, 255]
                        }
                    } else {
                        [0, 0, 0, 0]
                    }
                }
            };
            let idx = (y * dim + x) * 4;
            // Premultiplied RGBA8 for `fs_glyph_color`.
            let a = u16::from(px[3]);
            bytes[idx] = ((u16::from(px[0]) * a + 127) / 255) as u8;
            bytes[idx + 1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
            bytes[idx + 2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
            bytes[idx + 3] = px[3];
        }
    }
    GlyphBitmap {
        format: GlyphFormat::Rgba8,
        width: dim as u32,
        height: dim as u32,
        bearing_x: 0,
        bearing_y: dim as i16,
        pixels: bytes,
    }
}

fn bitmap_5x7(ch: char) -> Option<[u8; 7]> {
    Some(match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        ':' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        '%' => [
            0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011,
        ],
        '|' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        _ => return None,
    })
}
