// Certified Ibex TS (`*.ibx.ts`) pixel-to-CellFrame rasterizer (`LLP 1211.002` D3).
// Transforms RGB24 / RGBA32 frames over an arbitrary source crop rect into 12-byte
// packed CellFrame buffers across all 7 raster modes:
//   mode 0 = Sextant (2x3, U+1FB00..U+1FB3B)
//   mode 1 = HalfBlock (1x2, U+2580)
//   mode 2 = Quadrant (2x2, U+2596..U+259F)
//   mode 3 = Braille (2x4, U+2800..U+28FF)
//   mode 4 = Ascii Bayer 4x4 colored luminance ramp
//   mode 5 = Shape (2x3 subpixel shape-matched ASCII+ANSI with full fg+bg coloring)
//   mode 6 = Mosaic (stylistic Sobel edge-aligned vibrant ANSI/ASCII art)

const FORMAT_RGBA32: i32 = 1;

const MODE_SEXTANT: i32 = 0;
const MODE_HALFBLOCK: i32 = 1;
const MODE_QUADRANT: i32 = 2;
const MODE_BRAILLE: i32 = 3;
const MODE_ASCII: i32 = 4;
const MODE_SHAPE: i32 = 5;
const MODE_MOSAIC: i32 = 6;

const FLAG_FG_BG: i32 = 3; // HAS_FG | HAS_BG

// @ibx:require(no-alloc, no-indirect-call, no-vm-boundary)
export function sextantCodepoint(mask: i32): i32 {
  const m: i32 = mask & 63;
  if (m === 0) return 0x20;
  if (m === 63) return 0x2588;
  if (m === 21) return 0x258c;
  if (m === 42) return 0x2590;
  let skip: i32 = 0;
  if (m > 21) skip = (skip + 1) | 0;
  if (m > 42) skip = (skip + 1) | 0;
  return (0x1fb00 + m - 1 - skip) | 0;
}

function quadrantCodepoint(mask: i32): i32 {
  switch (mask & 15) {
    case 0: return 0x20;
    case 1: return 0x2598;
    case 2: return 0x259d;
    case 3: return 0x2580;
    case 4: return 0x2596;
    case 5: return 0x258c;
    case 6: return 0x259e;
    case 7: return 0x259b;
    case 8: return 0x2597;
    case 9: return 0x259a;
    case 10: return 0x2590;
    case 11: return 0x259c;
    case 12: return 0x2584;
    case 13: return 0x2599;
    case 14: return 0x259f;
    default: return 0x2588;
  }
}

function asciiRampCodepoint(idx: i32): i32 {
  switch (idx) {
    case 0: return 32;  // ' '
    case 1: return 46;  // '.'
    case 2: return 58;  // ':'
    case 3: return 45;  // '-'
    case 4: return 61;  // '='
    case 5: return 43;  // '+'
    case 6: return 42;  // '*'
    case 7: return 35;  // '#'
    case 8: return 37;  // '%'
    default: return 64; // '@'
  }
}

function bayer4x4(row: i32, col: i32): i32 {
  const idx: i32 = (((row & 3) << 2) | (col & 3)) | 0;
  switch (idx) {
    case 0: return -8;
    case 1: return 0;
    case 2: return -6;
    case 3: return 2;
    case 4: return 4;
    case 5: return -4;
    case 6: return 6;
    case 7: return -2;
    case 8: return -5;
    case 9: return 3;
    case 10: return -7;
    case 11: return 1;
    case 12: return 7;
    case 13: return -1;
    case 14: return 5;
    default: return -3;
  }
}

// Pack 8-bit RGB into one u32 (`r | (g << 8) | (b << 16)`) for zero-allocation register returns.
function samplePixelPacked(
  src: BytesView,
  srcW: i32,
  srcH: i32,
  format: i32,
  x: i32,
  y: i32,
): u32 {
  const cx: i32 = x < 0 ? 0 : x >= srcW ? (srcW - 1) | 0 : x;
  const cy: i32 = y < 0 ? 0 : y >= srcH ? (srcH - 1) | 0 : y;
  const pix: i32 = (Math.imul(cy, srcW) + cx) | 0;
  if (format === FORMAT_RGBA32) {
    const off: i32 = pix << 2;
    const r0: i32 = i32(src[off]);
    const g0: i32 = i32(src[(off + 1) | 0]);
    const b0: i32 = i32(src[(off + 2) | 0]);
    const a: i32 = i32(src[(off + 3) | 0]);
    if (a === 255) {
      return (u32(r0) | (u32(g0) << 8) | (u32(b0) << 16)) >>> 0;
    }
    const r: u32 = u32(idiv(Math.imul(r0, a), 255));
    const g: u32 = u32(idiv(Math.imul(g0, a), 255));
    const b: u32 = u32(idiv(Math.imul(b0, a), 255));
    return (r | (g << 8) | (b << 16)) >>> 0;
  }
  const off: i32 = Math.imul(pix, 3);
  const r: u32 = u32(src[off]);
  const g: u32 = u32(src[(off + 1) | 0]);
  const b: u32 = u32(src[(off + 2) | 0]);
  return (r | (g << 8) | (b << 16)) >>> 0;
}

function sampleAreaPacked(
  src: BytesView,
  srcW: i32,
  srcH: i32,
  format: i32,
  x0: f64,
  y0: f64,
  x1: f64,
  y1: f64,
): u32 {
  const spanX: f64 = x1 - x0;
  const spanY: f64 = y1 - y0;
  if (spanX <= 1.5 && spanY <= 1.5) {
    const cx: i32 = i32((x0 + x1) * 0.5);
    const cy: i32 = i32((y0 + y1) * 0.5);
    return samplePixelPacked(src, srcW, srcH, format, cx, cy);
  }
  const ax: i32 = i32(x0 + spanX * 0.25);
  const bx: i32 = i32(x0 + spanX * 0.75);
  const ay: i32 = i32(y0 + spanY * 0.25);
  const by: i32 = i32(y0 + spanY * 0.75);
  const p00: u32 = samplePixelPacked(src, srcW, srcH, format, ax, ay);
  const p10: u32 = samplePixelPacked(src, srcW, srcH, format, bx, ay);
  const p01: u32 = samplePixelPacked(src, srcW, srcH, format, ax, by);
  const p11: u32 = samplePixelPacked(src, srcW, srcH, format, bx, by);
  const r: u32 = u32((((p00 & 255) + (p10 & 255) + (p01 & 255) + (p11 & 255) + 2) >>> 2) & 255);
  const g: u32 = u32(
    ((((p00 >>> 8) & 255) +
      ((p10 >>> 8) & 255) +
      ((p01 >>> 8) & 255) +
      ((p11 >>> 8) & 255) +
      2) >>>
      2) &
      255,
  );
  const b: u32 = u32(
    ((((p00 >>> 16) & 255) +
      ((p10 >>> 16) & 255) +
      ((p01 >>> 16) & 255) +
      ((p11 >>> 16) & 255) +
      2) >>>
      2) &
      255,
  );
  return (r | (g << 8) | (b << 16)) >>> 0;
}

function writeCell(
  out: Uint8Array,
  cellIdx: i32,
  cp: i32,
  fg: u32,
  bg: u32,
): void {
  const off: i32 = Math.imul(cellIdx, 12);
  out[off] = cp & 255;
  out[(off + 1) | 0] = (cp >>> 8) & 255;
  out[(off + 2) | 0] = (cp >>> 16) & 255;
  out[(off + 3) | 0] = (cp >>> 24) & 255;
  out[(off + 4) | 0] = i32(fg & 255);
  out[(off + 5) | 0] = i32((fg >>> 8) & 255);
  out[(off + 6) | 0] = i32((fg >>> 16) & 255);
  out[(off + 7) | 0] = FLAG_FG_BG;
  out[(off + 8) | 0] = i32(bg & 255);
  out[(off + 9) | 0] = i32((bg >>> 8) & 255);
  out[(off + 10) | 0] = i32((bg >>> 16) & 255);
  out[(off + 11) | 0] = 0;
}

function splitAndWrite(
  out: Uint8Array,
  cellIdx: i32,
  mode: i32,
  n: i32,
  s0: u32,
  s1: u32,
  s2: u32,
  s3: u32,
  s4: u32,
  s5: u32,
  s6: u32,
  s7: u32,
): void {
  let minR: i32 = 255;
  let maxR: i32 = 0;
  let minG: i32 = 255;
  let maxG: i32 = 0;
  let minB: i32 = 255;
  let maxB: i32 = 0;

  for (let k: i32 = 0; k < n; k = (k + 1) | 0) {
    let p: u32 = s0;
    if (k === 1) p = s1;
    else if (k === 2) p = s2;
    else if (k === 3) p = s3;
    else if (k === 4) p = s4;
    else if (k === 5) p = s5;
    else if (k === 6) p = s6;
    else if (k === 7) p = s7;
    const r: i32 = i32(p & 255);
    const g: i32 = i32((p >>> 8) & 255);
    const b: i32 = i32((p >>> 16) & 255);
    if (r < minR) minR = r;
    if (r > maxR) maxR = r;
    if (g < minG) minG = g;
    if (g > maxG) maxG = g;
    if (b < minB) minB = b;
    if (b > maxB) maxB = b;
  }

  const dr: i32 = (maxR - minR) | 0;
  const dg: i32 = (maxG - minG) | 0;
  const db: i32 = (maxB - minB) | 0;
  let chShift: i32 = 16;
  let thresh: i32 = (minB + maxB) >> 1;
  if (dg >= dr && dg >= db) {
    chShift = 8;
    thresh = (minG + maxG) >> 1;
  } else if (dr >= db) {
    chShift = 0;
    thresh = (minR + maxR) >> 1;
  }

  let mask: i32 = 0;
  let fgR: i32 = 0;
  let fgG: i32 = 0;
  let fgB: i32 = 0;
  let fgN: i32 = 0;
  let bgR: i32 = 0;
  let bgG: i32 = 0;
  let bgB: i32 = 0;
  let bgN: i32 = 0;

  for (let k: i32 = 0; k < n; k = (k + 1) | 0) {
    let p: u32 = s0;
    if (k === 1) p = s1;
    else if (k === 2) p = s2;
    else if (k === 3) p = s3;
    else if (k === 4) p = s4;
    else if (k === 5) p = s5;
    else if (k === 6) p = s6;
    else if (k === 7) p = s7;
    const v: i32 = i32((p >>> u32(chShift)) & 255);
    const r: i32 = i32(p & 255);
    const g: i32 = i32((p >>> 8) & 255);
    const b: i32 = i32((p >>> 16) & 255);
    if (v > thresh) {
      mask = mask | (1 << k);
      fgR = (fgR + r) | 0;
      fgG = (fgG + g) | 0;
      fgB = (fgB + b) | 0;
      fgN = (fgN + 1) | 0;
    } else {
      bgR = (bgR + r) | 0;
      bgG = (bgG + g) | 0;
      bgB = (bgB + b) | 0;
      bgN = (bgN + 1) | 0;
    }
  }

  let bgPacked: u32 = 0;
  if (bgN === 0) {
    const d: i32 = fgN > 0 ? fgN : 1;
    bgPacked =
      (u32(idiv(fgR, d)) | (u32(idiv(fgG, d)) << 8) | (u32(idiv(fgB, d)) << 16)) >>> 0;
  } else {
    bgPacked =
      (u32(idiv(bgR, bgN)) | (u32(idiv(bgG, bgN)) << 8) | (u32(idiv(bgB, bgN)) << 16)) >>> 0;
  }

  let fgPacked: u32 = bgPacked;
  if (fgN > 0) {
    fgPacked =
      (u32(idiv(fgR, fgN)) | (u32(idiv(fgG, fgN)) << 8) | (u32(idiv(fgB, fgN)) << 16)) >>> 0;
  }

  let cp: i32 = 0x20;
  if (mode === MODE_SEXTANT) cp = sextantCodepoint(mask);
  else if (mode === MODE_QUADRANT) cp = quadrantCodepoint(mask);
  else cp = (0x2800 + (mask & 255)) | 0;

  writeCell(out, cellIdx, cp, fgPacked, bgPacked);
}

const SHAPE_GLYPH_COUNT: i32 = 40;

// 40-glyph ASCII + ANSI shape dictionary for MODE_SHAPE (high-fidelity fg+bg shape matching).
// Each entry pairs a width-1 Unicode scalar with its 2x3 subcell ink weights [TL,TR,ML,MR,BL,BR]
// packed as 6 x 2-bit nibbles (0..3) in bits 0..11.
function shapeGlyphCodepoint(idx: i32): i32 {
  switch (idx) {
    case 0: return 0x2f;    // '/'
    case 1: return 0x5c;    // '\'
    case 2: return 0x2571;  // '╱'
    case 3: return 0x2572;  // '╲'
    case 4: return 0x25e2;  // '◢'
    case 5: return 0x25e3;  // '◣'
    case 6: return 0x25e4;  // '◤'
    case 7: return 0x25e5;  // '◥'
    case 8: return 0x2580;  // '▀'
    case 9: return 0x2584;  // '▄'
    case 10: return 0x258c; // '▌'
    case 11: return 0x2590; // '▐'
    case 12: return 0x5f;   // '_'
    case 13: return 0x203e; // '‾'
    case 14: return 0x2d;   // '-'
    case 15: return 0x3d;   // '='
    case 16: return 0x2500; // '─'
    case 17: return 0x2502; // '│'
    case 18: return 0x5b;   // '['
    case 19: return 0x5d;   // ']'
    case 20: return 0x28;   // '('
    case 21: return 0x29;   // ')'
    case 22: return 0x3c;   // '<'
    case 23: return 0x3e;   // '>'
    case 24: return 0x4c;   // 'L'
    case 25: return 0x37;   // '7'
    case 26: return 0x4a;   // 'J'
    case 27: return 0x72;   // 'r'
    case 28: return 0x2598; // '▘'
    case 29: return 0x259d; // '▝'
    case 30: return 0x2596; // '▖'
    case 31: return 0x2597; // '▗'
    case 32: return 0x25b2; // '▲'
    case 33: return 0x25bc; // '▼'
    case 34: return 0x25cf; // '●'
    case 35: return 0x6f;   // 'o'
    case 36: return 0x2a;   // '*'
    case 37: return 0x25;   // '%'
    case 38: return 0x2591; // '░'
    default: return 0x2592; // '▒'
  }
}

// Packed 6 x 2-bit ink weights: TL | (TR<<2) | (ML<<4) | (MR<<6) | (BL<<8) | (BR<<10)
function shapeGlyphPattern(idx: i32): i32 {
  switch (idx) {
    case 0: return 0 | (3 << 2) | (1 << 4) | (2 << 6) | (3 << 8) | (0 << 10); // '/'
    case 1: return 3 | (0 << 2) | (2 << 4) | (1 << 6) | (0 << 8) | (3 << 10); // '\'
    case 2: return 0 | (2 << 2) | (1 << 4) | (2 << 6) | (2 << 8) | (0 << 10); // '╱'
    case 3: return 2 | (0 << 2) | (2 << 4) | (1 << 6) | (0 << 8) | (2 << 10); // '╲'
    case 4: return 0 | (2 << 2) | (1 << 4) | (3 << 6) | (3 << 8) | (3 << 10); // '◢'
    case 5: return 2 | (0 << 2) | (3 << 4) | (1 << 6) | (3 << 8) | (3 << 10); // '◣'
    case 6: return 3 | (3 << 2) | (3 << 4) | (1 << 6) | (2 << 8) | (0 << 10); // '◤'
    case 7: return 3 | (3 << 2) | (1 << 4) | (3 << 6) | (0 << 8) | (2 << 10); // '◥'
    case 8: return 3 | (3 << 2) | (2 << 4) | (2 << 6) | (0 << 8) | (0 << 10); // '▀'
    case 9: return 0 | (0 << 2) | (2 << 4) | (2 << 6) | (3 << 8) | (3 << 10); // '▄'
    case 10: return 3 | (0 << 2) | (3 << 4) | (0 << 6) | (3 << 8) | (0 << 10); // '▌'
    case 11: return 0 | (3 << 2) | (0 << 4) | (3 << 6) | (0 << 8) | (3 << 10); // '▐'
    case 12: return 0 | (0 << 2) | (0 << 4) | (0 << 6) | (3 << 8) | (3 << 10); // '_'
    case 13: return 3 | (3 << 2) | (0 << 4) | (0 << 6) | (0 << 8) | (0 << 10); // '‾'
    case 14: return 0 | (0 << 2) | (2 << 4) | (2 << 6) | (0 << 8) | (0 << 10); // '-'
    case 15: return 2 | (2 << 2) | (0 << 4) | (0 << 6) | (2 << 8) | (2 << 10); // '='
    case 16: return 0 | (0 << 2) | (3 << 4) | (3 << 6) | (0 << 8) | (0 << 10); // '─'
    case 17: return 2 | (1 << 2) | (2 << 4) | (1 << 6) | (2 << 8) | (1 << 10); // '│'
    case 18: return 3 | (1 << 2) | (3 << 4) | (0 << 6) | (3 << 8) | (1 << 10); // '['
    case 19: return 1 | (3 << 2) | (0 << 4) | (3 << 6) | (1 << 8) | (3 << 10); // ']'
    case 20: return 0 | (2 << 2) | (3 << 4) | (0 << 6) | (0 << 8) | (2 << 10); // '('
    case 21: return 2 | (0 << 2) | (0 << 4) | (3 << 6) | (2 << 8) | (0 << 10); // ')'
    case 22: return 0 | (2 << 2) | (2 << 4) | (0 << 6) | (0 << 8) | (2 << 10); // '<'
    case 23: return 2 | (0 << 2) | (0 << 4) | (2 << 6) | (2 << 8) | (0 << 10); // '>'
    case 24: return 3 | (0 << 2) | (3 << 4) | (0 << 6) | (3 << 8) | (3 << 10); // 'L'
    case 25: return 3 | (3 << 2) | (0 << 4) | (2 << 6) | (1 << 8) | (0 << 10); // '7'
    case 26: return 0 | (3 << 2) | (0 << 4) | (3 << 6) | (3 << 8) | (3 << 10); // 'J'
    case 27: return 0 | (0 << 2) | (3 << 4) | (2 << 6) | (3 << 8) | (0 << 10); // 'r'
    case 28: return 3 | (0 << 2) | (1 << 4) | (0 << 6) | (0 << 8) | (0 << 10); // '▘'
    case 29: return 0 | (3 << 2) | (0 << 4) | (1 << 6) | (0 << 8) | (0 << 10); // '▝'
    case 30: return 0 | (0 << 2) | (1 << 4) | (0 << 6) | (3 << 8) | (0 << 10); // '▖'
    case 31: return 0 | (0 << 2) | (0 << 4) | (1 << 6) | (0 << 8) | (3 << 10); // '▗'
    case 32: return 1 | (1 << 2) | (2 << 4) | (2 << 6) | (3 << 8) | (3 << 10); // '▲'
    case 33: return 3 | (3 << 2) | (2 << 4) | (2 << 6) | (1 << 8) | (1 << 10); // '▼'
    case 34: return 1 | (1 << 2) | (3 << 4) | (3 << 6) | (1 << 8) | (1 << 10); // '●'
    case 35: return 0 | (0 << 2) | (2 << 4) | (2 << 6) | (2 << 8) | (2 << 10); // 'o'
    case 36: return 2 | (2 << 2) | (3 << 4) | (3 << 6) | (0 << 8) | (0 << 10); // '*'
    case 37: return 3 | (1 << 2) | (1 << 4) | (2 << 6) | (1 << 8) | (3 << 10); // '%'
    case 38: return 1 | (1 << 2) | (1 << 4) | (1 << 6) | (1 << 8) | (1 << 10); // '░'
    default: return 2 | (2 << 2) | (2 << 4) | (2 << 6) | (2 << 8) | (2 << 10); // '▒'
  }
}

function clampByte(v: i32): i32 {
  if (v < 0) return 0;
  if (v > 255) return 255;
  return v;
}

function rgbLuma(p: u32): i32 {
  const r: i32 = i32(p & 255);
  const g: i32 = i32((p >>> 8) & 255);
  const b: i32 = i32((p >>> 16) & 255);
  return ((Math.imul(r, 77) + Math.imul(g, 150) + Math.imul(b, 29)) >> 8) | 0;
}

function boostPackRgb(r: i32, g: i32, b: i32, satNum: i32, scaleNum: i32, lift: i32): u32 {
  const luma: i32 = ((Math.imul(r, 77) + Math.imul(g, 150) + Math.imul(b, 29)) >> 8) | 0;
  const sr: i32 = (luma + (Math.imul((r - luma) | 0, satNum) >> 4)) | 0;
  const sg: i32 = (luma + (Math.imul((g - luma) | 0, satNum) >> 4)) | 0;
  const sb: i32 = (luma + (Math.imul((b - luma) | 0, satNum) >> 4)) | 0;
  const fr: i32 = clampByte(((Math.imul(sr, scaleNum) >> 4) + lift) | 0);
  const fg: i32 = clampByte(((Math.imul(sg, scaleNum) >> 4) + lift) | 0);
  const fb: i32 = clampByte(((Math.imul(sb, scaleNum) >> 4) + lift) | 0);
  return (u32(fr) | (u32(fg) << 8) | (u32(fb) << 16)) >>> 0;
}

function shapeMatchAndWrite(
  out: Uint8Array,
  cellIdx: i32,
  s0: u32,
  s1: u32,
  s2: u32,
  s3: u32,
  s4: u32,
  s5: u32,
): void {
  let minR: i32 = 255;
  let maxR: i32 = 0;
  let minG: i32 = 255;
  let maxG: i32 = 0;
  let minB: i32 = 255;
  let maxB: i32 = 0;
  let sumR: i32 = 0;
  let sumG: i32 = 0;
  let sumB: i32 = 0;

  for (let k: i32 = 0; k < 6; k = (k + 1) | 0) {
    let p: u32 = s0;
    if (k === 1) p = s1;
    else if (k === 2) p = s2;
    else if (k === 3) p = s3;
    else if (k === 4) p = s4;
    else if (k === 5) p = s5;
    const r: i32 = i32(p & 255);
    const g: i32 = i32((p >>> 8) & 255);
    const b: i32 = i32((p >>> 16) & 255);
    sumR = (sumR + r) | 0;
    sumG = (sumG + g) | 0;
    sumB = (sumB + b) | 0;
    if (r < minR) minR = r;
    if (r > maxR) maxR = r;
    if (g < minG) minG = g;
    if (g > maxG) maxG = g;
    if (b < minB) minB = b;
    if (b > maxB) maxB = b;
  }

  const dr: i32 = (maxR - minR) | 0;
  const dg: i32 = (maxG - minG) | 0;
  const db: i32 = (maxB - minB) | 0;
  let chShift: i32 = 16;
  let lo: i32 = minB;
  let span: i32 = db;
  if (dg >= dr && dg >= db) {
    chShift = 8;
    lo = minG;
    span = dg;
  } else if (dr >= db) {
    chShift = 0;
    lo = minR;
    span = dr;
  }

  // Smooth flat patch: fill background square cleanly at full brightness.
  if (span < 10) {
    const avg: u32 =
      (u32(idiv(sumR, 6)) | (u32(idiv(sumG, 6)) << 8) | (u32(idiv(sumB, 6)) << 16)) >>> 0;
    writeCell(out, cellIdx, 0x20, avg, avg);
    return;
  }

  // Quantize each subpixel's position along the widest-spread RGB axis to 0..3.
  const halfSpan: i32 = span >> 1;
  const v0: i32 = i32((s0 >>> u32(chShift)) & 255);
  const v1: i32 = i32((s1 >>> u32(chShift)) & 255);
  const v2: i32 = i32((s2 >>> u32(chShift)) & 255);
  const v3: i32 = i32((s3 >>> u32(chShift)) & 255);
  const v4: i32 = i32((s4 >>> u32(chShift)) & 255);
  const v5: i32 = i32((s5 >>> u32(chShift)) & 255);

  const t0: i32 = idiv((Math.imul((v0 - lo) | 0, 3) + halfSpan) | 0, span);
  const t1: i32 = idiv((Math.imul((v1 - lo) | 0, 3) + halfSpan) | 0, span);
  const t2: i32 = idiv((Math.imul((v2 - lo) | 0, 3) + halfSpan) | 0, span);
  const t3: i32 = idiv((Math.imul((v3 - lo) | 0, 3) + halfSpan) | 0, span);
  const t4: i32 = idiv((Math.imul((v4 - lo) | 0, 3) + halfSpan) | 0, span);
  const t5: i32 = idiv((Math.imul((v5 - lo) | 0, 3) + halfSpan) | 0, span);

  // Subtle gradient (10..19): use gentle ANSI shade block so smooth gradients stay velvety.
  if (span < 20) {
    let bestShadeIdx: i32 = 38; // '░'
    const avgT: i32 = (t0 + t1 + t2 + t3 + t4 + t5) | 0;
    if (avgT >= 9) bestShadeIdx = 39; // '▒'
    const cp: i32 = shapeGlyphCodepoint(bestShadeIdx);
    const hiR: i32 = clampByte(((idiv(sumR, 6) + maxR) >> 1) | 0);
    const hiG: i32 = clampByte(((idiv(sumG, 6) + maxG) >> 1) | 0);
    const hiB: i32 = clampByte(((idiv(sumB, 6) + maxB) >> 1) | 0);
    const loR: i32 = clampByte(((idiv(sumR, 6) + minR) >> 1) | 0);
    const loG: i32 = clampByte(((idiv(sumG, 6) + minG) >> 1) | 0);
    const loB: i32 = clampByte(((idiv(sumB, 6) + minB) >> 1) | 0);
    const fgP: u32 = (u32(hiR) | (u32(hiG) << 8) | (u32(hiB) << 16)) >>> 0;
    const bgP: u32 = (u32(loR) | (u32(loG) << 8) | (u32(loB) << 16)) >>> 0;
    writeCell(out, cellIdx, cp, fgP, bgP);
    return;
  }

  let bestErr: i32 = 999999;
  let bestIdx: i32 = 0;

  for (let i: i32 = 0; i < SHAPE_GLYPH_COUNT; i = (i + 1) | 0) {
    const pat: i32 = shapeGlyphPattern(i);
    const w0: i32 = pat & 3;
    const w1: i32 = (pat >>> 2) & 3;
    const w2: i32 = (pat >>> 4) & 3;
    const w3: i32 = (pat >>> 6) & 3;
    const w4: i32 = (pat >>> 8) & 3;
    const w5: i32 = (pat >>> 10) & 3;

    const d0: i32 = (t0 - w0) | 0;
    const d1: i32 = (t1 - w1) | 0;
    const d2: i32 = (t2 - w2) | 0;
    const d3: i32 = (t3 - w3) | 0;
    const d4: i32 = (t4 - w4) | 0;
    const d5: i32 = (t5 - w5) | 0;
    const errN: i32 =
      (Math.imul(d0, d0) +
        Math.imul(d1, d1) +
        Math.imul(d2, d2) +
        Math.imul(d3, d3) +
        Math.imul(d4, d4) +
        Math.imul(d5, d5)) |
      0;
    if (errN < bestErr) {
      bestErr = errN;
      bestIdx = i;
    }

    const e0: i32 = (t0 - ((3 - w0) | 0)) | 0;
    const e1: i32 = (t1 - ((3 - w1) | 0)) | 0;
    const e2: i32 = (t2 - ((3 - w2) | 0)) | 0;
    const e3: i32 = (t3 - ((3 - w3) | 0)) | 0;
    const e4: i32 = (t4 - ((3 - w4) | 0)) | 0;
    const e5: i32 = (t5 - ((3 - w5) | 0)) | 0;
    const errI: i32 =
      (Math.imul(e0, e0) +
        Math.imul(e1, e1) +
        Math.imul(e2, e2) +
        Math.imul(e3, e3) +
        Math.imul(e4, e4) +
        Math.imul(e5, e5)) |
      0;
    if (errI < bestErr) {
      bestErr = errI;
      bestIdx = i;
    }
  }

  // Solve weighted foreground/background colors from the winning glyph's exact 2x3 coverage.
  const winPat: i32 = shapeGlyphPattern(bestIdx);
  let fgR: i32 = 0;
  let fgG: i32 = 0;
  let fgB: i32 = 0;
  let fgW: i32 = 0;
  let bgR: i32 = 0;
  let bgG: i32 = 0;
  let bgB: i32 = 0;
  let bgW: i32 = 0;

  for (let k: i32 = 0; k < 6; k = (k + 1) | 0) {
    let p: u32 = s0;
    if (k === 1) p = s1;
    else if (k === 2) p = s2;
    else if (k === 3) p = s3;
    else if (k === 4) p = s4;
    else if (k === 5) p = s5;
    const fw: i32 = (winPat >>> u32(k << 1)) & 3;
    const bw: i32 = (3 - fw) | 0;
    const r: i32 = i32(p & 255);
    const g: i32 = i32((p >>> 8) & 255);
    const b: i32 = i32((p >>> 16) & 255);
    fgR = (fgR + Math.imul(r, fw)) | 0;
    fgG = (fgG + Math.imul(g, fw)) | 0;
    fgB = (fgB + Math.imul(b, fw)) | 0;
    fgW = (fgW + fw) | 0;
    bgR = (bgR + Math.imul(r, bw)) | 0;
    bgG = (bgG + Math.imul(g, bw)) | 0;
    bgB = (bgB + Math.imul(b, bw)) | 0;
    bgW = (bgW + bw) | 0;
  }

  const fgDiv: i32 = fgW > 0 ? fgW : 1;
  const bgDiv: i32 = bgW > 0 ? bgW : 1;
  const fgPacked: u32 =
    (u32(idiv(fgR, fgDiv)) | (u32(idiv(fgG, fgDiv)) << 8) | (u32(idiv(fgB, fgDiv)) << 16)) >>> 0;
  const bgPacked: u32 =
    (u32(idiv(bgR, bgDiv)) | (u32(idiv(bgG, bgDiv)) << 8) | (u32(idiv(bgB, bgDiv)) << 16)) >>> 0;

  writeCell(out, cellIdx, shapeGlyphCodepoint(bestIdx), fgPacked, bgPacked);
}

// Stylistic vibrant edge-aligned ANSI/ASCII mosaic art (MODE_MOSAIC).
// Uses real 2x3 Sobel-like edge direction for crisp contour strokes plus colorful
// full-brightness tile backgrounds and geometric/typographic interior textures.
function mosaicAndWrite(
  out: Uint8Array,
  cellIdx: i32,
  row: i32,
  col: i32,
  s0: u32,
  s1: u32,
  s2: u32,
  s3: u32,
  s4: u32,
  s5: u32,
): void {
  const l0: i32 = rgbLuma(s0);
  const l1: i32 = rgbLuma(s1);
  const l2: i32 = rgbLuma(s2);
  const l3: i32 = rgbLuma(s3);
  const l4: i32 = rgbLuma(s4);
  const l5: i32 = rgbLuma(s5);

  // Horizontal & vertical brightness gradients plus diagonal corner energy.
  const gx: i32 = (((l1 + (l3 << 1) + l5) | 0) - ((l0 + (l2 << 1) + l4) | 0)) | 0;
  const gy: i32 = ((((l4 + l5) | 0) - ((l0 + l1) | 0)) << 1) | 0;
  const diagDiff: i32 = (((l0 + l5) | 0) - ((l1 + l4) | 0)) | 0;
  const agx: i32 = gx < 0 ? ((0 - gx) | 0) : gx;
  const agy: i32 = gy < 0 ? ((0 - gy) | 0) : gy;
  const adiag: i32 = diagDiff < 0 ? ((0 - diagDiff) | 0) : diagDiff;
  const edgeMag: i32 = (agx + agy) | 0;

  const avgLuma: i32 = idiv((l0 + l1 + l2 + l3 + l4 + l5) | 0, 6);

  let sumR: i32 = 0;
  let sumG: i32 = 0;
  let sumB: i32 = 0;
  let hiR: i32 = 0;
  let hiG: i32 = 0;
  let hiB: i32 = 0;
  let hiN: i32 = 0;
  let loR: i32 = 0;
  let loG: i32 = 0;
  let loB: i32 = 0;
  let loN: i32 = 0;

  for (let k: i32 = 0; k < 6; k = (k + 1) | 0) {
    let p: u32 = s0;
    let lk: i32 = l0;
    if (k === 1) { p = s1; lk = l1; }
    else if (k === 2) { p = s2; lk = l2; }
    else if (k === 3) { p = s3; lk = l3; }
    else if (k === 4) { p = s4; lk = l4; }
    else if (k === 5) { p = s5; lk = l5; }
    const r: i32 = i32(p & 255);
    const g: i32 = i32((p >>> 8) & 255);
    const b: i32 = i32((p >>> 16) & 255);
    sumR = (sumR + r) | 0;
    sumG = (sumG + g) | 0;
    sumB = (sumB + b) | 0;
    if (lk >= avgLuma) {
      hiR = (hiR + r) | 0;
      hiG = (hiG + g) | 0;
      hiB = (hiB + b) | 0;
      hiN = (hiN + 1) | 0;
    } else {
      loR = (loR + r) | 0;
      loG = (loG + g) | 0;
      loB = (loB + b) | 0;
      loN = (loN + 1) | 0;
    }
  }

  const avgR: i32 = idiv(sumR, 6);
  const avgG: i32 = idiv(sumG, 6);
  const avgB: i32 = idiv(sumB, 6);
  const hiDiv: i32 = hiN > 0 ? hiN : 1;
  const loDiv: i32 = loN > 0 ? loN : 1;
  const hR: i32 = hiN > 0 ? idiv(hiR, hiDiv) : avgR;
  const hG: i32 = hiN > 0 ? idiv(hiG, hiDiv) : avgG;
  const hB: i32 = hiN > 0 ? idiv(hiB, hiDiv) : avgB;
  const lR: i32 = loN > 0 ? idiv(loR, loDiv) : avgR;
  const lG: i32 = loN > 0 ? idiv(loG, loDiv) : avgG;
  const lB: i32 = loN > 0 ? idiv(loB, loDiv) : avgB;

  const phase: i32 = ((Math.imul(row, 3) + Math.imul(col, 5)) ^ (row >> 1)) & 3;
  let cp: i32 = 0x2591;
  let fgPacked: u32 = 0;
  let bgPacked: u32 = 0;

  if (edgeMag >= 115) {
    // Crisp glowing contour stroke over deep rich colored square.
    bgPacked = boostPackRgb(lR, lG, lB, 20, 12, 8);
    fgPacked = boostPackRgb(hR, hG, hB, 22, 17, 34);
    if (adiag > 95 && agx > 35 && agy > 35) {
      if (phase === 0) cp = 0x2573;      // '╳'
      else if (phase === 1) cp = 0x253c; // '┼'
      else if (phase === 2) cp = 0x25c8; // '◈'
      else cp = 0x2726;                  // '✦'
    } else if (agx > (agy << 1)) {
      if (edgeMag > 240) cp = phase < 2 ? 0x2503 : 0x2551;      // '┃' / '║'
      else cp = phase < 2 ? 0x2502 : 0x7c;                      // '│' / '|'
    } else if (agy > (agx << 1)) {
      if (edgeMag > 240) cp = phase < 2 ? 0x2501 : 0x2550;      // '━' / '═'
      else cp = phase < 2 ? 0x2500 : 0x3d;                      // '─' / '='
    } else if ((gx >= 0 && gy >= 0) || (gx < 0 && gy < 0)) {
      if (edgeMag > 230) cp = gx >= 0 ? 0x25e2 : 0x25e4;        // '◢' / '◤'
      else cp = phase < 2 ? 0x2571 : 0x2f;                      // '╱' / '/'
    } else {
      if (edgeMag > 230) cp = gx >= 0 ? 0x25e5 : 0x25e3;        // '◥' / '◣'
      else cp = phase < 2 ? 0x2572 : 0x5c;                      // '╲' / '\'
    }
  } else if (edgeMag >= 45) {
    // Medium structural texture: soft directional curves & strokes on full-color tile.
    bgPacked = boostPackRgb(avgR, avgG, avgB, 20, 14, 4);
    if (avgLuma > 205) {
      fgPacked = boostPackRgb(lR, lG, lB, 22, 11, -36);
    } else {
      fgPacked = boostPackRgb(hR, hG, hB, 22, 16, 36);
    }
    if (agx > (agy << 1)) {
      if (phase === 0) cp = gx >= 0 ? 0x29 : 0x28;              // ')' / '('
      else if (phase === 1) cp = gx >= 0 ? 0xbb : 0xab;         // '»' / '«'
      else if (phase === 2) cp = 0x21;                          // '!'
      else cp = 0x3a;                                           // ':'
    } else if (agy > (agx << 1)) {
      if (phase === 0) cp = 0x2248;                             // '≈'
      else if (phase === 1) cp = 0x7e;                          // '~'
      else if (phase === 2) cp = 0x2261;                        // '≡'
      else cp = 0x3d;                                           // '='
    } else if ((gx >= 0 && gy >= 0) || (gx < 0 && gy < 0)) {
      if (phase === 0) cp = 0x256d;                             // '╭'
      else if (phase === 1) cp = 0x256f;                        // '╯'
      else if (phase === 2) cp = 0x2f;                          // '/'
      else cp = 0x37;                                           // '7'
    } else {
      if (phase === 0) cp = 0x256e;                             // '╮'
      else if (phase === 1) cp = 0x2570;                        // '╰'
      else if (phase === 2) cp = 0x5c;                          // '\'
      else cp = 0x4c;                                           // 'L'
    }
  } else {
    // Smooth vibrant mosaic interior: luminous stained-glass colored squares + woven motifs.
    bgPacked = boostPackRgb(avgR, avgG, avgB, 21, 15, 8);
    if (avgLuma > 185) {
      fgPacked = boostPackRgb(avgR, avgG, avgB, 22, 11, -46);
    } else {
      fgPacked = boostPackRgb(avgR, avgG, avgB, 22, 17, 46);
    }
    if (avgLuma < 52) {
      if (phase === 0) cp = 0x00b7;      // '·'
      else if (phase === 1) cp = 0x2218; // '∘'
      else if (phase === 2) cp = 0x2236; // '∶'
      else cp = 0x2591;                  // '░'
    } else if (avgLuma < 104) {
      if (phase === 0) cp = 0x2591;      // '░'
      else if (phase === 1) cp = 0x2234; // '∴'
      else if (phase === 2) cp = 0x7e;   // '~'
      else cp = 0x63;                    // 'c'
    } else if (avgLuma < 156) {
      if (phase === 0) cp = 0x25c7;      // '◇'
      else if (phase === 1) cp = 0x25cb; // '○'
      else if (phase === 2) cp = 0x2592; // '▒'
      else cp = 0x2b;                    // '+'
    } else if (avgLuma < 208) {
      if (phase === 0) cp = 0x25c8;      // '◈'
      else if (phase === 1) cp = 0x25c9; // '◉'
      else if (phase === 2) cp = 0x2756; // '❖'
      else cp = 0x2a;                    // '*'
    } else {
      if (phase === 0) cp = 0x2726;      // '✦'
      else if (phase === 1) cp = 0x25c6; // '◆'
      else if (phase === 2) cp = 0x256c; // '╬'
      else cp = 0x40;                    // '@'
    }
  }

  writeCell(out, cellIdx, cp, fgPacked, bgPacked);
}

// @ibx:require(no-alloc, no-indirect-call, disjoint-buffers, no-vm-boundary)
export function rasterizePixelsToCells(
  src: BytesView,
  srcW: i32,
  srcH: i32,
  format: i32,
  sx0: f64,
  sy0: f64,
  sw: f64,
  sh: f64,
  cols: i32,
  rows: i32,
  mode: i32,
  outCells: Uint8Array,
): i32 {
  if (srcW <= 0 || srcH <= 0 || cols <= 0 || rows <= 0) return 0;
  const stride: i32 = format === FORMAT_RGBA32 ? 4 : 3;
  const totalPixels: i32 = Math.imul(srcW, srcH);
  const totalCells: i32 = Math.imul(cols, rows);
  if (i32(src.length) < Math.imul(totalPixels, stride)) return 0;
  if (i32(outCells.length) < Math.imul(totalCells, 12)) return 0;

  const cellW: f64 = sw / f64(cols);
  const cellH: f64 = sh / f64(rows);

  for (let row: i32 = 0; row < rows; row = (row + 1) | 0) {
    const py0: f64 = sy0 + f64(row) * cellH;
    const rowBase: i32 = Math.imul(row, cols);
    for (let col: i32 = 0; col < cols; col = (col + 1) | 0) {
      const px0: f64 = sx0 + f64(col) * cellW;
      const cellIdx: i32 = (rowBase + col) | 0;

      if (mode === MODE_HALFBLOCK) {
        const halfH: f64 = cellH * 0.5;
        const top: u32 = sampleAreaPacked(src, srcW, srcH, format, px0, py0, px0 + cellW, py0 + halfH);
        const bot: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0,
          py0 + halfH,
          px0 + cellW,
          py0 + cellH,
        );
        writeCell(outCells, cellIdx, 0x2580, top, bot);
      } else if (mode === MODE_SEXTANT || mode === MODE_SHAPE || mode === MODE_MOSAIC) {
        const subW: f64 = cellW * 0.5;
        const subH: f64 = cellH / 3.0;
        const s0: u32 = sampleAreaPacked(src, srcW, srcH, format, px0, py0, px0 + subW, py0 + subH);
        const s1: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0,
          px0 + cellW,
          py0 + subH,
        );
        const s2: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0,
          py0 + subH,
          px0 + subW,
          py0 + subH * 2.0,
        );
        const s3: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0 + subH,
          px0 + cellW,
          py0 + subH * 2.0,
        );
        const s4: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0,
          py0 + subH * 2.0,
          px0 + subW,
          py0 + cellH,
        );
        const s5: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0 + subH * 2.0,
          px0 + cellW,
          py0 + cellH,
        );
        if (mode === MODE_SEXTANT) {
          splitAndWrite(outCells, cellIdx, MODE_SEXTANT, 6, s0, s1, s2, s3, s4, s5, 0, 0);
        } else if (mode === MODE_SHAPE) {
          shapeMatchAndWrite(outCells, cellIdx, s0, s1, s2, s3, s4, s5);
        } else {
          mosaicAndWrite(outCells, cellIdx, row, col, s0, s1, s2, s3, s4, s5);
        }
      } else if (mode === MODE_QUADRANT) {
        const subW: f64 = cellW * 0.5;
        const subH: f64 = cellH * 0.5;
        const s0: u32 = sampleAreaPacked(src, srcW, srcH, format, px0, py0, px0 + subW, py0 + subH);
        const s1: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0,
          px0 + cellW,
          py0 + subH,
        );
        const s2: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0,
          py0 + subH,
          px0 + subW,
          py0 + cellH,
        );
        const s3: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0 + subH,
          px0 + cellW,
          py0 + cellH,
        );
        splitAndWrite(outCells, cellIdx, MODE_QUADRANT, 4, s0, s1, s2, s3, 0, 0, 0, 0);
      } else if (mode === MODE_BRAILLE) {
        const subW: f64 = cellW * 0.5;
        const subH: f64 = cellH * 0.25;
        const s0: u32 = sampleAreaPacked(src, srcW, srcH, format, px0, py0, px0 + subW, py0 + subH);
        const s1: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0,
          py0 + subH,
          px0 + subW,
          py0 + subH * 2.0,
        );
        const s2: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0,
          py0 + subH * 2.0,
          px0 + subW,
          py0 + subH * 3.0,
        );
        const s3: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0,
          px0 + cellW,
          py0 + subH,
        );
        const s4: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0 + subH,
          px0 + cellW,
          py0 + subH * 2.0,
        );
        const s5: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0 + subH * 2.0,
          px0 + cellW,
          py0 + subH * 3.0,
        );
        const s6: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0,
          py0 + subH * 3.0,
          px0 + subW,
          py0 + cellH,
        );
        const s7: u32 = sampleAreaPacked(
          src,
          srcW,
          srcH,
          format,
          px0 + subW,
          py0 + subH * 3.0,
          px0 + cellW,
          py0 + cellH,
        );
        splitAndWrite(outCells, cellIdx, MODE_BRAILLE, 8, s0, s1, s2, s3, s4, s5, s6, s7);
      } else {
        const p: u32 = sampleAreaPacked(src, srcW, srcH, format, px0, py0, px0 + cellW, py0 + cellH);
        const r: i32 = i32(p & 255);
        const g: i32 = i32((p >>> 8) & 255);
        const b: i32 = i32((p >>> 16) & 255);
        const luma: i32 = ((Math.imul(r, 77) + Math.imul(g, 150) + Math.imul(b, 29)) >> 8) | 0;
        const dither: i32 = (bayer4x4(row, col) << 1) | 0;
        let adj: i32 = (luma + dither) | 0;
        if (adj < 0) adj = 0;
        if (adj > 255) adj = 255;
        const idx: i32 = idiv(Math.imul(adj, 9), 255);
        const cp: i32 = asciiRampCodepoint(idx);
        const bg: u32 = (u32(idiv(r, 6)) | (u32(idiv(g, 6)) << 8) | (u32(idiv(b, 6)) << 16)) >>> 0;
        writeCell(outCells, cellIdx, cp, p, bg);
      }
    }
  }
  return totalCells;
}
