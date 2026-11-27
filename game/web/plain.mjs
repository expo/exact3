/** Compiles a publication's structural plain form, encoded ceiling and value conversion together. */
export function publication(shape, path = '') {
  const limits = [];
  const walk = (s, field) => {
    if (s === 'Str') return walk({ str: 4096 }, field);
    let plain, bytes, read;
    const child = (shape, suffix = '') => walk(shape, field + suffix);
    if (typeof s === 'string') {
      bytes = { Bool: 1, U8: 1, I8: 1, U16: 2, I16: 2, U32: 4, I32: 4, F32: 4, U64: 8, I64: 8, F64: 8 }[s];
      plain = { type: s === 'Bool' ? 'boolean' : 'number' };
      read = ['U64', 'I64'].includes(s) ? Number : value => value;
    } else if (s.str !== undefined) {
      bytes = 4 + s.str; plain = { type: 'string' }; read = value => value;
      limits.push({ field, bytes: s.str });
    } else if (s.record) {
      const fields = s.record.map(([name, value]) => [name, child(value, field ? `.${name}` : name)]);
      bytes = fields.reduce((n, [, p]) => n + p.bytes, 0);
      plain = s.record.every(([name]) => /^\d+$/.test(name)) || fields.some(([, p]) => p.plain === null) ? null : { type: 'object', fields: Object.fromEntries(fields.map(([name, p]) => [name, p.plain])) };
      read = value => Object.fromEntries(fields.map(([name, p]) => [name, p.convert(value[name])]));
    } else if (s.variants) {
      const variants = s.variants.map(row => row[2].map(([name, value]) => child(value, `.${name}`)));
      bytes = 4 + Math.max(0, ...variants.map(fields => fields.reduce((n, p) => n + p.bytes, 0)));
      plain = variants.some(fields => fields.length) ? null : { type: 'enum', variants: s.variants.map(row => row[1]) };
      read = value => value.name;
    } else if (s.option) {
      const p = child(s.option); bytes = 1 + p.bytes;
      plain = p.plain === null ? null : { type: 'option', value: p.plain }; read = value => value == null ? null : p.convert(value);
    } else if (s.seq || s.array) {
      const n = s.seq ? s.max ?? 256 : s.array[0];
      if (s.seq) limits.push({ field, items: n });
      const p = child(s.seq ?? s.array[1], '[]'); bytes = (s.seq ? 4 : 0) + n * p.bytes;
      plain = p.plain === null ? null : { type: 'array', ...(s.array ? { length: n } : {}), item: p.plain };
      read = value => value.map(p.convert);
    } else throw Error(`${field} has no publication shape; fix: regenerate the schema`);
    const convert = value => {
      if (plain === null) throw Error(`${field} has no plain form; fix: publish a record of plain fields`);
      return read(value);
    };
    return { plain, bytes, convert };
  };
  const result = walk(shape, path);
  return { plain: result.plain, limits, maxEncodedBytes: result.bytes, convert: result.convert };
}
