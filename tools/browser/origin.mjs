import { createHash } from "node:crypto";

import { extname } from "node:path";

import { canonical, matchPattern } from "../../web/serve/route-pattern.js";

/** SHA-256, lowercase hex — the digest every card and blob name carries (LLP 1023 D2). */
export const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex');

/** The stream's directory on the origin, relative to its root (LLP 1030.000 D7). */
export const streamPath = ({ channel, compatibilityId }) => `.exact/${channel}/${compatibilityId}`;

// The web release has one complete public inventory and one guarded pointer.
// It uses the same OS lock and conditional write as native stream heads.
export const webRootStream = { channel: 'root', compatibilityId: 'web' };

export const webRootPath = `${streamPath(webRootStream)}/exact.json`;

export const webReleasePath = (id) => `.exact/root/web/releases/${id}`;

// @ref LLP 1038 D7; LLP 1023 §7 — the directory origin, dev and static
// server share this document fallback. Try a public file first; absent
// extensionless paths are locations. Reserved/private paths stay files.
// Inspect the raw request target before WHATWG URL removes dot segments.
// Used by static hosting, the dev server and the document fallback.
export function webRequestURL(target) {
  if (typeof target !== 'string' || target.includes('\\') || /%00/i.test(target)) return null;
  try {
    const path = target.split(/[?#]/, 1)[0];
    if (decodeURIComponent(path).includes('\\') || path.includes('\0')) return null;
    for (const segment of path.replace(/%2f/ig, '/').split('/')) {
      const decoded = decodeURIComponent(segment);
      if (decoded === '..' || decoded === '.' && segment !== '.') return null;
    }
    return new URL(target, 'http://exact.invalid');
  } catch { return null; }
}

/** Extensions a web build's files have (serve.mjs `webContentType` and the
 * game's `.hbc`, `.model`, `.tex`): a missing one stays a 404, a page or an
 * iframe's document (`/deck/missing.html`) included, unless a declared
 * route matches the path on a navigation. */
const FILE_EXTENSIONS = new Set(['.html', '.htm', '.css', '.js', '.mjs', '.json', '.wasm', '.plan', '.map', '.txt', '.xml', '.pdf', '.zip',
  '.png', '.jpg', '.jpeg', '.gif', '.webp', '.avif', '.svg', '.ico', '.mp4', '.webm', '.vtt', '.wav', '.mp3', '.m4a', '.aac', '.ogg', '.oga',
  '.ttf', '.otf', '.woff', '.woff2', '.wgsl', '.hbc', '.model', '.tex']);

/** Whether a request's `Accept` names text/markdown at a quality above zero and no lower than text/html's,
 * which is that of the most specific range matching it (RFC 9110 §12.5.1): text/html, then text/*, then *\/*. */
export function prefersMarkdown(accept = '') {
  const ranges = acceptRanges(accept);
  const quality = (...types) => ranges.find(([type]) => type === types.find((t) => ranges.some(([r]) => r === t)))?.[1] ?? 0;
  const markdown = quality('text/markdown');
  return markdown > 0 && markdown >= quality('text/html', 'text/*', '*/*');
}

// Media ranges and numeric qualities shared by both negotiation paths.
function acceptRanges(accept) {
  // Split on commas and semicolons outside a quoted parameter value.
  const ranges = [[[]]];
  let quoted = false;
  for (let i = 0, s = String(accept ?? ''); i < s.length; i++) {
    const c = s[i], range = ranges.at(-1), param = range.at(-1);
    if (quoted && c === '\\') { param.push(c, s[++i] ?? ''); continue; }
    if (c === '"') quoted = !quoted;
    if (!quoted && c === ',') { ranges.push([[]]); continue; }
    if (!quoted && c === ';') { range.push([]); continue; }
    param.push(c);
  }
  return ranges.map(([type, ...params]) => {
    const q = params.map((p) => p.join('').trim().toLowerCase()).find((p) => p.startsWith('q='));
    return [type.join('').trim().toLowerCase(), q === undefined ? 1 : Math.max(0, Math.min(1, Number(q.slice(2)) || 0))];
  });
}

/** Whether a request's `Accept` takes HTML (RFC 9110: the media type, any
 * case, at a quality above zero), as a browser's navigation does. With
 * `wildcard`, a range taking any type or any text type, or no header at
 * all, does too (curl's request) unless it names `text/html` at quality zero. */
export function acceptsHTML(accept = '', { wildcard = false } = {}) {
  const types = acceptRanges(accept).map(([type, q]) => [type, q > 0]);
  const html = types.filter(([type]) => type === 'text/html');
  if (html.length || !wildcard) return html.some(([, taken]) => taken);
  return !String(accept ?? '').trim() || types.some(([type, taken]) => taken && (type === '*/*' || type === 'text/*'));
}

/** Whether a path that names no file is the app's document. A navigation
 * (`acceptsHTML`) to one whose last segment has a dot is too, unless that
 * is a file's extension and no declared route matches it. */
export function appDocumentPath(pathname, navigation = false, routes = []) {
  if (!webRequestURL(pathname)) return false;
  let path;
  try { path = decodeURIComponent(pathname); } catch { return false; }
  const extension = extname(path.replace(/\/+$/, '')).toLowerCase();
  return path.startsWith('/') && !path.includes('\\') && !path.includes('\0')
    && !path.split('/').some(part => part.startsWith('.'))
    && path !== '/__dev' && !path.startsWith('/__dev/')
    && (extension === '' || (navigation && (!FILE_EXTENSIONS.has(extension) || matchPattern(routes, canonical(pathname)) >= 0)));
}

export function parseWebRoot(bytes) {
  const root = JSON.parse(bytes.toString('utf8'));
  if (root.webRoot !== 1 || !/^[0-9a-f]{64}$/.test(root.id ?? '') || !Array.isArray(root.files)) throw new Error('invalid web root pointer');
  const names = new Set();
  for (const file of root.files) {
    safeRelative(file.name);
    if (names.has(file.name) || !/^[0-9a-f]{64}$/.test(file.sha256 ?? '')
      || !/^[0-9a-f]{64}$/.test(file.sourceSha256 ?? '') || !Number.isSafeInteger(file.bytes) || file.bytes < 0) throw new Error('invalid web root inventory');
    names.add(file.name);
  }
  return root;
}

/** A relative origin path is segments with no `..`, no empty segment, no backslash, no drive. */
export function safeRelative(rel) {
  if (typeof rel !== 'string' || rel === '' || rel.startsWith('/') || rel.includes('\\') || rel.includes('\0')) throw new Error(`not a relative origin path: ${JSON.stringify(rel)}`);
  for (const segment of rel.split('/')) if (segment === '' || segment === '.' || segment === '..') throw new Error(`not a relative origin path: ${JSON.stringify(rel)}`);
  return rel;
}
