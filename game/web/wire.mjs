// The build emits the descriptor from the core's Data shapes.
export function encode(value, shape, bytes) {
  const strict = typeof BRIDGE !== 'undefined' && BRIDGE, sizing = strict && typeof bytes === 'number', reading = strict && bytes !== undefined && !sizing; let offset = 0;
  const take = n => { if (offset + n > bytes.length) throw Error("truncated record; fix: rebuild the page"); const part = bytes.subarray(offset, offset += n); return part; };
  const chunks = [];
  const grow = n => { offset += n; if (offset > bytes) throw Error('payload budget; fix: send less data'); };
  const length = text => { let n = 0; for (const point of text) { const c = point.codePointAt(0); n += c < 128 ? 1 : c < 2048 ? 2 : c < 65536 ? 3 : 4; } return n; };
  const number = (value, kind) => {
    const bits = Number(kind.slice(1));
    if (reading) { const part = take(bits / 8), view = new DataView(part.buffer, part.byteOffset, part.byteLength); value = view[`get${bits === 64 && kind[0] !== "F" ? "Big" : ""}${kind[0] === "F" ? "Float" : kind[0] === "I" ? "Int" : "Uint"}${bits}`](0, true); }
    const bytes = sizing || reading ? null : new Uint8Array(bits / 8), view = sizing || reading ? null : new DataView(bytes.buffer);
    const integer = kind[0] !== 'F', signed = kind[0] === 'I';
    const valid = integer && bits === 64
      ? typeof value === 'bigint' && value >= (signed ? -(1n << 63n) : 0n) && value < (1n << BigInt(signed ? 63 : 64))
      : typeof value === 'number' && Number.isFinite(value) && (!strict || kind !== 'F32' || Number.isFinite(Math.fround(value))) && (!integer || Number.isInteger(value)
        && value >= (signed ? -(2 ** (bits - 1)) : 0) && value < 2 ** (signed ? bits - 1 : bits));
    if (!valid) throw Error(`invalid ${kind}; fix: supply a finite value within the declared range`);
    if (reading) return value;
    if (sizing) return grow(bits / 8);
    const method = `${kind[0] === 'F' ? 'Float' : kind[0] === 'I' ? 'Int' : 'Uint'}${bits}`;
    view[`set${bits === 64 && kind[0] !== 'F' ? 'Big' : ''}${method}`](0, bits === 64 && kind[0] !== 'F' ? BigInt(value) : value, true);
    chunks.push(bytes);
  };
  const fields = (v, rows) => { if (reading) return Object.fromEntries(rows.map(([name, type]) => [name, write(undefined, type)])); for (const [name, type] of rows) write(v[name], type); };
  const write = (v, s) => {
    if (strict && !reading && ((s.record && (!v || typeof v !== 'object' || Object.keys(v).length !== s.record.length || s.record.some(([name]) => !Object.hasOwn(v, name)))) || ((s.array || s.seq) && !Array.isArray(v)))) throw Error('invalid record or array; fix: supply exactly its declared fields');
    if (strict && s.str !== undefined) { const text = reading ? new TextDecoder('utf-8', { fatal: true }).decode(take(number(0, 'U32'))) : v; if (typeof text !== 'string' || text.length > s.str || length(text) > s.str) throw Error('text capacity; fix: shorten the text'); if (reading) return text; s = 'Str'; }
    if (strict && s.seq && !reading && v.length > s.max) throw Error('sequence capacity; fix: shorten the sequence');
    if (reading) {
      if (s === 'Bool' || s.option) { const tag = number(0, 'U8'); if (tag > 1) throw Error('invalid tag; fix: rebuild the page'); return s === 'Bool' ? !!tag : tag ? write(undefined, s.option) : null; }
      if (s === 'Str') return new TextDecoder('utf-8', { fatal: true }).decode(take(number(0, 'U32')));
      if (typeof s === 'string') return number(0, s);
      if (s.record) return fields(undefined, s.record);
      if (s.variants) { const tag = number(0, 'U32'), row = s.variants.find(r => r[0] === tag); if (!row) throw Error('unknown variant; fix: rebuild the page'); return { name: row[1], ...fields(undefined, row[2]) }; }
      if (s.array || s.seq) { const length = s.seq ? number(0, 'U32') : s.array[0]; if (length > s.max) throw Error('sequence capacity; fix: rebuild the page'); return Array.from({ length }, () => write(undefined, s.seq ?? s.array[1])); }
    }
    if (s === 'Bool') { if (typeof v !== 'boolean') throw Error('invalid Bool; fix: supply true or false'); number(v ? 1 : 0, 'U8'); }
    else if (s === 'Str') { if (typeof v !== 'string') throw Error('invalid Str; fix: supply text'); if (sizing) { number(length(v), 'U32'); return grow(length(v)); } const b = new TextEncoder().encode(v); number(b.length, 'U32'); chunks.push(b); }
    else if (typeof s === 'string') number(v, s);
    else if (s.record) fields(v, s.record);
    else if (s.variants) {
      const row = s.variants.find(r => r[1] === v.name);
      if (!row) throw Error('unknown input variant; fix: use the generated core schema');
      number(row[0], 'U32'); fields(v, row[2]);
    } else if (s.option) { number(v == null ? 0 : 1, 'U8'); if (v != null) write(v, s.option); }
    else if (s.array || s.seq) {
      if (s.seq) number(v.length, 'U32');
      else if (v.length !== s.array[0]) throw Error('array length; fix: provide every field');
      for (const item of v) write(item, s.seq ?? s.array[1]);
    } else throw Error('unknown shape; fix: regenerate the input schema');
  };
  const valueRead = write(value, shape);
  if (reading) { if (offset !== bytes.length) throw Error("trailing record bytes; fix: rebuild the page"); return valueRead; }
  if (sizing) return offset;
  const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
  let at = 0; for (const chunk of chunks) { out.set(chunk, at); at += chunk.length; }
  return out;
}

export const decode = (bytes, shape) => encode(undefined, shape, bytes);

export const encodedSize = (value, shape, limit) => encode(value, shape, limit);

// Reports state their encoding in byte zero: JSON in development, compact binary
// in delivery. Binary f32 values become the shortest decimal that round-trips to
// the same f32, which is the numeric contract of the development JSON encoder.
export function decodeReport(bytes) {
  if (bytes[0] === 0) return JSON.parse(new TextDecoder().decode(bytes.subarray(1)));
  if (bytes[0] !== 1) throw Error('unknown report encoding; fix: rebuild the worker and wasm together');
  const shortest = value => {
    value = Math.fround(value);
    for (let precision = 1; precision <= 9; precision++) {
      const candidate = Number(value.toPrecision(precision));
      if (Object.is(Math.fround(candidate), value)) return candidate;
    }
    return value;
  };
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength); let at = 1;
  const u32 = () => { const n = view.getUint32(at, true); at += 4; return n; };
  const f32 = () => { const n = shortest(view.getFloat32(at, true)); at += 4; return n; };
  const pixels = [u32(), u32()], tick = Number(view.getBigUint64(at, true)); at += 8; const phase = f32();
  const rectangles = Array.from({ length: u32() }, () => [f32(), f32(), f32(), f32()]);
  const colours = Array.from({ length: u32() }, () => { const rgba = [...new Uint8Array(bytes.buffer, bytes.byteOffset + at, 4)]; at += 4; return { rgba, pixels: u32(), perimeter: f32() }; });
  return { tick, phase, pixels, rectangles, colours };
}
