// Unit & seeded W1 tests for game/web/os-text.mjs (OffscreenCanvas 2D OS text bridge)
// and OS_TEXT=false compile-time deletion-equivalence (0 B when unused).
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { describe, test } from 'bun:test';
import { createOsTextImports } from '../os-text.mjs';
import { soundGate, withoutGate } from '../build.mjs';

function makeMockCanvas(width = 256, height = 256) {
  const pixels = new Uint8ClampedArray(width * height * 4);
  let lastFont = '';
  const ctx = {
    font: '',
    textBaseline: 'alphabetic',
    textAlign: 'left',
    fillStyle: '#ffffff',
    clearRect() {
      pixels.fill(0);
    },
    measureText(str) {
      lastFont = this.font;
      const px = parseFloat(this.font.match(/(\d+(?:\.\d+)?)px/)?.[1] ?? '16');
      const count = [...str].length;
      return {
        width: count * px * 0.6,
        fontBoundingBoxAscent: px * 0.85,
        fontBoundingBoxDescent: px * 0.25,
        actualBoundingBoxAscent: px * 0.8,
        actualBoundingBoxDescent: px * 0.2,
      };
    },
    fillText(str, ox, oy) {
      lastFont = this.font;
      const isEmoji = /Emoji/i.test(this.font);
      // Paint a deterministic 4x6 block at (ox+1, oy-6) with semi-transparent chromatic RGBA for emoji
      // or monochrome alpha for regular text.
      for (let dy = -6; dy < 0; dy++) {
        for (let dx = 1; dx < 5; dx++) {
          const x = Math.round(ox + dx);
          const y = Math.round(oy + dy);
          if (x < 0 || x >= width || y < 0 || y >= height) continue;
          const idx = (y * width + x) * 4;
          if (isEmoji) {
            // Straight alpha (r=255, g=128, b=40, a=128) -> premultiplied must be (128, 64, 20, 128)!
            pixels[idx] = 255;
            pixels[idx + 1] = 128;
            pixels[idx + 2] = 40;
            pixels[idx + 3] = 128;
          } else {
            pixels[idx] = 255;
            pixels[idx + 1] = 255;
            pixels[idx + 2] = 255;
            pixels[idx + 3] = 210;
          }
        }
      }
    },
    getImageData() {
      return { width, height, data: pixels };
    },
  };
  return {
    width,
    height,
    getContext() {
      return ctx;
    },
    getLastFont: () => lastFont,
  };
}

describe('game/web/os-text.mjs (WebCanvas2D OffscreenCanvas bridge)', () => {
  test('OS_TEXT=false deletes every os-text reference cleanly (0 B when unused)', async () => {
    const worker = await readFile(new URL('../worker.mjs', import.meta.url), 'utf8');
    const stripped = withoutGate(worker, 'OS_TEXT');
    assert(!stripped.includes('os-text.mjs'), 'OS_TEXT=false must remove os-text.mjs import');
    assert(!stripped.includes('OS_TEXT'), 'OS_TEXT=false must leave zero OS_TEXT identifiers');
    const gated = soundGate(worker, false, false, false, false, false, false);
    assert(gated.includes('OS_TEXT = false'));
  });

  test('packs valid EXSL shaped-line and EXOG Alpha8 + premultiplied Rgba8 packets', () => {
    const memory = new WebAssembly.Memory({ initial: 4 });
    const mockCanvas = makeMockCanvas(128, 128);
    const { exact_os_text } = createOsTextImports(() => memory, {
      createCanvas: () => mockCanvas,
    });

    const textBytes = new TextEncoder().encode('A ⚡ B');
    const u8 = new Uint8Array(memory.buffer);
    const textPtr = 64;
    const outPtr = 1024;
    const outCap = 16384;
    u8.set(textBytes, textPtr);

    const written = exact_os_text.shape_line(textPtr, textBytes.length, 20.0, 1, outPtr, outCap);
    assert.equal(written, 24 + 3 * 20, '3 non-space graphemes (A, ⚡, B)');

    const view = new DataView(memory.buffer, outPtr, written);
    assert.equal(String.fromCharCode(...u8.subarray(outPtr, outPtr + 4)), 'EXSL');
    assert(view.getFloat32(4, true) > 10, 'ascent positive');
    assert(view.getFloat32(8, true) >= 0, 'descent non-negative');
    assert(view.getFloat32(16, true) > 0, 'total advance positive');
    assert.equal(view.getUint32(20, true), 3, 'glyph count = 3');

    // Glyph 0 ('A'): FACE_BOLD=1, flags=0.
    const g0Face = view.getUint32(24, true);
    const g0Gid = view.getUint16(28, true);
    const g0Flags = view.getUint16(30, true);
    assert.equal(g0Face, 1);
    assert.equal(g0Flags, 0);

    // Glyph 1 ('⚡'): FACE_COLOR=2, GLYPH_FLAG_COLOR=1.
    const g1Face = view.getUint32(44, true);
    const g1Gid = view.getUint16(48, true);
    const g1Flags = view.getUint16(50, true);
    assert.equal(g1Face, 2);
    assert.equal(g1Flags, 1);

    // Rasterize Alpha8 glyph 'A'.
    const aLen = exact_os_text.rasterize_glyph(g0Face, g0Gid, 20.0, outPtr, outCap);
    assert(aLen > 20, 'alpha EXOG packet written');
    assert.equal(String.fromCharCode(...u8.subarray(outPtr, outPtr + 4)), 'EXOG');
    const aView = new DataView(memory.buffer, outPtr, aLen);
    const aw = aView.getUint32(4, true);
    const ah = aView.getUint32(8, true);
    assert.equal(u8[outPtr + 16], 0, 'Alpha8 format tag = 0');
    assert.equal(aLen, 20 + aw * ah);
    assert(u8.subarray(outPtr + 20, outPtr + aLen).includes(210), 'Alpha8 coverage present');

    // Rasterize premultiplied Rgba8 emoji '⚡'.
    const cLen = exact_os_text.rasterize_glyph(g1Face, g1Gid, 20.0, outPtr, outCap);
    assert(cLen > 20, 'color EXOG packet written');
    assert.equal(String.fromCharCode(...u8.subarray(outPtr, outPtr + 4)), 'EXOG');
    const cView = new DataView(memory.buffer, outPtr, cLen);
    const cw = cView.getUint32(4, true);
    const ch = cView.getUint32(8, true);
    assert.equal(u8[outPtr + 16], 1, 'Rgba8 format tag = 1');
    assert.equal(cLen, 20 + cw * ch * 4);
    let sawPremul = false;
    for (let i = outPtr + 20; i < outPtr + cLen; i += 4) {
      const [r, g, b, a] = [u8[i], u8[i + 1], u8[i + 2], u8[i + 3]];
      assert(r <= a && g <= a && b <= a, `RGBA8 must be premultiplied: (${r},${g},${b},${a})`);
      if (a === 128 && r === 128 && g === 64 && b === 20) sawPremul = true;
    }
    assert(sawPremul, 'straight-alpha canvas pixels must be premultiplied');

    // Buffer too small returns required byte count (> outCap) without writing out of bounds.
    const needed = exact_os_text.rasterize_glyph(g1Face, g1Gid, 20.0, outPtr, 16);
    assert.equal(needed, cLen);
  });

  test('fails closed (returns 0) when OffscreenCanvas is unavailable or inputs are invalid', () => {
    const memory = new WebAssembly.Memory({ initial: 1 });
    const { exact_os_text } = createOsTextImports(() => memory, {
      createCanvas: () => null,
    });
    assert.equal(exact_os_text.shape_line(0, 4, 16.0, 0, 64, 1024), 0);
    assert.equal(exact_os_text.rasterize_glyph(0, 0, 16.0, 64, 1024), 0);

    // Invalid gid or non-finite size also fails closed.
    const working = createOsTextImports(() => memory, {
      createCanvas: () => makeMockCanvas(64, 64),
    }).exact_os_text;
    assert.equal(working.shape_line(0, 4, Number.NaN, 0, 64, 1024), 0);
    assert.equal(working.shape_line(0, 4, -5, 0, 64, 1024), 0);
    assert.equal(working.rasterize_glyph(0, 9999, 16.0, 64, 1024), 0);
  });
});
