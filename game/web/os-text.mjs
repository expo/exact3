// Session-scoped Browser OffscreenCanvas 2D OS text shaping & glyph rasterization
// bridge (`exact_os_text`, P12: zero module-global mutable state).
// Packs little-endian "EXSL" (shape_line) and "EXOG" (rasterize_glyph) packets
// directly into WASM's caller-owned scratch buffer.

const MAX_GLYPH_DIM = 254;
const MAX_LINE_GLYPHS = 4096;
const MAX_INTERNED_GLYPHS = 4096;
const GLYPH_FLAG_COLOR = 1;
const FACE_REGULAR = 0;
const FACE_BOLD = 1;
const FACE_COLOR = 2;
const EMOJI_RE = /\p{Extended_Pictographic}/u;
const FONT_FAMILY = 'system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif';
const EMOJI_FAMILY = '"Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji", sans-serif';

const fontFor = (faceIndex, sizePx) => {
  const px = Math.max(1, Math.min(200, sizePx));
  if (faceIndex === FACE_COLOR) return `${px}px ${EMOJI_FAMILY}`;
  return `${faceIndex === FACE_BOLD ? '700' : '400'} ${px}px ${FONT_FAMILY}`;
};

/** Creates session-scoped `exact_os_text` WASM raw imports (`P12`). */
export function createOsTextImports(getMemory, { createCanvas } = {}) {
  const decoder = new TextDecoder('utf-8');
  const segmenter = typeof Intl !== 'undefined' && typeof Intl.Segmenter === 'function'
    ? new Intl.Segmenter(undefined, { granularity: 'grapheme' })
    : null;
  let canvas = null;
  let ctx = null;
  let unavailable = false;
  const glyphToId = new Map();
  const idToGlyph = [];

  const ensureCtx = () => {
    if (ctx) return ctx;
    if (unavailable) return null;
    try {
      canvas = createCanvas
        ? createCanvas(256, 256)
        : typeof OffscreenCanvas === 'function'
          ? new OffscreenCanvas(256, 256)
          : null;
      ctx = canvas?.getContext?.('2d', { willReadFrequently: true }) ?? null;
      if (!ctx) unavailable = true;
    } catch {
      unavailable = true;
      ctx = null;
    }
    return ctx;
  };

  const internGlyph = (grapheme) => {
    const existing = glyphToId.get(grapheme);
    if (existing !== undefined) return existing;
    if (idToGlyph.length >= MAX_INTERNED_GLYPHS) return null;
    const id = idToGlyph.length;
    idToGlyph.push(grapheme);
    glyphToId.set(grapheme, id);
    return id;
  };

  const graphemesOf = (text) => {
    if (segmenter) {
      const out = [];
      for (const { segment } of segmenter.segment(text)) out.push(segment);
      return out;
    }
    return [...text];
  };

  const shape_line = (ptr, len, sizePx, bold, outPtr, outCap) => {
    const c = ensureCtx();
    const mem = getMemory?.();
    if (!c || !mem || !Number.isFinite(sizePx) || sizePx <= 0 || len < 0 || outCap < 0) return 0;
    const u8 = new Uint8Array(mem.buffer);
    if (ptr < 0 || ptr + len > u8.length) return 0;
    const text = decoder.decode(u8.subarray(ptr, ptr + len));
    const segments = graphemesOf(text);
    const baseFace = bold ? FACE_BOLD : FACE_REGULAR;

    c.textBaseline = 'alphabetic';
    c.textAlign = 'left';
    c.font = fontFor(baseFace, sizePx);
    const lineMetrics = c.measureText(text || 'Mg');
    const ascent = Math.max(
      Number.isFinite(lineMetrics.fontBoundingBoxAscent) && lineMetrics.fontBoundingBoxAscent > 0
        ? lineMetrics.fontBoundingBoxAscent
        : Number.isFinite(lineMetrics.actualBoundingBoxAscent) && lineMetrics.actualBoundingBoxAscent > 0
          ? lineMetrics.actualBoundingBoxAscent
          : sizePx * 0.85,
      sizePx * 0.75,
    );
    const descent = Math.max(
      Number.isFinite(lineMetrics.fontBoundingBoxDescent) && lineMetrics.fontBoundingBoxDescent >= 0
        ? lineMetrics.fontBoundingBoxDescent
        : Number.isFinite(lineMetrics.actualBoundingBoxDescent) && lineMetrics.actualBoundingBoxDescent >= 0
          ? lineMetrics.actualBoundingBoxDescent
          : sizePx * 0.22,
      sizePx * 0.15,
    );
    const leading = Math.max(1, sizePx * 0.1);

    const glyphs = [];
    let pen = 0;
    for (const seg of segments) {
      if (glyphs.length >= MAX_LINE_GLYPHS) break;
      const isColor = EMOJI_RE.test(seg);
      const faceIndex = isColor ? FACE_COLOR : baseFace;
      c.font = fontFor(faceIndex, sizePx);
      const w = c.measureText(seg).width;
      const advance = Number.isFinite(w) && w >= 0 ? w : 0;
      if (seg.trim().length > 0) {
        const gid = internGlyph(seg);
        if (gid !== null) {
          glyphs.push({
            faceIndex,
            gid,
            flags: isColor ? GLYPH_FLAG_COLOR : 0,
            x: pen,
            y: 0,
            advance,
          });
        }
      }
      pen += advance;
    }

    const needed = 24 + glyphs.length * 20;
    if (needed > outCap) return needed;
    if (outPtr < 0 || outPtr + needed > u8.length) return 0;

    const view = new DataView(mem.buffer, outPtr, needed);
    u8[outPtr] = 0x45; // 'E'
    u8[outPtr + 1] = 0x58; // 'X'
    u8[outPtr + 2] = 0x53; // 'S'
    u8[outPtr + 3] = 0x4c; // 'L'
    view.setFloat32(4, ascent, true);
    view.setFloat32(8, descent, true);
    view.setFloat32(12, leading, true);
    view.setFloat32(16, pen, true);
    view.setUint32(20, glyphs.length, true);
    let at = 24;
    for (const g of glyphs) {
      view.setUint32(at, g.faceIndex, true);
      view.setUint16(at + 4, g.gid, true);
      view.setUint16(at + 6, g.flags, true);
      view.setFloat32(at + 8, g.x, true);
      view.setFloat32(at + 12, g.y, true);
      view.setFloat32(at + 16, g.advance, true);
      at += 20;
    }
    return needed;
  };

  const rasterize_glyph = (faceIndex, gid, sizePx, outPtr, outCap) => {
    const c = ensureCtx();
    const mem = getMemory?.();
    if (!c || !mem || !Number.isFinite(sizePx) || sizePx <= 0 || outCap < 0) return 0;
    if (gid < 0 || gid >= idToGlyph.length) return 0;
    const grapheme = idToGlyph[gid];
    const isColor = faceIndex === FACE_COLOR;

    const cw = canvas.width;
    const ch = canvas.height;
    c.clearRect(0, 0, cw, ch);
    c.font = fontFor(faceIndex, sizePx);
    c.textBaseline = 'alphabetic';
    c.textAlign = 'left';
    c.fillStyle = '#ffffff';

    const originX = 32;
    const originY = Math.min(ch - 32, Math.max(48, Math.ceil(sizePx * 1.4)));
    c.fillText(grapheme, originX, originY);

    const img = c.getImageData(0, 0, cw, ch);
    const data = img.data;
    let minX = cw;
    let minY = ch;
    let maxX = -1;
    let maxY = -1;
    for (let y = 0; y < ch; y++) {
      const row = y * cw * 4;
      for (let x = 0; x < cw; x++) {
        if (data[row + x * 4 + 3] > 0) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
      }
    }
    if (maxX < minX || maxY < minY) return 0;

    const padMinX = Math.max(0, minX - 1);
    const padMinY = Math.max(0, minY - 1);
    const padMaxX = Math.min(cw - 1, maxX + 1);
    const padMaxY = Math.min(ch - 1, maxY + 1);
    const w = Math.min(MAX_GLYPH_DIM, padMaxX - padMinX + 1);
    const h = Math.min(MAX_GLYPH_DIM, padMaxY - padMinY + 1);
    if (w <= 0 || h <= 0) return 0;

    const bpp = isColor ? 4 : 1;
    const needed = 20 + w * h * bpp;
    if (needed > outCap) return needed;

    const u8 = new Uint8Array(mem.buffer);
    if (outPtr < 0 || outPtr + needed > u8.length) return 0;

    const bearingX = Math.max(-32768, Math.min(32767, padMinX - originX));
    const bearingY = Math.max(-32768, Math.min(32767, originY - padMinY));
    const view = new DataView(mem.buffer, outPtr, 20);
    u8[outPtr] = 0x45; // 'E'
    u8[outPtr + 1] = 0x58; // 'X'
    u8[outPtr + 2] = 0x4f; // 'O'
    u8[outPtr + 3] = 0x47; // 'G'
    view.setUint32(4, w, true);
    view.setUint32(8, h, true);
    view.setInt16(12, bearingX, true);
    view.setInt16(14, bearingY, true);
    u8[outPtr + 16] = isColor ? 1 : 0;
    u8[outPtr + 17] = 0;
    u8[outPtr + 18] = 0;
    u8[outPtr + 19] = 0;

    let dst = outPtr + 20;
    if (isColor) {
      // Canvas2D ImageData is straight alpha; exact-gpu-painter expects premultiplied RGBA8.
      for (let row = 0; row < h; row++) {
        const srcRow = (padMinY + row) * cw * 4 + padMinX * 4;
        for (let col = 0; col < w; col++) {
          const s = srcRow + col * 4;
          const a = data[s + 3];
          u8[dst] = ((data[s] * a + 127) / 255) | 0;
          u8[dst + 1] = ((data[s + 1] * a + 127) / 255) | 0;
          u8[dst + 2] = ((data[s + 2] * a + 127) / 255) | 0;
          u8[dst + 3] = a;
          dst += 4;
        }
      }
    } else {
      for (let row = 0; row < h; row++) {
        const srcRow = (padMinY + row) * cw * 4 + padMinX * 4;
        for (let col = 0; col < w; col++) {
          u8[dst++] = data[srcRow + col * 4 + 3];
        }
      }
    }
    return needed;
  };

  return { exact_os_text: { shape_line, rasterize_glyph } };
}
