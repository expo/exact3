// Typed refusals carry a code and plain data; only the host builds the sentence.
const FORMATS = ['Float32', 'Float32x2', 'Float32x3', 'Float32x4', 'Uint32', 'Unorm8x4'];

export function decodeRefusal(bytes, table, names = {}) {
  if (bytes[0] !== 0) return null;
  const decoded = decodeBody(bytes, new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength), new TextDecoder(), table, names, 1);
  if (decoded.at !== bytes.length) throw Error('refusal argument count differs from sidecar');
  return decoded.text;
}

function decodeBody(bytes, view, text, table, names, at) {
  if (at + 5 > bytes.length) throw Error('truncated refusal code');
  const code = text.decode(bytes.subarray(at, at + 5)), row = table[code];
  if (!row) throw Error(`unknown refusal ${code}; fix: load the matching sidecar`);
  at += 5;
  const args = {};
  for (const name of row.arguments) {
    const tag = bytes[at++];
    if (tag === 1 || tag === 4) {
      if (at + 8 > bytes.length) throw Error('truncated refusal integer');
      args[name] = tag === 1 ? view.getBigUint64(at, true) : view.getBigInt64(at, true); at += 8;
    } else if (tag === 2 || tag === 7) {
      const n = tag === 2 ? 4 : 8;
      if (at + n > bytes.length) throw Error('truncated refusal float');
      args[name] = { b: tag === 2 ? BigInt(view.getUint32(at, true)) : view.getBigUint64(at, true), f32: tag === 2 }; at += n;
    } else if (tag === 3 || tag === 6) {
      if (at + 4 > bytes.length) throw Error('truncated refusal length');
      const length = view.getUint32(at, true); at += 4;
      if (at + length > bytes.length) throw Error('truncated refusal text');
      const slice = bytes.subarray(at, at + length); at += length;
      args[name] = tag === 3 ? text.decode(slice) : `[${[...slice].map(i => FORMATS[i] ?? '?').join(', ')}]`;
    } else if (tag === 5) {
      const inner = decodeBody(bytes, view, text, table, names, at);
      args[name] = inner.text; at = inner.at;
    } else throw Error('invalid refusal argument tag');
  } for (const id of row.arguments.filter(name => name.endsWith('_id'))) { const name = id.slice(0, -3), key = '0x' + args[id].toString(16).padStart(16, '0'); if (name in args) args[name] = names[key] ?? key; }
  const formatted = row.template.replace(/\{\{|\}\}|\{(\w+)(?::([^}]+))?\}/g, (m, name, spec) => {
    if (m === '{{' || m === '}}') return m[0];
    if (!(name in args)) throw Error(`missing refusal argument ${name}`);
    const v = args[name];
    if (v && typeof v === 'object') {
      if (!spec || spec === '?') return formatFloat(v.b, v.f32, spec === '?');
      throw Error(`unsupported refusal format ${spec}`);
    }
    if (!spec) return String(v);
    if (spec === '?') return typeof v === 'string' ? JSON.stringify(v) : String(v);
    if (spec === '#x') return '0x' + v.toString(16);
    if (spec === '#018x') return '0x' + v.toString(16).padStart(16, '0');
    throw Error(`unsupported refusal format ${spec}`);
  });
  return { text: formatted, at };
}

// Rust flt2dec Dragon shortest, ties away from zero.
function formatFloat(bits, f32, dbg) {
  const [sb, em, sh] = f32 ? [23n, 255, 31n] : [52n, 2047, 63n], msb = 1n << sb;
  const neg = bits >> sh, mag = bits & ((1n << sh) - 1n), re = Number(mag >> sb), rs = mag & (msb - 1n);
  if (re === em) return rs ? 'NaN' : neg ? '-inf' : 'inf';
  if (!mag) return (neg ? '-' : '') + (dbg ? '0.0' : '0');
  const asy = re && !rs ? 1n : 0n, inc = !re || !(rs & 1n), cmp = (a, b) => inc ? a <= b : a < b;
  let m = (re ? rs | msb : rs) << (1n + asy), lo = 1n, e = re - (em >> 1) - Number(sb) - (re ? 1 + Number(asy) : 0);
  let k = Math.floor((m.toString(2).length + e) * 0.30103) - 1, sc = e < 0 ? 1n << BigInt(-e) : 1n;
  if (e > 0) { const s = BigInt(e); m <<= s; lo <<= s; }
  const p = 10n ** BigInt(Math.abs(k));
  if (k >= 0) sc *= p; else { m *= p; lo *= p; }
  while (cmp(sc, m + (lo << asy))) { sc *= 10n; k++; }
  let n = 0n, len = 0;
  for (;;) {
    m *= 10n; lo *= 10n; len++;
    const q = m / sc; m -= q * sc; n = n * 10n + q;
    const dn = cmp(m, lo), up = cmp(sc, m + (lo << asy));
    if (dn || up) { if (up && (!dn || (m << 1n) >= sc)) n++; break; }
  }
  const dig = '' + n, sign = neg ? '-' : '';
  if (dig.length > len) k++;
  if (dbg && (k < -3 || k > 16)) return `${sign}${dig[0]}${dig[1] ? '.' + dig.slice(1) : ''}e${k - 1}`;
  return sign + (k <= 0 ? '0.' + '0'.repeat(-k) + dig : k >= dig.length ? dig + '0'.repeat(k - dig.length) + (dbg ? '.0' : '') : dig.slice(0, k) + '.' + dig.slice(k));
}

/** Reads one diagnostic sidecar, including its body, within five seconds; cancellation or failure gives the coded fallback. */
export function readSidecar(url, signal) {
  return fetch(url, { signal: AbortSignal.any([signal, AbortSignal.timeout(5000)].filter(Boolean)) })
    .then(r => r.ok ? r.json() : null).catch(() => null);
}
