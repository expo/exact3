import { describe, expect, test } from 'bun:test';
import {
  FLAG_HAS_NULL_MASK,
  FLAG_STR_OFFS_UTF16,
  SLAB_HEADER_BYTES,
  SLAB_MAGIC,
  TypedSlabView,
  compileSlabLayout,
  compileSlabSchema,
  decodeSlabObjects,
  encodeSlabObjects,
} from './typed-slab.js';

const MESSAGE_DESCRIPTOR = {
  id: 'n',
  channelId: 'n',
  authorName: 's',
  text: 's',
  pinned: 'b',
  editedAt: ['?', 'n'],
  badge: ['?', 's'],
  muted: ['?', 'b'],
  marker: 'u',
};

const SAMPLE_ROWS = [
  {
    id: 1001,
    channelId: 7,
    authorName: 'author_1',
    text: 'Hello café 🚀 日本語!',
    pinned: true,
    editedAt: 1735689645000,
    badge: 'mod ✅',
    muted: false,
    marker: null,
  },
  {
    id: 1002,
    channelId: 7,
    authorName: 'author_2',
    text: 'Plain ASCII reply',
    pinned: false,
    editedAt: null,
    badge: null,
    muted: null,
    marker: null,
  },
  {
    id: 1003,
    channelId: 12,
    authorName: '',
    text: '🚀',
    pinned: true,
    editedAt: 0,
    badge: '',
    muted: true,
    marker: null,
  },
];

// Pinned 272-byte unified IBSL v1 golden wire vectors shared byte-for-byte across
// ibex-seam (native), exact-js-value (Rust/WASM), and host/web-js/typed-slab.js (Web).
const IBSL_UTF8_HEX =
  '4942534c010000000100c0e0000000002a000000000000000200000038000000' +
  '040000004000000070000000e00000002c000000000000001001000000000000' +
  'e9030000000000000a000000000000000000000000000000ea03000000000000' +
  '0b00000000000000030000000000000040000000000000000000000002000000' +
  '020000001b000000006cf78e930100000000000000e058400400000001000000' +
  '000000000000000000000000000000001d000000020000001f0000000b000000' +
  'd6ffffffffffffff000000000000f43f00000000000000002a00000002000000' +
  '6d3148656c6c6f20f09f9a8020636166c3a920e697a5e69cace8aa9e216d3270' +
  '6c61696e2061736369696d3100000000';

const IBSL_UTF16_HEX =
  '4942534c010000000100c0e0000000002a000000000000000200000038000000' +
  '060000004000000070000000e00000002c000000230000001001000000000000' +
  'e9030000000000000a000000000000000000000000000000ea03000000000000' +
  '0b00000000000000030000000000000040000000000000000000000002000000' +
  '0200000012000000006cf78e930100000000000000e058400400000001000000' +
  '000000000000000000000000000000001400000002000000160000000b000000' +
  'd6ffffffffffffff000000000000f43f00000000000000002100000002000000' +
  '6d3148656c6c6f20f09f9a8020636166c3a920e697a5e69cace8aa9e216d3270' +
  '6c61696e2061736369696d3100000000';

describe('Unified TypedSlab (IBSL v1, LLP 1208 D6)', () => {
  test('matches ibex-seam and exact-js-value 272-byte IBSL v1 golden vectors byte-for-byte', () => {
    const schema = compileSlabSchema(0xe0c00001n, [
      { name: 'id', kind: 'str' },
      { name: 'body', kind: 'str' },
      { name: 'timestamp', kind: 'i64' },
      { name: 'score', kind: 'f64' },
      { name: 'reactions', kind: 'u32' },
      { name: 'edited', kind: 'bool' },
      { name: 'replyTo', kind: 'str', nullable: true },
    ]);
    expect(schema.rowStride).toBe(56);
    expect(schema.hasNullMask).toBe(true);

    const expectedRows = [
      {
        id: 'm1',
        body: 'Hello 🚀 café 日本語!',
        timestamp: 1733270400000,
        score: 99.5,
        reactions: 4,
        edited: true,
        replyTo: null,
      },
      {
        id: 'm2',
        body: 'plain ascii',
        timestamp: -42,
        score: 1.25,
        reactions: 0,
        edited: false,
        replyTo: 'm1',
      },
    ];
    const metas = [
      { keyHash: 1001n, rowRev: 10n, flags: 0 },
      { keyHash: 1002n, rowRev: 11n, flags: 3 },
    ];

    // JS encode produces the exact same 272-byte IBSL v1 wire bytes as Rust ibex-seam & exact-js-value.
    const encoded = new Uint8Array(
      encodeSlabObjects(expectedRows, schema, null, 0, 0, { slabId: 42n, metas }),
    );
    expect(encoded.byteLength).toBe(272);
    expect(Buffer.from(encoded).toString('hex')).toBe(IBSL_UTF8_HEX);

    const utf8Buf = Uint8Array.from(Buffer.from(IBSL_UTF8_HEX, 'hex')).buffer;
    const utf16Buf = Uint8Array.from(Buffer.from(IBSL_UTF16_HEX, 'hex')).buffer;
    expect(new DataView(utf8Buf).getUint32(0, true)).toBe(SLAB_MAGIC);

    const view = new TypedSlabView(utf16Buf, schema);
    expect(view.slabId).toBe(42n);
    expect(view.flags & FLAG_STR_OFFS_UTF16).toBe(FLAG_STR_OFFS_UTF16);
    expect(view.rowMeta(0)).toEqual(metas[0]);
    expect(view.rowMeta(1)).toEqual(metas[1]);
    expect(decodeSlabObjects(utf8Buf, schema)).toEqual(expectedRows);
    expect(decodeSlabObjects(utf16Buf, schema)).toEqual(expectedRows);

    // Seeded IBSL fault: bad schemaId & surrogate pair split
    const badSchema = new Uint8Array(utf16Buf).slice();
    badSchema[8] ^= 1;
    expect(() => decodeSlabObjects(badSchema.buffer, schema)).toThrow(TypeError);

    const badSurrogate = new Uint8Array(utf16Buf).slice();
    new DataView(badSurrogate.buffer).setUint32(132, 7, true);
    expect(() => decodeSlabObjects(badSurrogate.buffer, schema)).toThrow(TypeError);
  });

  test('round-trips Contract descriptors, zero-alloc views, and wasm-style linear memory', () => {
    const layout = compileSlabLayout(MESSAGE_DESCRIPTOR);
    expect(layout.rowStride).toBe(72);
    expect(layout.hasNullMask).toBe(true);

    const buf = encodeSlabObjects(SAMPLE_ROWS, layout);
    const dv = new DataView(buf);
    expect(dv.getUint32(0, true)).toBe(SLAB_MAGIC);
    expect(dv.getUint32(24, true)).toBe(3);
    expect(dv.getUint32(28, true)).toBe(72);
    expect(dv.getUint32(32, true)).toBe(FLAG_HAS_NULL_MASK);

    const view = new TypedSlabView(buf, layout);
    expect(view.length).toBe(3);
    expect(view.getNumber(0, 0)).toBe(1001);
    expect(view.getString(0, 3)).toBe('Hello café 🚀 日本語!');
    expect(view.getString(0, 6)).toBe('mod ✅');
    expect(view.getBool(0, 7)).toBe(false);
    expect(view.getNumber(1, 5)).toBeNull();
    expect(view.getString(1, 6)).toBeNull();
    expect(view.getBool(1, 7)).toBeNull();
    expect(view.getString(2, 2)).toBe('');
    expect(view.getString(2, 3)).toBe('🚀');
    expect(decodeSlabObjects(buf, layout)).toEqual(SAMPLE_ROWS);

    // Write directly into an 8-byte-aligned offset inside simulated wasmMemory.buffer
    const wasmMem = new ArrayBuffer(4096);
    const offset = 128;
    const written = encodeSlabObjects(SAMPLE_ROWS, layout, wasmMem, offset, 2048);
    expect(written).toBe(buf.byteLength);
    expect(decodeSlabObjects(wasmMem, layout, offset, written)).toEqual(SAMPLE_ROWS);
  });

  test('handles empty 0-row slabs and 4,096-row batches', () => {
    const layout = compileSlabLayout(MESSAGE_DESCRIPTOR);
    const empty = encodeSlabObjects([], layout);
    expect(empty.byteLength).toBe(SLAB_HEADER_BYTES);
    expect(decodeSlabObjects(empty, layout)).toEqual([]);

    const rows = [];
    for (let i = 0; i < 4096; i++) {
      rows.push({
        id: i,
        channelId: i % 16,
        authorName: `user_${i % 100}`,
        text: i % 7 === 0 ? 'emoji 🚀 café' : 'plain ascii payload',
        pinned: (i & 1) === 0,
        editedAt: i % 3 === 0 ? i + 0.5 : null,
        badge: i % 5 === 0 ? 'vip' : null,
        muted: (i & 2) !== 0,
        marker: null,
      });
    }
    const big = encodeSlabObjects(rows, layout);
    expect(decodeSlabObjects(big, layout)).toEqual(rows);
  });

  test('refuses nested descriptors and all seeded header/payload corruptions', () => {
    expect(() => compileSlabLayout({ tags: ['[', 's'] })).toThrow(TypeError);
    expect(() => compileSlabLayout('n')).toThrow(TypeError);

    const layout = compileSlabLayout(MESSAGE_DESCRIPTOR);
    const badNaN = [{ ...SAMPLE_ROWS[0], id: Number.NaN }];
    expect(() => encodeSlabObjects(badNaN, layout)).toThrow(TypeError);

    const valid = new Uint8Array(encodeSlabObjects(SAMPLE_ROWS, layout));
    const rowsOff = new DataView(valid.buffer).getUint32(40, true);
    const poolOff = new DataView(valid.buffer).getUint32(44, true);

    // Seeded 1: bad magic
    const badMagic = valid.slice();
    badMagic[0] ^= 0xff;
    expect(() => decodeSlabObjects(badMagic.buffer, layout)).toThrow(TypeError);

    // Seeded 2: unknown flags bit
    const badFlags = valid.slice();
    new DataView(badFlags.buffer).setUint32(32, 1 << 15, true);
    expect(() => decodeSlabObjects(badFlags.buffer, layout)).toThrow(TypeError);

    // Seeded 3: schemaId mismatch
    const badHash = valid.slice();
    badHash[8] ^= 1;
    expect(() => decodeSlabObjects(badHash.buffer, layout)).toThrow(TypeError);

    // Seeded 4: truncated buffer
    expect(() => decodeSlabObjects(valid.slice(0, valid.length - 1).buffer, layout)).toThrow(RangeError);
    expect(() => decodeSlabObjects(valid.slice(0, 12).buffer, layout)).toThrow(RangeError);

    // Seeded 5: non-finite number injected into row slot
    const badNum = valid.slice();
    new DataView(badNum.buffer).setFloat64(rowsOff + layout.fields[0].byteOffset, Number.POSITIVE_INFINITY, true);
    expect(() => decodeSlabObjects(badNum.buffer, layout)).toThrow(TypeError);

    // Seeded 6: invalid bool tag (2)
    const badBool = valid.slice();
    new DataView(badBool.buffer).setUint32(rowsOff + layout.fields[4].byteOffset, 2, true);
    expect(() => decodeSlabObjects(badBool.buffer, layout)).toThrow(TypeError);

    // Seeded 7: out-of-bounds string slice
    const badSlice = valid.slice();
    new DataView(badSlice.buffer).setUint32(rowsOff + layout.fields[3].byteOffset + 4, 999999, true);
    expect(() => decodeSlabObjects(badSlice.buffer, layout)).toThrow(RangeError);

    // Seeded 8: invalid UTF-8 byte in string pool
    const badUtf8 = valid.slice();
    badUtf8[poolOff] = 0xff;
    expect(() => decodeSlabObjects(badUtf8.buffer, layout)).toThrow();
  });
});
