import {expect, test} from 'bun:test';
import vectors from '../../js/value/tests/it/typed-slab-v1.json';
import {
  compileIbslSchema, compileSlabLayout, compileSlabSchema, decodeIbslObjects, decodeSlabObjects,
  encodeSlabObjects, FLAG_ASCII_ONLY, FLAG_HAS_NULL_MASK, FLAG_STR_OFFS_UTF16, IBSL_FLAG_ASCII_ONLY,
  IBSL_FLAG_HAS_NULL_MASK, IBSL_FLAG_STR_OFFS_UTF16, IBSL_DIR_ENTRY_BYTES, IBSL_HEADER_BYTES,
  IBSL_MAGIC, IBSL_VERSION, IbslSlabView, SLAB_DIR_ENTRY_BYTES, SLAB_HEADER_BYTES, SLAB_MAGIC,
  SLAB_VERSION, TypedSlabView,
} from './typed-slab.js';

const schema = compileIbslSchema(0xe0c00001n, [
  {name: 'id', kind: 'str'},
  {name: 'body', kind: 'str'},
  {name: 'timestamp', kind: 'i64'},
  {name: 'score', kind: 'f64'},
  {name: 'reactions', kind: 'u32'},
  {name: 'edited', kind: 'bool'},
  {name: 'replyTo', kind: 'str', nullable: true},
]);
const rows = [
  {id: 'm1', body: 'Hello 🚀 café 日本語!', timestamp: 1733270400000, score: 99.5, reactions: 4, edited: true, replyTo: null},
  {id: 'm2', body: 'plain ascii', timestamp: -42, score: 1.25, reactions: 0, edited: false, replyTo: 'm1'},
];
const directory = [
  {keyHash: 1001n, rowRev: 10n, flags: 0},
  {keyHash: 1002n, rowRev: 11n, flags: 3},
];
const fromNative = mode => Uint8Array.from(Buffer.from(vectors[mode], 'hex')).buffer;

test('TypedSlab matches the native wire in both string offset modes', () => {
  for (const [mode, utf16Offsets] of [['utf8', false], ['utf16', true]]) {
    const expected = fromNative(mode);
    const options = utf16Offsets ? {slabId: 42n, directory, utf16Offsets} : {slabId: 42n, metas: directory};
    const wire = encodeSlabObjects(rows, schema, null, 0, 0, options);
    expect(wire).toEqual(expected);
    const view = new TypedSlabView(expected, schema);
    expect(view.slabId).toBe(42n);
    expect(view.rowMeta(0)).toEqual(directory[0]);
    expect(view.rowMeta(1)).toEqual(directory[1]);
    expect(view.getField(0, 1)).toBe(rows[0].body);
    expect(view.getField(1, 2)).toBe(-42);
    expect(decodeSlabObjects(expected, schema)).toEqual(rows);
  }
});

test('the Contract writer emits native v1 in Wasm memory and in standalone buffers', () => {
  const layout = compileSlabLayout([['number', 'n'], ['str', ['?', 's']], ['bool', 'b']]);
  expect(layout.schemaId).toBe(0x547c2fb9d0d4b800n);
  expect(encodeSlabObjects([], layout).byteLength).toBe(IBSL_HEADER_BYTES);
  const rows = Array.from({length: 4096}, (_, i) => ({
    number: i / 2, str: i % 2 ? null : '\uFEFF🚀 café', bool: i % 3 === 0,
  }));
  const wasmMemory = new WebAssembly.Memory({initial: 10}).buffer;
  const length = encodeSlabObjects(rows, layout, wasmMemory, 128);
  expect(new DataView(wasmMemory, 128).getUint32(0, true)).toBe(0x4c534249);
  expect(decodeSlabObjects(wasmMemory, layout, 128, length)).toEqual(rows);
  expect(decodeSlabObjects(encodeSlabObjects(rows, layout), layout)).toEqual(rows);
});

test('an explicit zero capacity leaves existing Wasm data untouched', () => {
  const memory = new WebAssembly.Memory({initial: 1});
  const destination = new Uint8Array(memory.buffer).fill(42);
  const before = destination.slice();
  expect(() => encodeSlabObjects([], compileSlabLayout({id: 'n'}), memory.buffer, 128, 0))
    .toThrow(RangeError);
  expect(destination).toEqual(before);
});

test('a default writer reproduces the pinned IBSL schema and zeroed directory', () => {
  const layout = compileSlabLayout({number: 'f64', str: ['?', 'str'], bool: 'bool'});
  const records = [{number: 7.5, str: 'café 🚀', bool: true}, {number: -2, str: null, bool: false}];
  const wire = fromNative('default');
  expect(layout.schemaId).toBe(0x547c2fb9d0d4b800n);
  expect(encodeSlabObjects(records, layout)).toEqual(wire);
  expect(decodeSlabObjects(wire, layout)).toEqual(records);
  expect(new TypedSlabView(wire, layout).rowMeta(1)).toEqual({keyHash: 0n, rowRev: 0n, flags: 0});
});

test('IBSL aliases and typed readers share the unified validation', () => {
  expect(IbslSlabView).toBe(TypedSlabView);
  expect(decodeIbslObjects).toBe(decodeSlabObjects);
  const view = new TypedSlabView(fromNative('utf8'), schema);
  expect(view.getNumber(0, 3)).toBe(99.5);
  expect(view.getNumber(1, 2)).toBe(-42);
  expect(view.getNumber(0, 4)).toBe(4);
  expect(view.getBool(0, 5)).toBe(true);
  expect(view.getString(0, 6)).toBeNull();
  expect(view.getString(1, 6)).toBe('m1');
  for (const column of ['length', 'map', '0', -1, 0.5, schema.fields.length]) {
    expect(() => view.getField(0, column)).toThrow(RangeError);
    expect(() => view.isNull(0, column)).toThrow(RangeError);
    expect(() => view.getString(0, column)).toThrow(RangeError);
  }
  expect(() => view.getNumber(0, 6)).toThrow(TypeError);
  expect(() => view.getBool(0, 4)).toThrow(TypeError);
  expect(() => view.getString(0, 3)).toThrow(TypeError);
});

test('a TypedSlabView exposes its layout and the length of its validated slice', () => {
  const wire = fromNative('utf8');
  const backing = new Uint8Array(wire.byteLength + 32);
  backing.set(new Uint8Array(wire), 8);
  const view = new TypedSlabView(backing.buffer, schema, 8, wire.byteLength);
  expect(view.layout).toBe(schema);
  expect(view.totalBytes).toBe(wire.byteLength);
  expect(view.getString(1, 6)).toBe('m1');
});

test('the compiled layout exposes its optional column count', () => {
  expect(compileSlabLayout({note: ['?', 's']}).optCount).toBe(1);
  expect(compileSlabLayout({id: 'n'}).optCount).toBe(0);
  expect(compileSlabLayout({id: 'n', note: ['?', 's'], flag: ['?', 'b']}).optCount).toBe(2);
});

test('the legacy constant names resolve to canonical IBSL constants', () => {
  expect([SLAB_MAGIC, SLAB_VERSION, SLAB_HEADER_BYTES, SLAB_DIR_ENTRY_BYTES,
    FLAG_ASCII_ONLY, FLAG_STR_OFFS_UTF16, FLAG_HAS_NULL_MASK]).toEqual([
    IBSL_MAGIC, IBSL_VERSION, IBSL_HEADER_BYTES, IBSL_DIR_ENTRY_BYTES,
    IBSL_FLAG_ASCII_ONLY, IBSL_FLAG_STR_OFFS_UTF16, IBSL_FLAG_HAS_NULL_MASK,
  ]);
});

test('pinned compiler and row reader entry points preserve an explicit schema ID', () => {
  const layout = compileSlabLayout({id: 'n', marker: 'unit', note: ['?', 'str'], active: 'bool'}, 42n);
  expect(layout.schemaId).toBe(42n);
  expect(compileSlabSchema(42n, [
    {name: 'id', kind: 'f64'}, {name: 'marker', kind: 'u'},
    {name: 'note', kind: 's', nullable: true}, {name: 'active', kind: 'b'},
  ])).toEqual(layout);
  expect(layout.fields[1].byteOffset).toBe(0);
  const record = {id: 3, marker: null, note: 'kept', active: true};
  const wire = encodeSlabObjects([record], layout);
  expect(new DataView(wire).getBigUint64(8, true)).toBe(42n);
  expect(new TypedSlabView(wire, layout).getRowObject(0)).toEqual(record);
});

test('both schema compilers reject repeated column names even when the types match', () => {
  expect(() => compileIbslSchema(1n, [{name: 'x', kind: 'f64'}, {name: 'x', kind: 'f64'}]))
    .toThrow('duplicate TypedSlab column `x`');
  expect(() => compileSlabLayout([['x', 'n'], ['x', 'n']])).toThrow('duplicate TypedSlab column `x`');
});

test('plain record descriptors compile and round trip in property order', () => {
  expect(compileSlabLayout({id: 'n'}).columns.map(c => c.name)).toEqual(['id']);
  const layout = compileSlabLayout({id: 'n', title: 's'});
  expect(layout).toEqual(compileSlabLayout([['id', 'n'], ['title', 's']]));
  const records = [{id: 7, title: 'Résumé'}];
  expect(decodeSlabObjects(encodeSlabObjects(records, layout), layout)).toEqual(records);
  const withProto = compileSlabLayout([['id', 'n'], ['__proto__', 's'], ['title', 's']]);
  const record = {id: 7, ['__proto__']: 'column data', title: 'Résumé'};
  const [decoded] = decodeSlabObjects(encodeSlabObjects([record], withProto), withProto);
  expect(Object.getPrototypeOf(decoded)).toBeNull();
  expect('constructor' in decoded).toBe(false);
  expect(Object.keys(decoded)).toEqual(['id', '__proto__', 'title']);
  expect(decoded.__proto__).toBe('column data');
});

test('record descriptors expose their computed schema hashes', () => {
  const id = compileSlabLayout({id: 'n'}), title = compileSlabLayout({title: 's'});
  expect(typeof id.schemaHash).toBe('bigint');
  expect(typeof title.schemaHash).toBe('bigint');
  expect(id.schemaHash).toBe(id.schemaId);
  expect(title.schemaHash).toBe(title.schemaId);
  expect(id.schemaHash).not.toBe(title.schemaHash);
});

test('metadata ignores the string pool until a string is read', () => {
  const wire = fromNative('utf16');
  const header = new DataView(wire);
  header.setUint8(header.getUint32(44, true), 255);
  const view = new TypedSlabView(wire, schema);
  expect(view.rowMeta(0)).toEqual(directory[0]);
  expect(view.getBool(0, 5)).toBe(true);
  expect(() => view.getString(1, 6)).toThrow(/UTF-8/i);
});

test('UTF-16 reads decode the pool once at both pool sizes', () => {
  const layout = compileSlabLayout([['note', 's']]);
  const decode = TextDecoder.prototype.decode;
  for (const size of [2, 16]) {
    const records = Array.from({length: size}, () => ({note: '🚀'}));
    const wire = encodeSlabObjects(records, layout, undefined, 0, undefined, {utf16Offsets: true});
    const reads = [];
    TextDecoder.prototype.decode = function (bytes) {
      reads.push(bytes.byteLength);
      return decode.call(this, bytes);
    };
    try {
      const view = new TypedSlabView(wire, layout);
      expect(view.rowMeta(0)).toEqual({keyHash: 0n, rowRev: 0n, flags: 0});
      expect(reads).toEqual([]);
      for (let i = 0; i < size; i++) expect(view.getString(i, 0)).toBe(records[i].note);
      expect(reads).toEqual([4 * size]);
    } finally { TextDecoder.prototype.decode = decode; }
  }
});

test('whole-slab decoding validates an unused string pool', () => {
  const layout = compileSlabLayout([['note', ['?', 's']]]);
  const wire = encodeSlabObjects([{note: null}], layout, undefined, 0, undefined, {utf16Offsets: true});
  new DataView(wire).setUint32(52, 1, true);
  expect(new TypedSlabView(wire, layout).rowObject(0)).toEqual({note: null});
  expect(() => decodeSlabObjects(wire, layout)).toThrow('pool length');
});

test('schema layout snapshots each field descriptor once', () => {
  let names = 0, kinds = 0, reads = 0;
  const layout = compileIbslSchema(9n, [{
    get name() { return ++names === 1 ? 'note' : 'different'; },
    get kind() { return ++kinds === 1 ? 'str' : 'bool'; },
    get nullable() { return ++reads === 1; },
  }]);
  expect([names, kinds, reads]).toEqual([1, 1, 1]);
  expect(layout.hasNullMask).toBe(true);
  expect(layout.nullableMask).toBe(1n);
  expect(layout.fields[0]).toMatchObject({name: 'note', nullable: true, byteOffset: 8});
  const records = [{note: null}, {note: 'kept'}];
  expect(decodeSlabObjects(encodeSlabObjects(records, layout), layout)).toEqual(records);
});

test('both byte and code-unit offsets refuse bad boundaries even for empty strings', () => {
  for (const [mode, inside] of [['utf8', 9], ['utf16', 9]]) {
    const wire = fromNative(mode);
    const view = new DataView(wire);
    view.setUint32(128, inside, true);
    view.setUint32(132, 0, true);
    expect(() => decodeSlabObjects(wire, schema)).toThrow('splits');
  }
});

test('the reader refuses each corrupted header and payload at its own check', () => {
  const mutations = [
    [0, 0, 'magic'], [4, 2, 'version'], [8, 0, 'schemaId'],
    [28, 57, 'stride'], [32, 128, 'flags'], [36, 65, 'section bounds'], [36, 0, 'section bounds'],
    [40, 104, 'section bounds'], [44, 216, 'section bounds'], [48, 250, 'section bounds'],
    [52, 45, 'pool length'], [56, 8, 'length'], [112, 65, 'null mask'], [132, 7, 'surrogate pair'],
    [143, 0x7f, 'safe integer'], [151, 0x7f, 'non-finite'], [156, 2, 'bool tag'],
    [224, 255, 'UTF-8'],
  ];
  for (const [byte, value, reason] of mutations) {
    const buffer = fromNative('utf16');
    new Uint8Array(buffer)[byte] = value;
    if (reason === 'non-finite') new DataView(buffer).setFloat64(144, Infinity, true);
    expect(() => decodeSlabObjects(buffer, schema)).toThrow(new RegExp(reason, 'i'));
  }
  expect(() => new TypedSlabView(fromNative('utf8'), schema, 0, 63)).toThrow('truncated');
});

test('the writer refuses malformed scalars before modifying its destination', () => {
  const destination = new Uint8Array(512).fill(42);
  for (const change of [{timestamp: 2 ** 53}, {timestamp: -(2 ** 53)}, {timestamp: 1.5},
    {score: NaN}, {edited: 1}, {reactions: 2 ** 32}, {body: '\ud800'}]) {
    expect(() => encodeSlabObjects([{...rows[0], ...change}], schema, destination.buffer)).toThrow(TypeError);
    expect(destination.every(byte => byte === 42)).toBe(true);
  }
  expect(() => compileSlabLayout([['tags', ['[', 's']]])).toThrow('scalar');
});

test('a default slab transfers with sender detachment and zeroed metadata', () => {
  const wire = encodeSlabObjects(rows, schema);
  const received = structuredClone(wire, {transfer: [wire]});
  expect(wire.byteLength).toBe(0);
  expect(new TypedSlabView(received, schema).rowMeta(0)).toEqual({keyHash: 0n, rowRev: 0n, flags: 0});
  expect(decodeSlabObjects(received, schema)).toEqual(rows);
});

test('ordered numeric names and Unit use the declared schema without storing Unit cells', () => {
  const layout = compileSlabLayout([['10', 'n'], ['marker', 'u'], ['2', 'b']]);
  expect(layout.fields.map(field => field.name)).toEqual(['10', 'marker', '2']);
  expect(layout.schemaId).toBe(0xa630d3ae771eeb43n);
  const withoutUnit = compileSlabLayout([['10', 'n'], ['2', 'b']]);
  expect(withoutUnit.fields.map(field => field.name)).toEqual(['10', '2']);
  expect(compileSlabLayout({'10': 'n', '2': 'b'}).fields.map(field => field.name)).toEqual(['2', '10']);
  expect(() => compileSlabLayout(['ns'])).toThrow('pairs');
  expect(layout.rowStride).toBe(withoutUnit.rowStride);
  expect(layout.fields[2].byteOffset).toBe(withoutUnit.fields[1].byteOffset);
  expect(layout.schemaId).not.toBe(withoutUnit.schemaId);
  const records = [{'10': 3.5, '2': true, marker: null}];
  expect(decodeSlabObjects(encodeSlabObjects(records, layout), layout)).toEqual(records);
  expect(() => encodeSlabObjects([{...records[0], marker: false}], layout)).toThrow('marker');
});

test('explicit nullable Unit writes null as the Unit value and only an absent value as None', () => {
  const layout = compileIbslSchema(1n, [{name: 'marker', kind: 'unit', nullable: true}]);
  expect(layout).toEqual(compileSlabLayout({marker: ['?', 'u']}, 1n));
  expect(layout.rowStride).toBe(8);
  // Rust writes None then Some(Unit) as these bytes.
  const native = fromNative('nullableUnit');
  for (const records of [[{marker: undefined}, {marker: null}], [{}, {marker: null}]]) {
    const wire = encodeSlabObjects(records, layout);
    expect(wire).toEqual(native);
    const view = new TypedSlabView(wire, layout);
    expect([view.isNull(0, 0), view.isNull(1, 0)]).toEqual([true, false]);
    const decoded = decodeSlabObjects(wire, layout);
    expect(decoded.map(row => [Object.hasOwn(row, 'marker'), row.marker])).toEqual([[true, undefined], [true, null]]);
    // Decoding then encoding keeps every byte, the null bit included.
    expect(new Uint8Array(encodeSlabObjects(decoded, layout))).toEqual(new Uint8Array(native));
  }
  const present = new TypedSlabView(encodeSlabObjects([{marker: null}], layout), layout);
  expect(new DataView(present.buffer).getBigUint64(present.rowsOffset, true)).toBe(0n);
  expect(() => encodeSlabObjects([{marker: false}], layout)).toThrow('marker');
});

test('a slab whose aligned sections end in an unpadded tail opens', () => {
  const layout = compileSlabLayout([['text', 's']], 1n);
  const padded = new Uint8Array(encodeSlabObjects([{text: 'a'}], layout));
  const header = new DataView(padded.buffer);
  expect([padded.length, 36, 40, 44, 48].map((at, index) => index ? header.getUint32(at, true) : at))
    .toEqual([104, 64, 88, 96, 1]);
  const wire = padded.slice(0, 97);
  new DataView(wire.buffer).setBigUint64(56, 97n, true);
  expect(decodeSlabObjects(wire.buffer, layout)).toEqual([{text: 'a'}]);
  const backing = new Uint8Array(112);
  backing.set(wire, 8);
  expect(new TypedSlabView(backing.buffer, layout, 8, 97).getString(0, 0)).toBe('a');
  const moved = wire.slice();
  new DataView(moved.buffer).setUint32(44, 97, true);
  new DataView(moved.buffer).setUint32(48, 0, true);
  expect(() => decodeSlabObjects(moved.buffer, layout)).toThrow('section bounds');
  new DataView(wire.buffer).setBigUint64(56, 98n, true);
  expect(() => decodeSlabObjects(wire.buffer, layout)).toThrow('length mismatch');
});

test('a cloned layout from the pinned compiler, which records no nullable mask, reads optional cells', () => {
  const {schemaId, fields, hasNullMask, rowStride, hasProtoField} = compileSlabLayout({note: ['?', 's']});
  const pinned = structuredClone({schemaId, fields, hasNullMask, rowStride, hasProtoField});
  expect(pinned.nullableMask).toBeUndefined();
  const records = [{note: 'kept'}, {note: null}];
  const wire = encodeSlabObjects(records, pinned);
  const view = new TypedSlabView(wire, pinned);
  expect([view.isNull(0, 0), view.isNull(1, 0)]).toEqual([false, true]);
  expect(decodeSlabObjects(wire, pinned)).toEqual(records);
  expect(pinned.nullableMask).toBeUndefined();
  const marked = new Uint8Array(wire);
  marked[new TypedSlabView(wire, pinned).rowsOffset] = 2;
  expect(() => decodeSlabObjects(marked.buffer, pinned)).toThrow('null mask');
});

test('the writer snapshots dense rows before sizing and leaves a destination alone on refusal', () => {
  const layout = compileSlabLayout([['number', 'n']]);
  const appended = [{get number() { appended.push({number: 7}); return 4; }}];
  expect(decodeSlabObjects(encodeSlabObjects(appended, layout), layout)).toEqual([{number: 4}]);

  const shrunk = [{get number() { shrunk.length = 1; return 4; }}, {number: 7}];
  expect(decodeSlabObjects(encodeSlabObjects(shrunk, layout), layout)).toEqual([{number: 4}, {number: 7}]);

  const destination = new Uint8Array(512).fill(42);
  const missing = [{number: 4}, , {number: 7}];
  expect(() => encodeSlabObjects(missing, layout, destination.buffer)).toThrow('row 1');
  expect(destination.every(byte => byte === 42)).toBe(true);
});
