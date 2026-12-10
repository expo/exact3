//! Deterministic zero-dependency 5×7 ASCII + procedural RGBA8 color-emoji badge
//! fallback for Linux/headless tests and shader baking.
#![forbid(unsafe_code)]

use exact_gpu_painter::{ExglGlyph, ExglLine, ExglRun, GlyphBitmap, GlyphFormat};

/// Face index used for 5×7 monochrome ASCII glyphs in the fallback backend.
pub const FALLBACK_ALPHA_FACE: u32 = 0;
/// Face index used for procedural 16×16 premultiplied RGBA8 emoji badges in the fallback backend.
pub const FALLBACK_COLOR_FACE: u32 = 1;

pub const COLOR_BADGE_BASE: u16 = 0xE000;
pub const BADGE_BOLT: u16 = COLOR_BADGE_BASE; // ⚡
pub const BADGE_FIRE: u16 = COLOR_BADGE_BASE + 1; // 🔥
pub const BADGE_SHIELD: u16 = COLOR_BADGE_BASE + 2; // 🛡 / 🛡️
pub const BADGE_STAR: u16 = COLOR_BADGE_BASE + 3; // ★ / ⭐

fn emoji_badge_gid(ch: char) -> Option<u16> {
    match ch {
        '\u{26A1}' => Some(BADGE_BOLT),              // ⚡
        '\u{1F525}' => Some(BADGE_FIRE),             // 🔥
        '\u{1F6E1}' => Some(BADGE_SHIELD),           // 🛡
        '\u{2605}' | '\u{2B50}' => Some(BADGE_STAR), // ★ / ⭐
        _ => None,
    }
}

fn scale_for_size(size_px: f32) -> usize {
    if size_px >= 24.0 {
        3
    } else if size_px >= 14.0 {
        2
    } else {
        1
    }
}

/// Shapes one UTF-8 line into an `ExglLine` using the deterministic 5×7 font +
/// procedural RGBA8 emoji badges (`⚡`, `🔥`, `🛡️`, `★`).
pub fn shape_line(text: &str, size_px: f32, color_rgba: u32, decorations: u8) -> ExglLine {
    let size = if size_px.is_finite() && size_px > 0.0 {
        size_px
    } else {
        16.0
    };
    let scale = scale_for_size(size) as f32;
    let adv = 6.0 * scale;
    let badge_adv = (size * 1.15).clamp(16.0, 28.0);
    let baseline = (7.5 * scale).max(size * 0.8);
    let line_h = (9.5 * scale).max(size * 1.2);
    let size_bits = size.to_bits();

    let mut runs: Vec<ExglRun> = Vec::new();
    let mut pen = 0.0f32;
    let mut iter = text.char_indices().peekable();
    while let Some((byte_idx, ch)) = iter.next() {
        // Skip variation selector FE0F / ZWJ when following an emoji codepoint.
        if ch == '\u{FE0F}' || ch == '\u{200D}' {
            continue;
        }
        let mut end = byte_idx + ch.len_utf8();
        if let Some(&(_, next_ch)) = iter.peek() {
            if next_ch == '\u{FE0F}' {
                end += next_ch.len_utf8();
            }
        }
        if let Some(badge) = emoji_badge_gid(ch) {
            let g = ExglGlyph {
                gid: badge,
                x: pen,
                y: 0.0,
                advance: badge_adv,
                source_start: byte_idx as u32,
                source_end: end as u32,
            };
            push_run_glyph(&mut runs, FALLBACK_COLOR_FACE, size_bits, 0xFFFF_FFFF, 0, g);
            pen += badge_adv;
            continue;
        }
        let mapped = match ch {
            '\u{00B7}' | '\u{2022}' => '.', // middle dot · / bullet •
            other => other.to_ascii_uppercase(),
        };
        if mapped == ' ' {
            pen += adv * 0.7;
            continue;
        }
        if bitmap_5x7(mapped).is_some() {
            let g = ExglGlyph {
                gid: mapped as u16,
                x: pen,
                y: 0.0,
                advance: adv,
                source_start: byte_idx as u32,
                source_end: end as u32,
            };
            push_run_glyph(
                &mut runs,
                FALLBACK_ALPHA_FACE,
                size_bits,
                color_rgba,
                decorations,
                g,
            );
            pen += adv;
        }
    }

    ExglLine {
        origin_x: 0.0,
        origin_y: 0.0,
        baseline,
        used: pen,
        height: line_h,
        runs,
    }
}

fn push_run_glyph(
    runs: &mut Vec<ExglRun>,
    face_index: u32,
    size_bits: u32,
    color_rgba: u32,
    decorations: u8,
    glyph: ExglGlyph,
) {
    if let Some(last) = runs.last_mut() {
        if last.face_index == face_index
            && last.size_bits == size_bits
            && last.color_rgba == color_rgba
            && last.decorations == decorations
        {
            last.glyphs.push(glyph);
            return;
        }
    }
    runs.push(ExglRun {
        face_index,
        size_bits,
        color_rgba,
        decorations,
        glyphs: vec![glyph],
    });
}

/// Rasterizes one fallback glyph into either `Alpha8` (5×7 scaled) or `Rgba8` (16×16 badge).
pub fn rasterize(face_index: u32, gid: u16, size_bits: u32) -> Option<GlyphBitmap> {
    if face_index == FALLBACK_COLOR_FACE || gid >= COLOR_BADGE_BASE {
        return Some(rasterize_color_badge(gid));
    }
    if face_index != FALLBACK_ALPHA_FACE {
        return None;
    }
    let ch = char::from_u32(u32::from(gid))?;
    let pattern = bitmap_5x7(ch)?;
    let size_px = f32::from_bits(size_bits);
    let scale = scale_for_size(size_px);
    let w = 5 * scale;
    let h = 7 * scale;
    let mut pixels = vec![0u8; w * h];
    for (row, &bits) in pattern.iter().enumerate() {
        for col in 0..5 {
            if (bits >> (4 - col)) & 1 != 0 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        pixels[(row * scale + dy) * w + (col * scale + dx)] = 255;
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

fn rasterize_color_badge(gid: u16) -> GlyphBitmap {
    let dim = 16usize;
    let mut bytes = vec![0u8; dim * dim * 4];
    for y in 0..dim {
        for x in 0..dim {
            let fx = x as f32 - 7.5;
            let fy = y as f32 - 7.5;
            let r = (fx * fx + fy * fy).sqrt();
            let px = match gid {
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
                BADGE_FIRE => {
                    let flame = (fx * 1.15).powi(2) + (fy - 0.8).powi(2);
                    if flame <= 46.0 {
                        if flame <= 14.0 && fy > -1.0 {
                            [255, 245, 110, 255]
                        } else if flame <= 28.0 {
                            [255, 140, 24, 255]
                        } else {
                            [235, 52, 36, 240]
                        }
                    } else {
                        [0, 0, 0, 0]
                    }
                }
                BADGE_SHIELD => {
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
                _ => {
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
        '!' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100,
        ],
        _ => return None,
    })
}
