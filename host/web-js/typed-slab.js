// IBSL v1, shared by native, Rust and Web (LLP 1208 D6).

export const IBSL_MAGIC = 0x4c534249;
export const IBSL_VERSION = 1;
export const IBSL_HEADER_BYTES = 64;
export const IBSL_DIR_ENTRY_BYTES = 24;
export const IBSL_FLAG_ASCII_ONLY = 1 << 0;
export const IBSL_FLAG_STR_OFFS_UTF16 = 1 << 1;
export const IBSL_FLAG_HAS_NULL_MASK = 1 << 2;

export {
  IBSL_MAGIC as SLAB_MAGIC,
  IBSL_VERSION as SLAB_VERSION,
  IBSL_HEADER_BYTES as SLAB_HEADER_BYTES,
  IBSL_DIR_ENTRY_BYTES as SLAB_DIR_ENTRY_BYTES,
  IBSL_FLAG_ASCII_ONLY as FLAG_ASCII_ONLY,
  IBSL_FLAG_STR_OFFS_UTF16 as FLAG_STR_OFFS_UTF16,
  IBSL_FLAG_HAS_NULL_MASK as FLAG_HAS_NULL_MASK,
  compileIbslSchema as compileSlabSchema,
};

const IBSL_KIND_F64 = 1;
const IBSL_KIND_I64 = 2;
const IBSL_KIND_U32 = 3;
const IBSL_KIND_BOOL = 4;
const IBSL_KIND_STR = 5;
const IBSL_KIND_UNIT = 6;

const fatalDecoder = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true});
export const decodeSlabUtf8 = bytes => fatalDecoder.decode(bytes);
const textEncoder = new TextEncoder();
const isSharedBuffer = buffer => typeof SharedArrayBuffer !== 'undefined' && buffer instanceof SharedArrayBuffer;

function ibslFieldMeta(kindName) {
  switch (kindName) {
    case 'n': case 'f64': return [IBSL_KIND_F64, 8, 8];
    case 'i64': return [IBSL_KIND_I64, 8, 8];
    case 'u32': return [IBSL_KIND_U32, 4, 4];
    case 'b': case 'bool': return [IBSL_KIND_BOOL, 4, 4];
    case 's': case 'str': return [IBSL_KIND_STR, 4, 8];
    case 'u': case 'unit': return [IBSL_KIND_UNIT, 1, 0];
  }
  throw new TypeError(`unsupported IBSL scalar kind \`${kindName}\``);
}

/** Compile an IBSL schema from ordered {name, kind, nullable} columns. */
export function compileIbslSchema(schemaId, fields) {
  const count = Array.isArray(fields) ? fields.length : Infinity;
  if (count > 64) {
    throw new TypeError('IBSL schema requires an array of at most 64 fields');
  }
  const names = new Set();
  let nullableMask = 0n, optCount = 0;
  const declared = Array.from({length: count}, (_, index) => {
    const {name, kind, nullable} = fields[index] ?? {};
    if (typeof name !== 'string') throw new TypeError(`IBSL field ${index} missing string name`);
    if (names.has(name)) throw new TypeError(`duplicate TypedSlab column \`${name}\``);
    names.add(name);
    if (nullable) {
      nullableMask |= 1n << BigInt(index);
      optCount++;
    }
    return {name, kind, nullable: Boolean(nullable)};
  });
  const hasNullMask = nullableMask !== 0n;
  let cursor = hasNullMask ? 8 : 0;
  const compiled = declared.map(({name, kind, nullable}) => {
    if (!name.isWellFormed()) throw new TypeError('TypedSlab field name contains an unpaired surrogate');
    const [tag, align, size] = ibslFieldMeta(kind);
    cursor = (cursor + align - 1) & -align;
    const byteOffset = size ? cursor : 0;
    cursor += size;
    return Object.freeze({name, kind: tag, nullable, byteOffset});
  });
  const idBig = schemaId == null ? computeSchemaId(compiled) : BigInt(schemaId);
  if (BigInt.asUintN(64, idBig) !== idBig) throw new RangeError('TypedSlab schema ID exceeds u64');
  const rowStride = Math.max(8, (cursor + 7) & ~7);
  Object.freeze(compiled);
  return Object.freeze({
    schemaId: idBig,
    schemaHash: idBig,
    fields: compiled,
    columns: compiled,
    optCount,
    hasNullMask,
    nullableMask,
    rowStride,
    hasProtoField: names.has('__proto__'),
  });
}

function validateIbslHeader(buffer, byteOffset, byteLength, schema) {
  if (!Number.isSafeInteger(byteOffset) || byteOffset % 8 !== 0) {
    throw new RangeError('IBSL byteOffset must be 8-byte aligned');
  }
  if (!Number.isSafeInteger(byteLength) || byteLength < IBSL_HEADER_BYTES || byteOffset < 0 || byteOffset + byteLength > buffer.byteLength) {
    throw new RangeError('truncated IBSL header');
  }
  const dv = new DataView(buffer, byteOffset, IBSL_HEADER_BYTES);
  const magic = dv.getUint32(0, true);
  if (magic !== IBSL_MAGIC) {
    throw new TypeError(`invalid IBSL magic 0x${magic.toString(16)}`);
  }
  const version = dv.getUint32(4, true);
  if (version !== IBSL_VERSION) {
    throw new TypeError(`unsupported IBSL version ${version}`);
  }
  const schemaId = dv.getBigUint64(8, true);
  if (schemaId !== schema.schemaId) {
    throw new TypeError(`IBSL schemaId mismatch: got ${schemaId}, expected ${schema.schemaId}`);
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

  if ((flags & ~(IBSL_FLAG_ASCII_ONLY | IBSL_FLAG_STR_OFFS_UTF16 | IBSL_FLAG_HAS_NULL_MASK)) !== 0) {
    throw new TypeError(`unsupported IBSL flags 0x${flags.toString(16)}`);
  }
  const hasNullFlag = (flags & IBSL_FLAG_HAS_NULL_MASK) !== 0;
  if (hasNullFlag !== schema.hasNullMask) {
    throw new TypeError('IBSL null-mask flag does not match schema');
  }
  if (rowStride !== schema.rowStride || (rowStride & 7) !== 0) {
    throw new TypeError(`IBSL row stride mismatch: got ${rowStride}, expected ${schema.rowStride}`);
  }
  if (totalBytesBig !== BigInt(byteLength)) {
    throw new RangeError(`IBSL length mismatch: header declares ${totalBytesBig}, buffer has ${byteLength}`);
  }
  const dirEnd = dirOffset + rowCount * IBSL_DIR_ENTRY_BYTES;
  const rowsEnd = rowsOffset + rowCount * rowStride;
  const poolEnd = poolOffset + poolLen;
  if (
    dirOffset < IBSL_HEADER_BYTES ||
    ((dirOffset | rowsOffset | poolOffset) & 7) !== 0 ||
    dirEnd > rowsOffset ||
    rowsEnd > poolOffset ||
    poolEnd > byteLength
  ) {
    throw new RangeError('IBSL section bounds invalid or overlapping');
  }
  return {
    slabId,
    totalBytes: byteLength,
    rowCount,
    rowStride,
    flags,
    asciiOnly: (flags & IBSL_FLAG_ASCII_ONLY) !== 0,
    utf16Offsets: (flags & IBSL_FLAG_STR_OFFS_UTF16) !== 0,
    dirOffset,
    rowsOffset,
    poolOffset,
    poolLen,
    poolUtf16Len,
  };
}

/** Borrow an IBSL slab and decode its string pool on demand. */
export class TypedSlabView {
  #pool;

  constructor(buffer, schema, byteOffset = 0, byteLength = buffer.byteLength - byteOffset) {
    Object.assign(this, {buffer, schema, layout: schema, byteOffset}, validateIbslHeader(buffer, byteOffset, byteLength, schema));
    this._dv = new DataView(buffer, byteOffset, byteLength);
    this._nullable = schema.fields.reduce((mask, {nullable}, index) => nullable ? mask | 1n << BigInt(index) : mask, 0n);
  }

  _readPool() {
    if (this.#pool !== undefined) return this.#pool;
    const region = new Uint8Array(this.buffer, this.byteOffset + this.poolOffset, this.poolLen);
    const bytes = isSharedBuffer(this.buffer) ? region.slice() : region;
    if (this.asciiOnly && bytes.some(byte => byte >= 0x80)) {
      throw new TypeError('IBSL ASCII_ONLY pool contains non-ASCII byte');
    }
    const text = decodeSlabUtf8(bytes);
    if ((this.utf16Offsets ? text.length : 0) !== this.poolUtf16Len) {
      throw new RangeError('IBSL UTF-16 pool length does not match header');
    }
    return this.#pool = this.utf16Offsets || this.asciiOnly ? text : bytes;
  }

  get length() {
    return this.rowCount;
  }

  _checkRow(row) {
    if (!Number.isInteger(row) || row < 0 || row >= this.rowCount) {
      throw new RangeError(`row index ${row} out of bounds (len ${this.rowCount})`);
    }
  }

  rowMeta(row) {
    this._checkRow(row);
    const off = this.dirOffset + row * IBSL_DIR_ENTRY_BYTES;
    return {
      keyHash: this._dv.getBigUint64(off, true),
      rowRev: this._dv.getBigUint64(off + 8, true),
      flags: this._dv.getUint32(off + 16, true),
    };
  }

  isNull(row, fieldIdx) {
    this._checkRow(row);
    if (!this.schema.fields[fieldIdx]) throw new RangeError(`field index ${fieldIdx} out of bounds`);
    if (!this.schema.hasNullMask) return false;
    const mask = this._dv.getBigUint64(this.rowsOffset + row * this.rowStride, true);
    if ((mask & ~this._nullable) !== 0n) throw new TypeError('TypedSlab null mask marks a required or unknown field');
    return (mask & (1n << BigInt(fieldIdx))) !== 0n;
  }

  getNumber(row, fieldIdx) {
    return this.#readField(row, fieldIdx, IBSL_KIND_F64, IBSL_KIND_U32);
  }

  getBool(row, fieldIdx) {
    return this.#readField(row, fieldIdx, IBSL_KIND_BOOL);
  }

  getString(row, fieldIdx) {
    return this.#readField(row, fieldIdx, IBSL_KIND_STR);
  }

  getField(row, fieldIdx) {
    return this.#readField(row, fieldIdx);
  }

  #readField(row, fieldIdx, firstKind, lastKind = firstKind) {
    this._checkRow(row);
    const f = this.schema.fields[fieldIdx];
    if (!f) throw new RangeError(`field index ${fieldIdx} out of bounds`);
    if (firstKind !== undefined && (f.kind < firstKind || f.kind > lastKind)) {
      throw new TypeError(`TypedSlab column \`${f.name}\` has the wrong kind`);
    }
    if (this.isNull(row, fieldIdx)) return f.kind === IBSL_KIND_UNIT ? undefined : null;
    const off = this.rowsOffset + row * this.rowStride + f.byteOffset;
    switch (f.kind) {
      case IBSL_KIND_UNIT:
        return null;
      case IBSL_KIND_F64: {
        const n = this._dv.getFloat64(off, true);
        if (!Number.isFinite(n)) {
          throw new TypeError(`row ${row} field \`${f.name}\`: non-finite f64`);
        }
        return n;
      }
      case IBSL_KIND_I64: {
        const v = Number(this._dv.getBigInt64(off, true));
        if (!Number.isSafeInteger(v)) {
          throw new RangeError(`row ${row} field \`${f.name}\`: i64 outside JS safe integer range`);
        }
        return v;
      }
      case IBSL_KIND_U32:
        return this._dv.getUint32(off, true);
      case IBSL_KIND_BOOL: {
        const b = this._dv.getUint32(off, true);
        if (b !== 0 && b !== 1) {
          throw new TypeError(`row ${row} field \`${f.name}\`: invalid bool tag ${b}`);
        }
        return b === 1;
      }
      case IBSL_KIND_STR: {
        const pool = this._readPool();
        const sOff = this._dv.getUint32(off, true);
        const sEnd = sOff + this._dv.getUint32(off + 4, true);
        if (sEnd > pool.length) {
          throw new RangeError(`row ${row} field \`${f.name}\`: string slice out of bounds`);
        }
        if (typeof pool === 'string') {
          const insidePair = (index) => {
            const unit = pool.charCodeAt(index);
            return unit >= 0xdc00 && unit <= 0xdfff;
          };
          if (insidePair(sOff) || insidePair(sEnd)) {
            throw new TypeError(`row ${row} field \`${f.name}\`: UTF-16 slice splits surrogate pair`);
          }
          return pool.slice(sOff, sEnd);
        }
        if ((pool[sOff] & 0xc0) === 0x80 || (pool[sEnd] & 0xc0) === 0x80) {
          throw new TypeError(`row ${row} field \`${f.name}\`: UTF-8 slice splits a code point`);
        }
        return decodeSlabUtf8(pool.subarray(sOff, sEnd));
      }
    }
  }

  rowObject(row) {
    this._checkRow(row);
    const {fields, hasProtoField} = this.schema;
    const result = hasProtoField ? Object.create(null) : {};
    for (let index = 0; index < fields.length; index++) result[fields[index].name] = this.getField(row, index);
    return result;
  }

  getRowObject(row) {
    return this.rowObject(row);
  }
}

export function decodeSlabObjects(buffer, schema, byteOffset = 0, byteLength = buffer.byteLength - byteOffset) {
  const view = new TypedSlabView(buffer, schema, byteOffset, byteLength);
  view._readPool();
  return Array.from({length: view.length}, (_, row) => view.rowObject(row));
}

export {TypedSlabView as IbslSlabView, decodeSlabObjects as decodeIbslObjects};

/** Compile a record descriptor or an explicitly ordered list of [name, type] pairs. */
export function compileSlabLayout(descriptor, schemaId) {
  if (!Array.isArray(descriptor)) {
    if (!descriptor || typeof descriptor !== 'object') throw new TypeError('expected a TypedSlab record descriptor');
    descriptor = Object.entries(descriptor);
  }
  const length = descriptor.length;
  if (length > 64) throw new TypeError('IBSL schema requires at most 64 fields');
  const fields = Array.from({length}, (_, index) => {
    const entry = descriptor[index];
    if (!Array.isArray(entry) || entry.length !== 2) throw new TypeError('expected [name, type] pairs');
    const [name, type] = entry;
    const nullable = Array.isArray(type) && type[0] === '?' && type.length === 2;
    return {name, kind: nullable ? type[1] : type, nullable};
  });
  return compileIbslSchema(schemaId, fields);
}

function computeSchemaId(fields) {
  let hash = 0xcbf29ce484222325n;
  const mix = byte => { hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 0x100000001b3n); };
  const mixU32 = value => {
    for (let shift = 0; shift < 32; shift += 8) mix((value >>> shift) & 255);
  };
  mixU32(fields.length);
  for (const {name, kind, nullable} of fields) {
    const bytes = textEncoder.encode(name);
    mix(kind);
    mix(Number(nullable));
    mixU32(bytes.length);
    for (const byte of bytes) mix(byte);
  }
  return hash;
}

function snapshotSlabRows(rows, schema, utf16Offsets) {
  let poolLength = 0, poolUnits = 0, ascii = true;
  const data = rows.map((row, index) => {
    return schema.fields.map(field => {
      const value = row[field.name];
      if (field.kind === IBSL_KIND_UNIT && value == null) return field.nullable && value === undefined ? null : 0;
      if (value == null && field.nullable) return null;
      if (field.kind === IBSL_KIND_STR && typeof value === 'string' && value.isWellFormed()) {
        const bytes = textEncoder.encode(value);
        poolLength += bytes.length;
        if (utf16Offsets) poolUnits += value.length;
        ascii &&= bytes.length === value.length;
        return {bytes, units: value.length};
      }
      if ((field.kind === IBSL_KIND_F64 && Number.isFinite(value)) ||
          (field.kind === IBSL_KIND_I64 && Number.isSafeInteger(value)) ||
          (field.kind === IBSL_KIND_U32 && Number.isInteger(value) && value >= 0 && value <= 0xffffffff) ||
          (field.kind === IBSL_KIND_BOOL && typeof value === 'boolean')) return value;
      throw new TypeError(`row ${index} field \`${field.name}\`: invalid TypedSlab value for its column`);
    });
  });
  return {data, poolLength, poolUnits, ascii};
}

/** Encode with UTF-8 byte offsets by default. */
export function encodeSlabObjects(rows, schema, destination, byteOffset = 0,
    byteCapacity = destination ? destination.byteLength - byteOffset : undefined, options) {
  const {slabId: id = 0n, metas, directory = metas, utf16Offsets = false} = options ?? {};
  const slabId = BigInt(id);
  if (!Array.isArray(rows)) throw TypeError('TypedSlab rows must be an array');
  const count = rows.length, snapshot = new Array(count);
  if (directory != null && directory.length !== count) throw RangeError('TypedSlab directory count differs from row count');
  for (let index = 0; index < count; index++) {
    const row = Object.hasOwn(rows, index) && rows[index];
    if (!row || typeof row !== 'object' || Array.isArray(row)) throw TypeError(`TypedSlab row ${index} must be a record`);
    snapshot[index] = row;
  }
  const {data, poolLength, poolUnits, ascii} = snapshotSlabRows(snapshot, schema, utf16Offsets);
  const rowsOffset = IBSL_HEADER_BYTES + count * IBSL_DIR_ENTRY_BYTES;
  const poolOffset = rowsOffset + count * schema.rowStride;
  const total = Math.ceil((poolOffset + poolLength) / 8) * 8;
  if (poolOffset > 0xffffffff || poolLength > 0xffffffff) throw new RangeError('TypedSlab section exceeds u32');
  if (BigInt.asUintN(64, slabId) !== slabId) throw new RangeError('TypedSlab slab ID exceeds u64');
  const metadata = directory == null ? undefined : Array.from({length: count}, (_, index) => {
    const {keyHash: key = 0n, rowRev: revision = 0n, flags = 0} = directory[index];
    const keyHash = BigInt(key), rowRev = BigInt(revision);
    if (BigInt.asUintN(64, keyHash) !== keyHash || BigInt.asUintN(64, rowRev) !== rowRev ||
        !Number.isInteger(flags) || flags < 0 || flags > 0xffffffff) {
      throw new RangeError('invalid TypedSlab directory entry');
    }
    return {keyHash, rowRev, flags};
  });
  if (!Number.isSafeInteger(byteOffset) || byteOffset < 0 || byteOffset % 8 ||
      (destination != null && (!Number.isSafeInteger(byteCapacity) || byteCapacity < total ||
      byteOffset + byteCapacity > destination.byteLength))) {
    throw new RangeError('TypedSlab destination bounds or alignment are invalid');
  }
  const buffer = destination ?? new ArrayBuffer(byteOffset + total);
  const bytes = new Uint8Array(buffer, byteOffset, total), dv = new DataView(buffer, byteOffset, total);
  bytes.fill(0);
  const put32 = (at, value) => dv.setUint32(at, value, true);
  const put64 = (at, value) => dv.setBigUint64(at, value, true);
  let flags = (ascii ? IBSL_FLAG_ASCII_ONLY : 0) | (schema.hasNullMask ? IBSL_FLAG_HAS_NULL_MASK : 0);
  if (utf16Offsets) flags |= IBSL_FLAG_STR_OFFS_UTF16;
  put32(0, IBSL_MAGIC);
  put32(4, IBSL_VERSION);
  put64(8, schema.schemaId);
  put64(16, slabId);
  put32(24, count);
  put32(28, schema.rowStride);
  put32(32, flags);
  put32(36, IBSL_HEADER_BYTES);
  put32(40, rowsOffset);
  put32(44, poolOffset);
  put32(48, poolLength);
  put32(52, poolUnits);
  put64(56, BigInt(total));
  let poolCursor = 0, unitCursor = 0;
  for (let row = 0; row < count; row++) {
    if (metadata) {
      const at = IBSL_HEADER_BYTES + row * IBSL_DIR_ENTRY_BYTES;
      const meta = metadata[row];
      put64(at, meta.keyHash);
      put64(at + 8, meta.rowRev);
      put32(at + 16, meta.flags);
    }
    const rowAt = rowsOffset + row * schema.rowStride;
    let mask = 0n;
    for (let index = 0; index < schema.fields.length; index++) {
      const field = schema.fields[index], at = rowAt + field.byteOffset, value = data[row][index];
      if (value === null && field.nullable) {
        mask |= 1n << BigInt(index);
        continue;
      }
      switch (field.kind) {
        case IBSL_KIND_F64: dv.setFloat64(at, value, true); break;
        case IBSL_KIND_I64: dv.setBigInt64(at, BigInt(value), true); break;
        case IBSL_KIND_U32: case IBSL_KIND_BOOL: put32(at, Number(value)); break;
        case IBSL_KIND_STR:
          put32(at, utf16Offsets ? unitCursor : poolCursor);
          put32(at + 4, utf16Offsets ? value.units : value.bytes.length);
          bytes.set(value.bytes, poolOffset + poolCursor);
          poolCursor += value.bytes.length;
          unitCursor += value.units;
          break;
      }
    }
    if (schema.hasNullMask) put64(rowAt, mask);
  }
  return destination ? total : buffer;
}
