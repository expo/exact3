// Unified Contract-derived packed binary slab (`TypedSlab` / `IBSL` v1) shared
// across native `ibex-seam`, Rust WebAssembly (`exact-js-value`), and Web JS
// (`wasmMemory.buffer` and Transferable `ArrayBuffer` worker boundaries) (LLP 1208 D6).
//
// Layout (little-endian, 8-byte aligned):
// - 64-byte header: magic ("IBSL"), version (1), schemaId (u64), slabId (u64),
//   rowCount (u32), rowStride (u32), flags (u32), dirOffset (u32), rowsOffset (u32),
//   poolOffset (u32), poolLen (u32), poolUtf16Len (u32), totalBytes (u64).
// - Row directory (rowCount * 24 bytes): (keyHash: u64, rowRev: u64, flags: u32, reserved: u32).
// - Fixed-stride 8-byte-aligned rows: optional 8-byte u64 null bitmap at offset 0
//   (bit i == 1 => field i is null), then fields in declared order with natural alignment
//   (f64/i64: align 8 size 8; u32/bool: align 4 size 4; str: align 4 size 8 (off, len);
//   unit: align 1 size 0), padded to a positive multiple of 8.
// - Contiguous UTF-8 string pool: Rust -> Web sets FLAG_STR_OFFS_UTF16 so JS runs
//   one batched `TextDecoder.decode(pool)` per slab and slices each string in O(1);
//   Web -> Rust emits UTF-8 byte offsets using an ASCII `charCodeAt` fast-path.

export const SLAB_MAGIC = 0x4c534249; // "IBSL" little-endian
export const SLAB_VERSION = 1;
export const SLAB_HEADER_BYTES = 64;
export const SLAB_DIR_ENTRY_BYTES = 24;
export const FLAG_ASCII_ONLY = 1 << 0;
export const FLAG_STR_OFFS_UTF16 = 1 << 1;
export const FLAG_HAS_NULL_MASK = 1 << 2;

const KIND_F64 = 1;
const KIND_I64 = 2;
const KIND_U32 = 3;
const KIND_BOOL = 4;
const KIND_STR = 5;
const KIND_UNIT = 6;

const JS_MAX_SAFE_INT = 9007199254740991;
const JS_MAX_SAFE_INT_BIG = 9007199254740991n;
const JS_MIN_SAFE_INT_BIG = -9007199254740991n;
const FNV_OFFSET_64 = 0xcbf29ce484222325n;
const FNV_PRIME_64 = 0x00000100000001b3n;
const U64_MASK = 0xffffffffffffffffn;

const fatalDecoder = new TextDecoder('utf-8', { fatal: true });
const textEncoder = new TextEncoder();

function isSharedBuffer(buffer) {
  return typeof SharedArrayBuffer !== 'undefined' && buffer instanceof SharedArrayBuffer;
}

function fieldMetaForKind(kind) {
  switch (kind) {
    case KIND_F64:
    case KIND_I64:
      return { align: 8, size: 8 };
    case KIND_U32:
    case KIND_BOOL:
      return { align: 4, size: 4 };
    case KIND_STR:
      return { align: 4, size: 8 };
    case KIND_UNIT:
      return { align: 1, size: 0 };
    default:
      throw new TypeError(`unsupported TypedSlab column kind ${kind}`);
  }
}

function parseDescriptorField(descriptor, fieldName) {
  if (descriptor === 'n' || descriptor === 'f64') return { kind: KIND_F64, nullable: false };
  if (descriptor === 'i64') return { kind: KIND_I64, nullable: false };
  if (descriptor === 'u32') return { kind: KIND_U32, nullable: false };
  if (descriptor === 'b' || descriptor === 'bool') return { kind: KIND_BOOL, nullable: false };
  if (descriptor === 's' || descriptor === 'str') return { kind: KIND_STR, nullable: false };
  if (descriptor === 'u' || descriptor === 'unit') return { kind: KIND_UNIT, nullable: false };
  if (Array.isArray(descriptor) && descriptor[0] === '?') {
    const inner = descriptor[1];
    if (inner === 'n' || inner === 'f64') return { kind: KIND_F64, nullable: true };
    if (inner === 'i64') return { kind: KIND_I64, nullable: true };
    if (inner === 'u32') return { kind: KIND_U32, nullable: true };
    if (inner === 'b' || inner === 'bool') return { kind: KIND_BOOL, nullable: true };
    if (inner === 's' || inner === 'str') return { kind: KIND_STR, nullable: true };
    throw new TypeError(`field \`${fieldName}\` uses nested option type not supported in flat TypedSlab`);
  }
  throw new TypeError(`field \`${fieldName}\` uses nested type not supported in flat TypedSlab`);
}

function fnvMixBytes64(h, bytes) {
  for (let i = 0; i < bytes.length; i++) {
    h = ((h ^ BigInt(bytes[i])) * FNV_PRIME_64) & U64_MASK;
  }
  return h;
}

function fnvMixU32_64(h, val) {
  const buf = [val & 0xff, (val >>> 8) & 0xff, (val >>> 16) & 0xff, (val >>> 24) & 0xff];
  return fnvMixBytes64(h, buf);
}

function computeSchemaId(fields) {
  let h = FNV_OFFSET_64;
  h = fnvMixU32_64(h, fields.length);
  for (let i = 0; i < fields.length; i++) {
    const f = fields[i];
    h = fnvMixBytes64(h, [f.kind, f.nullable ? 1 : 0]);
    const nameBytes = textEncoder.encode(f.name);
    h = fnvMixU32_64(h, nameBytes.length);
    h = fnvMixBytes64(h, nameBytes);
  }
  return h;
}

function buildLayout(fieldSpecs, explicitSchemaId) {
  if (fieldSpecs.length > 64) {
    throw new TypeError('TypedSlab schema exceeds 64-field limit');
  }
  const hasNullMask = fieldSpecs.some((f) => f.nullable);
  let cursor = hasNullMask ? 8 : 0;
  let hasProtoField = false;
  const fields = new Array(fieldSpecs.length);

  for (let i = 0; i < fieldSpecs.length; i++) {
    const spec = fieldSpecs[i];
    if (spec.name === '__proto__') hasProtoField = true;
    const meta = fieldMetaForKind(spec.kind);
    cursor = (cursor + (meta.align - 1)) & ~(meta.align - 1);
    const byteOffset = spec.kind === KIND_UNIT ? 0 : cursor;
    fields[i] = Object.freeze({
      name: spec.name,
      kind: spec.kind,
      nullable: spec.nullable,
      byteOffset,
    });
    cursor += meta.size;
  }
  const rowStride = Math.max(8, (cursor + 7) & ~7);
  const schemaId =
    explicitSchemaId !== undefined && explicitSchemaId !== null
      ? typeof explicitSchemaId === 'bigint'
        ? explicitSchemaId
        : BigInt(explicitSchemaId)
      : computeSchemaId(fields);

  return Object.freeze({
    schemaId,
    fields: Object.freeze(fields),
    hasNullMask,
    rowStride,
    hasProtoField,
  });
}

/**
 * Compile a flat JS type descriptor (`{ field: 'n'|'b'|'s'|'u'|['?','n'|'b'|'s'] }`)
 * into the canonical `IBSL` v1 layout matching `exact_js_value::slab::SlabLayout`.
 */
export function compileSlabLayout(descriptor, explicitSchemaId = null) {
  if (!descriptor || typeof descriptor !== 'object' || Array.isArray(descriptor)) {
    throw new TypeError('TypedSlab requires a flat record descriptor');
  }
  const keys = Object.keys(descriptor);
  const specs = new Array(keys.length);
  for (let i = 0; i < keys.length; i++) {
    const name = keys[i];
    const parsed = parseDescriptorField(descriptor[name], name);
    specs[i] = { name, kind: parsed.kind, nullable: parsed.nullable };
  }
  return buildLayout(specs, explicitSchemaId);
}

/**
 * Compile an explicit `IBSL` v1 field array matching `ibex_seam::TypedSlabSchema::new`.
 * `fields` is an array of `{ name, kind: 'f64'|'i64'|'u32'|'bool'|'str'|'unit', nullable?: boolean }`.
 */
export function compileSlabSchema(schemaId, fields) {
  if (!Array.isArray(fields) || fields.length > 64) {
    throw new TypeError('TypedSlab schema requires an array of at most 64 fields');
  }
  const specs = new Array(fields.length);
  for (let i = 0; i < fields.length; i++) {
    const f = fields[i];
    if (!f || typeof f.name !== 'string') {
      throw new TypeError(`TypedSlab field ${i} missing string name`);
    }
    const parsed = parseDescriptorField(f.kind, f.name);
    specs[i] = { name: f.name, kind: parsed.kind, nullable: Boolean(f.nullable) };
  }
  return buildLayout(specs, schemaId);
}

function validateHeader(buffer, byteOffset, byteLength, layout) {
  if ((byteOffset & 7) !== 0) {
    throw new RangeError('TypedSlab byteOffset must be 8-byte aligned');
  }
  if (byteLength < SLAB_HEADER_BYTES || byteOffset < 0 || byteOffset + byteLength > buffer.byteLength) {
    throw new RangeError('truncated TypedSlab header');
  }
  const dv = new DataView(buffer, byteOffset, SLAB_HEADER_BYTES);
  const magic = dv.getUint32(0, true);
  if (magic !== SLAB_MAGIC) {
    throw new TypeError(`invalid TypedSlab magic 0x${magic.toString(16)}`);
  }
  const version = dv.getUint32(4, true);
  if (version !== SLAB_VERSION) {
    throw new TypeError(`unsupported TypedSlab version ${version}`);
  }
  const schemaId = dv.getBigUint64(8, true);
  if (schemaId !== layout.schemaId) {
    throw new TypeError(`TypedSlab schemaId mismatch: got ${schemaId}, expected ${layout.schemaId}`);
  }
  const slabId = dv.getBigUint64(16, true);
  const rowCount = dv.getUint32(24, true);
  const rowStride = dv.getUint32(28, true);
  const flags = dv.getUint32(32, true);
  const dirOffset = dv.getUint32(36, true);
  const rowsOffset = dv.getUint32(40, true);
  const poolOffset = dv.getUint32(44, true);
  const poolLen = dv.getUint32(48, true);
  const poolUtf16Len = dv.getUint32(52, true);
  const totalBytesBig = dv.getBigUint64(56, true);

  if ((flags & ~(FLAG_ASCII_ONLY | FLAG_STR_OFFS_UTF16 | FLAG_HAS_NULL_MASK)) !== 0) {
    throw new TypeError(`unsupported TypedSlab flags 0x${flags.toString(16)}`);
  }
  const hasNullFlag = (flags & FLAG_HAS_NULL_MASK) !== 0;
  if (hasNullFlag !== layout.hasNullMask) {
    throw new TypeError('TypedSlab null-mask flag does not match layout');
  }
  if (rowStride !== layout.rowStride || (rowStride & 7) !== 0) {
    throw new TypeError(`TypedSlab row stride mismatch: got ${rowStride}, expected ${layout.rowStride}`);
  }
  const totalBytes = Number(totalBytesBig);
  if (totalBytes !== byteLength) {
    throw new RangeError(`TypedSlab length mismatch: header declares ${totalBytes}, buffer has ${byteLength}`);
  }
  const dirEnd = dirOffset + rowCount * SLAB_DIR_ENTRY_BYTES;
  const rowsEnd = rowsOffset + rowCount * rowStride;
  const poolEnd = poolOffset + poolLen;
  if (
    dirOffset < SLAB_HEADER_BYTES ||
    (dirOffset & 7) !== 0 ||
    (rowsOffset & 7) !== 0 ||
    (poolOffset & 7) !== 0 ||
    dirEnd > rowsOffset ||
    rowsEnd > poolOffset ||
    poolEnd > totalBytes
  ) {
    throw new RangeError('TypedSlab section bounds invalid or overlapping');
  }

  return {
    slabId,
    rowCount,
    rowStride,
    flags,
    asciiOnly: (flags & FLAG_ASCII_ONLY) !== 0,
    utf16Offsets: (flags & FLAG_STR_OFFS_UTF16) !== 0,
    dirOffset,
    rowsOffset,
    poolOffset,
    poolLen,
    poolUtf16Len,
    totalBytes,
  };
}

/**
 * Zero-materialization view over a canonical `IBSL` v1 `TypedSlab` buffer.
 */
export class TypedSlabView {
  constructor(buffer, layout, byteOffset = 0, byteLength = buffer.byteLength - byteOffset) {
    const meta = validateHeader(buffer, byteOffset, byteLength, layout);
    this.buffer = buffer;
    this.layout = layout;
    this.byteOffset = byteOffset;
    this.slabId = meta.slabId;
    this.rowCount = meta.rowCount;
    this.rowStride = meta.rowStride;
    this.flags = meta.flags;
    this.asciiOnly = meta.asciiOnly;
    this.utf16Offsets = meta.utf16Offsets;
    this.dirOffset = meta.dirOffset;
    this.rowsOffset = meta.rowsOffset;
    this.poolOffset = meta.poolOffset;
    this.poolLen = meta.poolLen;
    this.poolUtf16Len = meta.poolUtf16Len;
    this._dv = new DataView(buffer, byteOffset, meta.totalBytes);
    this._poolBytes = null;
    this._decodedPool = null;
  }

  get length() {
    return this.rowCount;
  }

  _checkRow(row) {
    if (row < 0 || row >= this.rowCount) {
      throw new RangeError(`row index ${row} out of bounds (len ${this.rowCount})`);
    }
  }

  _ensurePool() {
    if (this._decodedPool === null) {
      const poolView = new Uint8Array(this.buffer, this.byteOffset + this.poolOffset, this.poolLen);
      const src = isSharedBuffer(this.buffer) ? poolView.slice() : poolView;
      if (this.asciiOnly) {
        for (let i = 0; i < src.length; i++) {
          if (src[i] >= 0x80) {
            throw new TypeError('TypedSlab ASCII_ONLY pool contains non-ASCII byte');
          }
        }
      }
      const decoded = fatalDecoder.decode(src);
      if (this.utf16Offsets && decoded.length !== this.poolUtf16Len) {
        throw new RangeError('TypedSlab UTF-16 pool length does not match header');
      }
      this._poolBytes = src;
      this._decodedPool = decoded;
    }
  }

  rowMeta(row) {
    this._checkRow(row);
    const off = this.dirOffset + row * SLAB_DIR_ENTRY_BYTES;
    return {
      keyHash: this._dv.getBigUint64(off, true),
      rowRev: this._dv.getBigUint64(off + 8, true),
      flags: this._dv.getUint32(off + 16, true),
    };
  }

  isNull(row, fieldIdx) {
    this._checkRow(row);
    const f = this.layout.fields[fieldIdx];
    if (!f.nullable) return false;
    const rowBase = this.rowsOffset + row * this.rowStride;
    const mask = this._dv.getBigUint64(rowBase, true);
    return ((mask >> BigInt(fieldIdx)) & 1n) !== 0n;
  }

  getNumber(row, fieldIdx) {
    const f = this.layout.fields[fieldIdx];
    if (this.isNull(row, fieldIdx)) return null;
    const off = this.rowsOffset + row * this.rowStride + f.byteOffset;
    if (f.kind === KIND_F64) {
      const n = this._dv.getFloat64(off, true);
      if (!Number.isFinite(n)) {
        throw new TypeError(`row ${row} field \`${f.name}\`: non-finite number`);
      }
      return n;
    }
    if (f.kind === KIND_I64) {
      const v = this._dv.getBigInt64(off, true);
      if (v < JS_MIN_SAFE_INT_BIG || v > JS_MAX_SAFE_INT_BIG) {
        throw new RangeError(`row ${row} field \`${f.name}\`: i64 outside JS safe integer range`);
      }
      return Number(v);
    }
    if (f.kind === KIND_U32) {
      return this._dv.getUint32(off, true);
    }
    throw new TypeError(`field \`${f.name}\` is not numeric`);
  }

  getBool(row, fieldIdx) {
    const f = this.layout.fields[fieldIdx];
    if (f.kind !== KIND_BOOL) throw new TypeError(`field \`${f.name}\` is not bool`);
    if (this.isNull(row, fieldIdx)) return null;
    const off = this.rowsOffset + row * this.rowStride + f.byteOffset;
    const raw = this._dv.getUint32(off, true);
    if (raw === 0) return false;
    if (raw === 1) return true;
    throw new TypeError(`row ${row} field \`${f.name}\`: invalid bool tag ${raw}`);
  }

  getString(row, fieldIdx) {
    const f = this.layout.fields[fieldIdx];
    if (f.kind !== KIND_STR) throw new TypeError(`field \`${f.name}\` is not string`);
    if (this.isNull(row, fieldIdx)) return null;
    this._ensurePool();
    const off = this.rowsOffset + row * this.rowStride + f.byteOffset;
    const sOff = this._dv.getUint32(off, true);
    const sLen = this._dv.getUint32(off + 4, true);
    if (this.utf16Offsets) {
      const end = sOff + sLen;
      if (end > this._decodedPool.length) {
        throw new RangeError(`row ${row} field \`${f.name}\`: UTF-16 string slice out of bounds`);
      }
      if (sLen > 0) {
        const first = this._decodedPool.charCodeAt(sOff);
        const last = this._decodedPool.charCodeAt(end - 1);
        if ((first >= 0xdc00 && first <= 0xdfff) || (last >= 0xd800 && last <= 0xdbff)) {
          throw new TypeError(`row ${row} field \`${f.name}\`: UTF-16 slice splits surrogate pair`);
        }
      }
      return this._decodedPool.slice(sOff, end);
    }
    const end = sOff + sLen;
    if (end > this._poolBytes.length) {
      throw new RangeError(`row ${row} field \`${f.name}\`: UTF-8 string slice out of bounds`);
    }
    return fatalDecoder.decode(this._poolBytes.subarray(sOff, end));
  }

  getRowObject(row) {
    this._checkRow(row);
    const fields = this.layout.fields;
    const obj = this.layout.hasProtoField ? Object.create(null) : {};
    for (let i = 0; i < fields.length; i++) {
      const f = fields[i];
      let val;
      if (f.kind === KIND_F64 || f.kind === KIND_I64 || f.kind === KIND_U32) {
        val = this.getNumber(row, i);
      } else if (f.kind === KIND_BOOL) {
        val = this.getBool(row, i);
      } else if (f.kind === KIND_STR) {
        val = this.getString(row, i);
      } else {
        val = null;
      }
      obj[f.name] = val;
    }
    return obj;
  }
}

/**
 * Materialize every row of a canonical `IBSL` v1 `TypedSlab` into plain JS objects.
 */
export function decodeSlabObjects(buffer, layout, byteOffset = 0, byteLength = buffer.byteLength - byteOffset) {
  const view = new TypedSlabView(buffer, layout, byteOffset, byteLength);
  const out = new Array(view.rowCount);
  for (let i = 0; i < view.rowCount; i++) {
    out[i] = view.getRowObject(i);
  }
  return out;
}

/**
 * Encode an array of plain JS objects into a canonical `IBSL` v1 `TypedSlab` (`UTF-8` offsets).
 * When `destBuffer` is omitted, allocates and returns a tightly sized Transferable `ArrayBuffer`.
 * When `destBuffer` is provided (e.g. `wasmMemory.buffer`), writes at 8-byte-aligned `byteOffset`
 * and returns `totalBytes`.
 */
export function encodeSlabObjects(
  rows,
  layout,
  destBuffer = null,
  byteOffset = 0,
  maxBytes = destBuffer ? destBuffer.byteLength - byteOffset : 0,
  options = null,
) {
  const fields = layout.fields;
  const rowCount = rows.length;
  const rowStride = layout.rowStride;
  const dirOffset = SLAB_HEADER_BYTES;
  const rowsOffset = dirOffset + rowCount * SLAB_DIR_ENTRY_BYTES;
  const poolOffset = rowsOffset + rowCount * rowStride;
  const slabId = options && options.slabId !== undefined ? BigInt(options.slabId) : 0n;
  const metas = options && options.metas ? options.metas : null;

  if (metas && metas.length !== rowCount) {
    throw new RangeError(`metas length ${metas.length} does not match row count ${rowCount}`);
  }

  let estPoolBytes = 0;
  for (let i = 0; i < rowCount; i++) {
    const r = rows[i];
    if (!r || typeof r !== 'object') {
      throw new TypeError(`row ${i} is not an object`);
    }
    for (let c = 0; c < fields.length; c++) {
      const f = fields[c];
      if (f.kind === KIND_STR) {
        const v = r[f.name];
        if (v === null || v === undefined) {
          if (!f.nullable) throw new TypeError(`row ${i} field \`${f.name}\`: expected string`);
        } else if (typeof v === 'string') {
          estPoolBytes += v.length * 3;
        } else {
          throw new TypeError(`row ${i} field \`${f.name}\`: expected string`);
        }
      }
    }
  }

  const allocate = destBuffer === null;
  const isSab = !allocate && isSharedBuffer(destBuffer);
  let workBuf;
  let workOff;
  let workCap;
  if (allocate) {
    workCap = ((poolOffset + estPoolBytes + 7) & ~7) || SLAB_HEADER_BYTES;
    workBuf = new ArrayBuffer(workCap);
    workOff = 0;
  } else {
    if ((byteOffset & 7) !== 0) {
      throw new RangeError('TypedSlab destination byteOffset must be 8-byte aligned');
    }
    if (byteOffset < 0 || maxBytes < poolOffset || byteOffset + maxBytes > destBuffer.byteLength) {
      throw new RangeError('TypedSlab destination buffer too small');
    }
    if (isSab) {
      workCap = maxBytes;
      workBuf = new ArrayBuffer(workCap);
      workOff = 0;
    } else {
      workCap = maxBytes;
      workBuf = destBuffer;
      workOff = byteOffset;
    }
  }

  const u8 = new Uint8Array(workBuf, workOff, workCap);
  u8.fill(0, 0, poolOffset);
  const dv = new DataView(workBuf, workOff, workCap);

  if (metas) {
    for (let i = 0; i < rowCount; i++) {
      const m = metas[i];
      const off = dirOffset + i * SLAB_DIR_ENTRY_BYTES;
      dv.setBigUint64(off, BigInt(m.keyHash ?? 0), true);
      dv.setBigUint64(off + 8, BigInt(m.rowRev ?? 0), true);
      dv.setUint32(off + 16, m.flags ?? 0, true);
    }
  }

  let poolCursor = 0;
  let asciiOnly = true;

  for (let i = 0; i < rowCount; i++) {
    const r = rows[i];
    const rowBase = rowsOffset + i * rowStride;
    let nullMask = 0n;

    for (let c = 0; c < fields.length; c++) {
      const f = fields[c];
      const v = r[f.name];
      if (f.kind === KIND_UNIT) {
        if (v !== null && v !== undefined) {
          throw new TypeError(`row ${i} field \`${f.name}\`: expected null/undefined for unit`);
        }
        continue;
      }
      if (v === null || v === undefined) {
        if (!f.nullable) {
          throw new TypeError(`row ${i} field \`${f.name}\`: missing required field`);
        }
        nullMask |= 1n << BigInt(c);
        continue;
      }

      const cellOff = rowBase + f.byteOffset;
      if (f.kind === KIND_F64) {
        if (typeof v !== 'number' || !Number.isFinite(v)) {
          throw new TypeError(`row ${i} field \`${f.name}\`: expected finite number`);
        }
        dv.setFloat64(cellOff, v, true);
      } else if (f.kind === KIND_I64) {
        if (typeof v !== 'number' || !Number.isInteger(v) || Math.abs(v) > JS_MAX_SAFE_INT) {
          throw new TypeError(`row ${i} field \`${f.name}\`: expected safe integer`);
        }
        dv.setBigInt64(cellOff, BigInt(v), true);
      } else if (f.kind === KIND_U32) {
        if (typeof v !== 'number' || !Number.isInteger(v) || v < 0 || v > 0xffffffff) {
          throw new TypeError(`row ${i} field \`${f.name}\`: expected u32`);
        }
        dv.setUint32(cellOff, v, true);
      } else if (f.kind === KIND_BOOL) {
        if (typeof v !== 'boolean') {
          throw new TypeError(`row ${i} field \`${f.name}\`: expected boolean`);
        }
        dv.setUint32(cellOff, v ? 1 : 0, true);
      } else if (f.kind === KIND_STR) {
        if (typeof v !== 'string') {
          throw new TypeError(`row ${i} field \`${f.name}\`: expected string`);
        }
        const sLen = v.length;
        const start = poolCursor;
        let isAscii = true;
        if (poolOffset + poolCursor + sLen > workCap) {
          throw new RangeError('TypedSlab destination buffer overflow in string pool');
        }
        for (let k = 0; k < sLen; k++) {
          const ch = v.charCodeAt(k);
          if (ch >= 0x80) {
            isAscii = false;
            break;
          }
          u8[poolOffset + poolCursor + k] = ch;
        }
        let written;
        if (isAscii) {
          written = sLen;
        } else {
          asciiOnly = false;
          const res = textEncoder.encodeInto(v, u8.subarray(poolOffset + poolCursor));
          if (res.read !== sLen) {
            throw new RangeError('TypedSlab destination buffer overflow in UTF-8 string pool');
          }
          written = res.written;
        }
        poolCursor += written;
        dv.setUint32(cellOff, start, true);
        dv.setUint32(cellOff + 4, written, true);
      }
    }

    if (layout.hasNullMask) {
      dv.setBigUint64(rowBase, nullMask, true);
    }
  }

  const rawEnd = poolOffset + poolCursor;
  const totalBytes = (rawEnd + 7) & ~7;
  if (totalBytes > workCap) {
    throw new RangeError('TypedSlab destination buffer too small for 8-byte padding');
  }
  if (totalBytes > rawEnd) {
    u8.fill(0, rawEnd, totalBytes);
  }

  let flags = 0;
  if (asciiOnly) flags |= FLAG_ASCII_ONLY;
  if (layout.hasNullMask) flags |= FLAG_HAS_NULL_MASK;

  dv.setUint32(0, SLAB_MAGIC, true);
  dv.setUint32(4, SLAB_VERSION, true);
  dv.setBigUint64(8, layout.schemaId, true);
  dv.setBigUint64(16, slabId, true);
  dv.setUint32(24, rowCount, true);
  dv.setUint32(28, rowStride, true);
  dv.setUint32(32, flags, true);
  dv.setUint32(36, dirOffset, true);
  dv.setUint32(40, rowsOffset, true);
  dv.setUint32(44, poolOffset, true);
  dv.setUint32(48, poolCursor, true);
  dv.setUint32(52, 0, true);
  dv.setBigUint64(56, BigInt(totalBytes), true);

  if (allocate) {
    return workBuf.slice(0, totalBytes);
  }
  if (isSab) {
    new Uint8Array(destBuffer, byteOffset, totalBytes).set(new Uint8Array(workBuf, 0, totalBytes));
  }
  return totalBytes;
}
