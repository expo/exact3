//! Pure-integer deterministic ASTC 4x4 LDR block encoder (LLP 1226.001 D2,
//! LLP 1183.008.011 Z1).
//!
//! Uses zero floating-point operations so encoded blocks are bit-identical
//! across x86-64, arm64, and `wasm32-unknown-unknown`:
//! - Uniform 4x4 blocks emit a bit-exact 2D LDR void-extent block (`0xDFC`).
//! - Opaque non-uniform 4x4 blocks emit single-partition CEM 8 (LDR RGB direct,
//!   6 literal `u8` endpoints ordered with `s1 >= s0` to avoid blue contraction)
//!   with 4x4 3-bit weights (`H=0, R=7`, block mode `0x053`, 8 unquantized levels).
//! - Alpha non-uniform 4x4 blocks emit single-partition CEM 12 (LDR RGBA direct,
//!   8 literal `u8` endpoints ordered with `s1 >= s0`) with 4x4 2-bit weights
//!   (`H=0, R=4`, block mode `0x042`, 4 unquantized levels).

/// Unquantized ASTC 3-bit weight levels (Khronos ASTC Table C.2.26, `0..=64`).
const WEIGHTS_3BIT: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
/// Unquantized ASTC 2-bit weight levels (Khronos ASTC Table C.2.26, `0..=64`).
const WEIGHTS_2BIT: [i32; 4] = [0, 21, 43, 64];

/// Encodes one 4x4 RGBA8 block (row-major, 16 pixels) into a 16-byte ASTC 4x4 LDR block.
pub fn encode_block_4x4(pixels: &[[u8; 4]; 16]) -> [u8; 16] {
    let first = pixels[0];
    if pixels.iter().all(|&p| p == first) {
        return encode_void_extent(first);
    }
    let opaque = pixels.iter().all(|p| p[3] == 255);
    if opaque {
        encode_cem8_3bit(pixels)
    } else {
        encode_cem12_2bit(pixels)
    }
}

/// Encodes an RGBA8 image of `width x height` pixels into tightly-packed ASTC 4x4 LDR blocks.
/// Edge pixels beyond `width`/`height` for non-multiple-of-4 mips (1x1, 2x2) are clamped.
pub fn encode_image_4x4(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let bx = width.div_ceil(4);
    let by = height.div_ceil(4);
    let mut out = Vec::with_capacity((bx * by * 16) as usize);
    for ty in 0..by {
        for tx in 0..bx {
            let mut block = [[0u8; 4]; 16];
            for py in 0..4u32 {
                let sy = (ty * 4 + py).min(height - 1);
                for px in 0..4u32 {
                    let sx = (tx * 4 + px).min(width - 1);
                    let off = ((sy * width + sx) * 4) as usize;
                    block[(py * 4 + px) as usize] =
                        [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]];
                }
            }
            out.extend_from_slice(&encode_block_4x4(&block));
        }
    }
    out
}

/// Bit-exact 2D LDR void-extent block for a uniform RGBA8 block.
pub fn encode_void_extent(rgba: [u8; 4]) -> [u8; 16] {
    let mut out = [
        0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    for (i, &c) in rgba.iter().enumerate() {
        let u16_val = (u16::from(c) << 8) | u16::from(c);
        let le = u16_val.to_le_bytes();
        out[8 + i * 2] = le[0];
        out[9 + i * 2] = le[1];
    }
    out
}

/// Picks min/max bounding endpoints along the block's channels using pure integers,
/// ordered so `c1.r + c1.g + c1.b >= c0.r + c0.g + c0.b` (no ASTC blue contraction).
fn pick_endpoints(pixels: &[[u8; 4]; 16], include_alpha: bool) -> ([u8; 4], [u8; 4]) {
    let mut cmin = [255u8; 4];
    let mut cmax = [0u8; 4];
    for p in pixels {
        for ch in 0..4 {
            if p[ch] < cmin[ch] {
                cmin[ch] = p[ch];
            }
            if p[ch] > cmax[ch] {
                cmax[ch] = p[ch];
            }
        }
    }
    // Use actual extreme texels along the dominant axis so diagonals stay accurate.
    let mut best_axis = 0usize;
    let mut best_span = 0u8;
    let axes = if include_alpha { 4 } else { 3 };
    for ch in 0..axes {
        let span = cmax[ch] - cmin[ch];
        if span > best_span {
            best_span = span;
            best_axis = ch;
        }
    }
    let mut sum = [0i64; 4];
    for p in pixels {
        for ch in 0..4 {
            sum[ch] += i64::from(p[ch]);
        }
    }
    let mut low = [0u8; 4];
    let mut high = [0u8; 4];
    for ch in 0..4 {
        let mut cov = 0i64;
        for p in pixels {
            let da = i64::from(p[best_axis]) * 16 - sum[best_axis];
            let dc = i64::from(p[ch]) * 16 - sum[ch];
            cov += da * dc;
        }
        if cov >= 0 {
            low[ch] = cmin[ch];
            high[ch] = cmax[ch];
        } else {
            low[ch] = cmax[ch];
            high[ch] = cmin[ch];
        }
    }
    let s0 = i32::from(low[0]) + i32::from(low[1]) + i32::from(low[2]);
    let s1 = i32::from(high[0]) + i32::from(high[1]) + i32::from(high[2]);
    if s1 < s0 {
        (high, low)
    } else {
        (low, high)
    }
}

/// Finds the quantized weight index minimizing squared integer RGBA error.
fn best_weight<const N: usize>(
    px: [u8; 4],
    e0: [u8; 4],
    e1: [u8; 4],
    levels: &[i32; N],
    include_alpha: bool,
) -> u8 {
    let channels = if include_alpha { 4 } else { 3 };
    let mut best_idx = 0usize;
    let mut best_err = i64::MAX;
    for (idx, &w) in levels.iter().enumerate() {
        let mut err = 0i64;
        for ch in 0..channels {
            let pred = ((64 - w) * i32::from(e0[ch]) + w * i32::from(e1[ch]) + 32) >> 6;
            let d = i64::from(pred - i32::from(px[ch]));
            err += d * d;
        }
        if err < best_err {
            best_err = err;
            best_idx = idx;
        }
    }
    best_idx as u8
}

#[inline]
fn set_bits_lsb(block: &mut u128, bit_pos: u32, width: u32, value: u32) {
    let mask = (1u128 << width) - 1;
    *block |= (u128::from(value) & mask) << bit_pos;
}

#[inline]
fn write_weights_reversed(block: &mut u128, weights: &[u8; 16], bits_per_weight: u32) {
    let mut bit_idx = 0u32;
    for &w in weights {
        for b in 0..bits_per_weight {
            if (w >> b) & 1 != 0 {
                *block |= 1u128 << (127 - bit_idx);
            }
            bit_idx += 1;
        }
    }
}

fn encode_cem8_3bit(pixels: &[[u8; 4]; 16]) -> [u8; 16] {
    let (e0, e1) = pick_endpoints(pixels, false);
    let mut weights = [0u8; 16];
    for (i, &px) in pixels.iter().enumerate() {
        weights[i] = best_weight(px, e0, e1, &WEIGHTS_3BIT, false);
    }
    let mut bits: u128 = 0;
    // Block mode: W=4 (B=0), H=4 (A=2), D=0, H_prec=0, R=7 (3-bit weights) => 0x053
    set_bits_lsb(&mut bits, 0, 11, 0x053);
    // 1 partition => 0b00 at bits 11..13
    set_bits_lsb(&mut bits, 11, 2, 0);
    // CEM = 8 (LDR RGB direct) at bits 13..17
    set_bits_lsb(&mut bits, 13, 4, 8);
    // 6 literal u8 endpoints: r0, r1, g0, g1, b0, b1 at bits 17..65
    let endpoints = [e0[0], e1[0], e0[1], e1[1], e0[2], e1[2]];
    for (i, &val) in endpoints.iter().enumerate() {
        set_bits_lsb(&mut bits, 17 + (i as u32) * 8, 8, u32::from(val));
    }
    write_weights_reversed(&mut bits, &weights, 3);
    bits.to_le_bytes()
}

fn encode_cem12_2bit(pixels: &[[u8; 4]; 16]) -> [u8; 16] {
    let (e0, e1) = pick_endpoints(pixels, true);
    let mut weights = [0u8; 16];
    for (i, &px) in pixels.iter().enumerate() {
        weights[i] = best_weight(px, e0, e1, &WEIGHTS_2BIT, true);
    }
    let mut bits: u128 = 0;
    // Block mode: W=4 (B=0), H=4 (A=2), D=0, H_prec=0, R=4 (2-bit weights) => 0x042
    set_bits_lsb(&mut bits, 0, 11, 0x042);
    // 1 partition => 0b00 at bits 11..13
    set_bits_lsb(&mut bits, 11, 2, 0);
    // CEM = 12 (LDR RGBA direct) at bits 13..17
    set_bits_lsb(&mut bits, 13, 4, 12);
    // 8 literal u8 endpoints: r0, r1, g0, g1, b0, b1, a0, a1 at bits 17..81
    let endpoints = [e0[0], e1[0], e0[1], e1[1], e0[2], e1[2], e0[3], e1[3]];
    for (i, &val) in endpoints.iter().enumerate() {
        set_bits_lsb(&mut bits, 17 + (i as u32) * 8, 8, u32::from(val));
    }
    write_weights_reversed(&mut bits, &weights, 2);
    bits.to_le_bytes()
}

/// Decodes an ASTC 4x4 block emitted by [`encode_block_4x4`] back to RGBA8
/// (hostless reference decoder for unit tests and fidelity bounds).
pub fn decode_block_4x4_reference(block: &[u8; 16]) -> Option<[[u8; 4]; 16]> {
    let bits = u128::from_le_bytes(*block);
    // Void-extent 2D LDR check: bits 0..12 == 0xDFC
    if (bits & 0xFFF) == 0xDFC {
        let mut rgba = [0u8; 4];
        for (i, ch) in rgba.iter_mut().enumerate() {
            let u16_val = u16::from_le_bytes([block[8 + i * 2], block[9 + i * 2]]);
            *ch = (u16_val >> 8) as u8;
        }
        return Some([rgba; 16]);
    }
    let mode = (bits & 0x7FF) as u32;
    let parts = ((bits >> 11) & 0x3) as u32;
    let cem = ((bits >> 13) & 0xF) as u32;
    if parts != 0 {
        return None;
    }
    let (bits_per_weight, include_alpha) = match (mode, cem) {
        (0x053, 8) => (3u32, false),
        (0x042, 12) => (2u32, true),
        _ => return None,
    };
    let read_u8 = |idx: u32| -> u8 { ((bits >> (17 + idx * 8)) & 0xFF) as u8 };
    let (e0, e1) = if include_alpha {
        (
            [read_u8(0), read_u8(2), read_u8(4), read_u8(6)],
            [read_u8(1), read_u8(3), read_u8(5), read_u8(7)],
        )
    } else {
        (
            [read_u8(0), read_u8(2), read_u8(4), 255],
            [read_u8(1), read_u8(3), read_u8(5), 255],
        )
    };
    let mut out = [[0u8; 4]; 16];
    for (i, px) in out.iter_mut().enumerate() {
        let mut q = 0usize;
        for b in 0..bits_per_weight {
            let bit_idx = (i as u32) * bits_per_weight + b;
            if (bits >> (127 - bit_idx)) & 1 != 0 {
                q |= 1 << b;
            }
        }
        let w = if bits_per_weight == 3 {
            WEIGHTS_3BIT[q]
        } else {
            WEIGHTS_2BIT[q]
        };
        for ch in 0..4 {
            px[ch] = (((64 - w) * i32::from(e0[ch]) + w * i32::from(e1[ch]) + 32) >> 6) as u8;
        }
    }
    Some(out)
}
