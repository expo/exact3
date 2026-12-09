// Zero-dependency ISO/IEC 18004 QR Code encoder (Byte mode, ECC Level L, Versions 1–5, up to 106 bytes)
// rendered directly into a 12-byte packed CellFrame using Unicode half-blocks (` `, `█`, `▀`, `▄`).

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
{
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];
}

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGenerator(degree: number): Uint8Array {
  let poly = new Uint8Array([1]);
  for (let i = 0; i < degree; i++) {
    const next = new Uint8Array(poly.length + 1);
    const root = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], root);
    }
    poly = next;
  }
  return poly;
}

function rsRemainder(data: Uint8Array, ecLen: number): Uint8Array {
  const gen = rsGenerator(ecLen);
  const rem = new Uint8Array(ecLen);
  for (let i = 0; i < data.length; i++) {
    const factor = data[i] ^ rem[0];
    for (let j = 0; j < ecLen - 1; j++) rem[j] = rem[j + 1];
    rem[ecLen - 1] = 0;
    for (let j = 0; j < ecLen; j++) rem[j] ^= gfMul(gen[j + 1], factor);
  }
  return rem;
}

interface VersionSpec {
  ver: number;
  size: number;
  dataBytes: number;
  ecBytes: number;
  align: number[];
}

// ISO/IEC 18004 ECC Level L single-block specs for Versions 1–5 (byte mode capacity = dataBytes - 2).
const VERSIONS: VersionSpec[] = [
  { ver: 1, size: 21, dataBytes: 19, ecBytes: 7, align: [] },
  { ver: 2, size: 25, dataBytes: 34, ecBytes: 10, align: [6, 18] },
  { ver: 3, size: 29, dataBytes: 55, ecBytes: 15, align: [6, 22] },
  { ver: 4, size: 33, dataBytes: 80, ecBytes: 20, align: [6, 26] },
  { ver: 5, size: 37, dataBytes: 108, ecBytes: 26, align: [6, 30] },
];

export interface QrMatrix {
  size: number;
  modules: Uint8Array; // 1 = dark, 0 = light
}

export function encodeQr(text: string): QrMatrix {
  const bytes = new TextEncoder().encode(text);
  const spec =
    VERSIONS.find((v) => bytes.length + 2 <= v.dataBytes) ?? VERSIONS[VERSIONS.length - 1];
  const payload = bytes.slice(0, spec.dataBytes - 2);

  // Pack bitstream: 4-bit mode (0100 = byte), 8-bit length, payload, terminator, pad bytes.
  const bits: number[] = [];
  const pushBits = (val: number, len: number) => {
    for (let i = len - 1; i >= 0; i--) bits.push((val >> i) & 1);
  };
  pushBits(0b0100, 4);
  pushBits(payload.length, 8);
  for (let i = 0; i < payload.length; i++) pushBits(payload[i], 8);
  const capBits = spec.dataBytes * 8;
  for (let i = 0; i < 4 && bits.length < capBits; i++) bits.push(0);
  while (bits.length % 8 !== 0) bits.push(0);

  const data = new Uint8Array(spec.dataBytes);
  for (let i = 0; i < bits.length / 8; i++) {
    let b = 0;
    for (let k = 0; k < 8; k++) b = (b << 1) | bits[i * 8 + k];
    data[i] = b;
  }
  const pads = [0xec, 0x11];
  for (let i = bits.length / 8, p = 0; i < spec.dataBytes; i++, p ^= 1) {
    data[i] = pads[p];
  }

  const ec = rsRemainder(data, spec.ecBytes);
  const codewords = new Uint8Array(spec.dataBytes + spec.ecBytes);
  codewords.set(data, 0);
  codewords.set(ec, spec.dataBytes);

  const n = spec.size;
  const modules = new Uint8Array(n * n);
  const fixed = new Uint8Array(n * n);
  const setFunc = (x: number, y: number, dark: boolean) => {
    if (x >= 0 && y >= 0 && x < n && y < n) {
      modules[y * n + x] = dark ? 1 : 0;
      fixed[y * n + x] = 1;
    }
  };

  // Finder patterns + separators.
  const drawFinder = (cx: number, cy: number) => {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const d = Math.max(Math.abs(dx), Math.abs(dy));
        setFunc(cx + dx, cy + dy, d !== 2 && d !== 4);
      }
    }
  };
  drawFinder(3, 3);
  drawFinder(n - 4, 3);
  drawFinder(3, n - 4);

  // Timing patterns.
  for (let i = 8; i < n - 8; i++) {
    setFunc(i, 6, i % 2 === 0);
    setFunc(6, i, i % 2 === 0);
  }

  // Alignment patterns.
  for (const ay of spec.align) {
    for (const ax of spec.align) {
      if (fixed[ay * n + ax]) continue;
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          const d = Math.max(Math.abs(dx), Math.abs(dy));
          setFunc(ax + dx, ay + dy, d !== 1);
        }
      }
    }
  }

  // Reserve format info cells + dark module.
  for (let i = 0; i < 9; i++) {
    if (i !== 6) {
      setFunc(8, i, false);
      setFunc(i, 8, false);
    }
  }
  for (let i = 0; i < 8; i++) {
    setFunc(n - 1 - i, 8, false);
    setFunc(8, n - 1 - i, false);
  }
  setFunc(8, n - 8, true);

  // Place data bits with mask 0 ((x + y) % 2 === 0).
  let bitIdx = 0;
  const totalBits = codewords.length * 8;
  let upward = true;
  for (let right = n - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let vert = 0; vert < n; vert++) {
      const y = upward ? n - 1 - vert : vert;
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        if (fixed[y * n + x]) continue;
        let bit = 0;
        if (bitIdx < totalBits) {
          bit = (codewords[bitIdx >> 3] >> (7 - (bitIdx & 7))) & 1;
          bitIdx++;
        }
        if ((x + y) % 2 === 0) bit ^= 1;
        modules[y * n + x] = bit;
      }
    }
    upward = !upward;
  }

  // Format information for ECC Level L (01) + Mask 0 (000) => 0x77C4.
  // Bit 14 (MSB) goes at (0, 8) and (8, n-1); Bit 0 (LSB) goes at (8, 0) and (n-1, 8).
  const fmt = 0x77c4;
  for (let i = 0; i <= 5; i++) setFunc(8, i, ((fmt >> i) & 1) !== 0);
  setFunc(8, 7, ((fmt >> 6) & 1) !== 0);
  setFunc(8, 8, ((fmt >> 7) & 1) !== 0);
  setFunc(7, 8, ((fmt >> 8) & 1) !== 0);
  for (let i = 9; i < 15; i++) setFunc(14 - i, 8, ((fmt >> i) & 1) !== 0);
  for (let i = 0; i < 8; i++) setFunc(n - 1 - i, 8, ((fmt >> i) & 1) !== 0);
  for (let i = 8; i < 15; i++) setFunc(8, n - 15 + i, ((fmt >> i) & 1) !== 0);

  return { size: n, modules };
}

/** Render a QrMatrix with 2-module quiet zone into a 12-byte packed CellFrame (` `, `█`, `▀`, `▄`). */
export function renderQrCells(qr: QrMatrix): { cols: number; rows: number; data: Uint8Array } {
  const quiet = 2;
  const full = qr.size + quiet * 2;
  const cols = full;
  const rows = Math.ceil(full / 2);
  const data = new Uint8Array(cols * rows * 12);
  const dv = new DataView(data.buffer);
  const isDark = (x: number, y: number): boolean => {
    const qx = x - quiet;
    const qy = y - quiet;
    if (qx < 0 || qy < 0 || qx >= qr.size || qy >= qr.size) return false;
    return qr.modules[qy * qr.size + qx] === 1;
  };
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) {
      const topDark = isDark(c, r * 2);
      const botDark = isDark(c, r * 2 + 1);
      const off = (r * cols + c) * 12;
      let cp = 0x20; // ' ' (both light)
      let fg = 12;
      let bg = 250;
      if (topDark && botDark) {
        cp = 0x2588; // '█'
        fg = 12;
        bg = 12;
      } else if (topDark) {
        cp = 0x2580; // '▀'
        fg = 12;
        bg = 250;
      } else if (botDark) {
        cp = 0x2584; // '▄'
        fg = 12;
        bg = 250;
      }
      dv.setUint32(off, cp, true);
      data[off + 4] = fg;
      data[off + 5] = fg;
      data[off + 6] = fg;
      data[off + 7] = 0x03; // HAS_FG | HAS_BG
      data[off + 8] = bg;
      data[off + 9] = bg;
      data[off + 10] = bg;
      data[off + 11] = 0;
    }
  }
  return { cols, rows, data };
}
