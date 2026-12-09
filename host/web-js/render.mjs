// Pages rendered by the JavaScript runtime itself, under Bun (`--render js`,
// LLP 1071): the app's generated module runs against a small DOM
// (`dom.js`), in a fresh VM context per render, with the app's own data
// source (TypeScript, or the Rust module's wasm), until nothing is in flight
// or the deadline passes. Its fetches share an HTTP cache (`http-cache.mjs`). Its document, head and checkpoint are composed
// over the built shell as the Rust render host composes them
// (`host/render/src/page.rs` `page_js`), so the page adopts the same way.
//
//   bun host/web-js/render.mjs <dist> --build                      pages for render=build routes, robots.txt, sitemap.xml
//   bun host/web-js/render.mjs <dist> <location>…                  print pages
//   bun host/web-js/render.mjs <dist> --serve [--port 8830]        the site, as `serve` serves it (host/web/serve.mjs)
import { pathToFileURL } from 'node:url';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync, mkdirSync, statSync } from 'node:fs';
import { resolve, dirname } from 'node:path';
import { lookup } from 'node:dns/promises';
import vm from 'node:vm';
import { brotliCompressSync, createBrotliCompress, constants } from 'node:zlib';
import { createDocument } from './dom.js';
import { cachingFetch, directives, FRESH } from './http-cache.mjs';
import { renderFetch } from './pinned-fetch.mjs';
import { canonical } from './route-pattern.js';
import { select, tokens } from './page-style.mjs';
import { buildPageFiles, writeCrawlerFiles } from '../web/crawl.mjs';
import { generationOf, withGenerationBase } from '../web/generations.mjs';
import { lockHeld } from '../web/build-lock.mjs';

const DEADLINE = 3000;
// Promise reactions and async functions run outside the host's callback wrapper. Their promise's realm owns the
// rejection; an Error's realm also identifies a callback chained from a host promise, such as a response body read.
const rejectionOwners = new WeakMap();
const rejectionOwner = value => {
  while (value && (typeof value === 'object' || typeof value === 'function')) {
    const owner = rejectionOwners.get(value);
    if (owner) return owner;
    value = Object.getPrototypeOf(value);
  }
};
const unhandledRejection = (error, promise) => {
  const report = rejectionOwner(promise) ?? rejectionOwner(error);
  if (report) report(error);
  // Installing a listener disables Bun's default fatal handling. Keep that handling for rejections outside a render
  // when no other listener handles them. Disposed realms still own theirs, so they cannot affect another request.
  else if (process.listenerCount('unhandledRejection') === 1) throw error;
};
const realmPrototypes = new vm.Script('[Promise.prototype, Error.prototype]');
// `html` with each script element's text blanked, the same length, so the shell's places (its root, entry and
// preloads) are found only in its own markup: a script's text, an `--inline` bundle's or a `host.web.head` entry's, may
// spell any of them. A script element starts where HTML's tokenizer starts one (HTML, 13.2.5 "Tokenization"): a
// `<script` start tag in markup, not inside a comment, a quoted attribute value, or the text of an element HTML reads
// as raw text or RCDATA (`style`, `title`, `textarea`, …), which may hold that spelling. Its text runs from the start
// tag's `>` to the first `</script` followed by whitespace, `/` or `>` ("Script data state" and the end tag states
// after it): an entry's text holds no `<!--` (tools/browser/web-head.mjs), so the escaped states that could pass over that end
// tag are never entered. As page.rs `blanked`.
const RAW_TEXT = new Set(['style', 'title', 'textarea', 'xmp', 'iframe', 'noembed', 'noframes', 'noscript']);
const blanked = (html) => {
  // ASCII case only, so every offset is the shell's.
  const lower = html.replace(/[A-Z]+/g, (s) => s.toLowerCase()), endsName = (c) => c !== undefined && '\t\n\f\r />'.includes(c);
  let out = '', kept = 0, at = 0;
  while ((at = lower.indexOf('<', at)) >= 0) {
    if (lower.startsWith('<!--', at)) { const end = lower.indexOf('-->', at + 4); at = end < 0 ? lower.length : end + 3; continue; }
    const name = /^<([a-z][^\t\n\f\r />]*)/.exec(lower.slice(at, at + 32))?.[1];
    if (!name) { at++; continue; }
    // The start tag's `>`, past its quoted attribute values.
    let end = at + 1 + name.length, quote = null;
    for (; end < lower.length; end++) {
      const c = lower[end];
      if (quote) { if (c === quote) quote = null; } else if (c === '"' || c === "'") quote = c; else if (c === '>') break;
    }
    at = end + 1;
    if (name !== 'script' && !RAW_TEXT.has(name)) continue;
    // Its text, to the first end tag of its name followed by whitespace, `/` or `>`.
    let close = at;
    while ((close = lower.indexOf('</' + name, close)) >= 0 && !endsName(lower[close + 2 + name.length])) close += 2 + name.length;
    if (close < 0) break;
    if (name === 'script') { out += html.slice(kept, at) + ' '.repeat(close - at); kept = close; }
    at = close;
  }
  return out + html.slice(kept);
};
/** The shell's root, found in `seen` (`blanked`), and its entry: the first module script after the root, `./app.js`'s
 * or the one an `--inline` shell holds the bundle in, where a page puts its checkpoint and its capture script loads
 * `./app.js` (page.rs `js_entry`); `entry` is -1 where there is none. The root carries what the build wrote on it:
 * `data-audio-session` (LLP 1096 D7). */
export function shellPlaces(seen) {
  const ROOT = /<div id="exact-root"( data-audio-session="[a-z-]+")?><\/div>/.exec(seen);
  const ENTRY = ROOT && /<script type="module"(?: src="\.\/app\.js")?>\s*<\/script>/.exec(seen.slice(ROOT.index + ROOT[0].length));
  const entry = ENTRY ? ROOT.index + ROOT[0].length + ENTRY.index : -1;
  return { ROOT, entry, entryEnd: ENTRY ? entry + ENTRY[0].length : -1 };
}
/** Where the build puts the Markdown it compiled: before the shell's entry, whatever a head entry's text spells. */
export const markdownAt = (shell) => shellPlaces(blanked(shell)).entry;
// The shell's compiled Markdown (`markdownAt`): its own script element's text, not one a script's text spells.
const MARKDOWN = '<script type="application/vnd.exact.markdown">';
const builtMarkdown = (shell, seen) => {
  const at = seen.indexOf(MARKDOWN);
  return at < 0 ? '[]' : shell.slice(at + MARKDOWN.length, shell.indexOf('</script>', at + MARKDOWN.length));
};
const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const unesc = s => s.replace(/&(amp|lt|gt|quot);/g, (_, e) => ({ amp: '&', lt: '<', gt: '>', quot: '"' })[e]);

/** `url` if it navigates (document_url.rs `navigable`), made absolute against the manifest's origin (page.rs `absolute`). */
function crawlable(url, origin) {
  try { if (!['http:', 'https:', 'mailto:', 'tel:'].includes(new URL(url, 'https://render.invalid/').protocol)) return null; } catch { return null; }
  if (!origin || /^[a-z0-9+.-]+:/i.test(url) || url.startsWith('//')) return url;
  return origin.replace(/\/+$/, '') + (url.startsWith('/') ? '' : '/') + url;
}
// Use Place's default zone inside each realm, keeping Intl prototypes and exceptions local to that render.
// A render that formats in the default zone notes it: its page then waits for no interaction (\`infer\`).
const utcIntl = new vm.Script(`{
  const argsInUTC = ([locales, options]) => [locales, options === null || options?.timeZone !== undefined ? options : (globalThis.__exactZone = true, Object.create(Object(options), { timeZone: { value: 'UTC' } }))];
  Intl.DateTimeFormat = new Proxy(Intl.DateTimeFormat, {
    apply: (target, receiver, args) => Reflect.apply(target, receiver, argsInUTC(args)),
    construct: (target, args, derived) => Reflect.construct(target, argsInUTC(args), derived),
  });
}`);

/** An undeclared route's activation (LLP 1048.007 D1), as the render host
 * infers it (`exact_runner::activation`, whose rules the build wrote in
 * `out.activation`): `interaction` when the render left the runtime nothing
 * to do before the reader acts — nothing in the plan only the runtime
 * keeps, no answer pending, nothing due on the clock, no handler the
 * capture script can neither replay nor wake for — else `eager`. A render that formatted in
 * the default zone does not wait either. The page carries the plan's
 * viewport comparisons as it was laid out by them, which the capture
 * script checks (`wake`). A page that would wait is `idle` when the plan
 * offers tools to a browser's agent, which only the runtime registers
 * (`exact_runner::activation::offers_tools`). */
function infer(out) {
  const { waits: kinds, kept, tools } = out.activation;
  const on = [...out.root.matchAll(/ data-exact-on="([^"]*)"/g)].flatMap(m => m[1].split(' '));
  const waits = !kept && !out.pending.length && !out.outstanding && !out.continuing && !out.open.length && !out.due && !out.zoned && on.every(k => kinds.includes(k));
  return waits ? (tools ? 'idle' : 'interaction') : 'eager';
}

/** The renderer for one built dist: its server bundle compiled once. */
/** The answers a waiting page names rather than holds (LLP 1048.007 D10), by their hash: kept for the reader's first
 * act, most recently made or asked last, within 512 checkpoints and 64 MB. A checkpoint no longer kept is a 404, and
 * the runtime then builds the page afresh. One store for the process, whichever build made them. */
const Deferred = new Map();
let deferredBytes = 0;
const deferAnswers = checkpoint => {
  const hash = createHash('sha256').update(checkpoint).digest('hex').slice(0, 32);
  if (Deferred.has(hash)) Deferred.delete(hash); else deferredBytes += checkpoint.length;
  Deferred.set(hash, checkpoint);
  while (Deferred.size > 512 || deferredBytes > 64 << 20) { const [k, v] = Deferred.entries().next().value; Deferred.delete(k); deferredBytes -= v.length; }
  return hash;
};
/** The checkpoint a page named by `hash`, or undefined. */
export function deferredAnswers(hash) {
  const checkpoint = Deferred.get(hash);
  if (checkpoint !== undefined) { Deferred.delete(hash); Deferred.set(hash, checkpoint); }
  return checkpoint;
}
/** `/.exact/checkpoint/<hash>.json`'s hash, or null. */
export const deferredPath = path => /^\/\.exact\/checkpoint\/([0-9a-f]{32})\.json$/.exec(path)?.[1] ?? null;

/** A render's page at `location`: a path with its query, or an absolute HTTP(S) URL, parsed once. Only a complete URL
 * from the embedder names the page's origin (`url`, the render's `document.URL`, against which a relative fetch
 * resolves, admission.js `fetchURL`); a request target, even one that begins with two slashes, gives only its path
 * and query. `location` is the realm's `location`, its origin the page's, so a host asset's fetch is the page's own. */
export function pageAt(location) {
  const explicit = URL.canParse(location) ? new URL(location) : null;
  if (explicit && explicit.protocol !== 'http:' && explicit.protocol !== 'https:')
    throw new TypeError(`a render takes a page path or an absolute HTTP(S) URL, not ${explicit.protocol}`);
  // (joined to the stand-in origin, never parsed as a reference: `//evil.test/live` is that path, not host `evil.test`)
  const page = explicit ?? new URL(`http://render.invalid${location.startsWith('/') ? '' : '/'}${location}`);
  const at = new URL(`${explicit ? explicit.origin : 'http://render.invalid'}${page.pathname}${page.search}`);
  return { url: explicit ? at.href : undefined, location: { pathname: at.pathname, search: at.search, href: at.href, origin: at.origin } };
}
/** The addresses `host` resolves to here: admission.js checks them before it sends, and the request connects to them
 * and to no other (pinned-fetch.mjs). */
export const resolveHost = host => lookup(host, { all: true, verbatim: true }).then(list => list.map(a => a.address));
/** `read(path)`: a file of the build by its path in it, the bytes (`sitePages` binds it to one generation); `generation`:
 * the generation each composed head names in its base (generations.mjs `withGenerationBase`); `addresses(host)`: the
 * addresses a fetch's host resolves to (`resolveHost`); `connect(input, init)`: a request as it goes out, to the
 * addresses its admission checked where `init` names them (pinned-fetch.mjs `renderFetch`). */
export function renderer(dist, { closed = false, read = path => readFileSync(resolve(dist, path)), generation = null, addresses = resolveHost, connect = renderFetch } = {}) {
  const script = new vm.Script(read('.gen/server.js').toString('utf8'), { filename: 'server.js' });
  const entryUrl = pathToFileURL(resolve(dist, 'app.js')).href;
  let shell;
  try { shell = read('shell.html').toString('utf8'); } catch (error) { if (error.code !== 'ENOENT') throw error; shell = read('index.html').toString('utf8'); }
  const capture = readFileSync(new URL('./capture.js', import.meta.url), 'utf8').trim();
  // A dist file once; a wasm compiled once, instantiated per render.
  const cache = new Map();
  const files = p => { let v = cache.get(p); if (!v) { v = read(p.replace(/^\.?\//, '')); if (p.endsWith('.wasm')) v = new WebAssembly.Module(v); cache.set(p, v); } return v; };
  // Every render's fetches share one HTTP cache, for as long as each answer's headers allow (http-cache.mjs), in front
  // of a request connected to the addresses its admission checked (pinned-fetch.mjs).
  const fetched = closed ? () => Promise.reject(new Error('network data is unavailable during Markdown compilation')) : cachingFetch(connect);
  const name = unesc(/<title>([^<]*)<\/title>/.exec(shell)?.[1] ?? '');
  // The head's fields a crawler reads after the title and viewport, as page.rs `page_head` writes them.
  const crawled = (out, location) => {
    const meta = (key, n, v) => `<meta ${key}="${n}" content="${esc(v)}">`, title = out.title ?? name;
    const canonical = out.canonical ? crawlable(out.canonical, out.origin) : null, image = out.image ? crawlable(out.image, out.origin) : null;
    const url = canonical ?? (out.origin ? crawlable(location, out.origin) : null);
    return (out.description ? meta('name', 'description', out.description) : '') + (out.robots ? meta('name', 'robots', out.robots) : '')
      + (canonical ? `<link rel="canonical" href="${esc(canonical)}">` : '')
      + meta('property', 'og:type', 'website') + meta('property', 'og:site_name', name) + meta('property', 'og:title', title)
      + (out.description ? meta('property', 'og:description', out.description) : '') + (url ? meta('property', 'og:url', url) : '')
      + (image ? meta('property', 'og:image', image) : '')
      + meta('name', 'twitter:card', image ? 'summary_large_image' : 'summary') + meta('name', 'twitter:title', title)
      + (out.description ? meta('name', 'twitter:description', out.description) : '') + (image ? meta('name', 'twitter:image', image) : '');
  };
  // The shell's places, as page.rs `head_js`/`body_js` compose them: what
  // comes before anything the render decides (the head a server flushes as
  // a request arrives), then the head's fields, the document and its
  // checkpoint.
  // The root carries what the build wrote on it: `data-audio-session` (LLP 1096 D7). The root, the entry and the
  // sheet are found in `seen`, outside every script element.
  const seen = blanked(shell), { ROOT, entry, entryEnd } = shellPlaces(seen);
  const title = shell.indexOf('<title>'), stop = shell.indexOf('>\n', shell.indexOf('<meta name="viewport"', title)) + 2;
  const root = ROOT?.index ?? -1, rootAttrs = ROOT?.[1] ?? '';
  // The build's preloads are before its sheet; after it, `host.web.head`'s entries are the app's, left as written.
  const sheetAt = seen.indexOf('<style>', stop), early = sheetAt < 0 || sheetAt > root ? root : sheetAt;
  const viewportMeta = esc(/<meta name="viewport" content="([^"]*)"/.exec(shell)?.[1] ?? 'width=device-width, initial-scale=1');
  // A page's `lang` and `dir` are the strings table the render resolved (LLP 1060 D4: `__start`'s `language`); with no
  // table, the shell's `lang`, which the build wrote from the manifest's (LLP 1115.000 D4.6), and `ltr` (page.rs `lang_attr`).
  const shellLang = /<html[^>]* lang="([^"]*)"/.exec(shell)?.[1] || 'en-US';
  const htmlTag = language => language ? `<html lang="${esc(language[0])}" dir="${language[1]}">` : `<html lang="${shellLang}" dir="ltr">`;
  // A fixed `userInterfaceStyle` (the shell's `<meta name="color-scheme">`, look.mjs) is the system scheme a page renders in.
  const fixedScheme = /<meta name="color-scheme" content="(light|dark)">/.exec(seen)?.[1];
  // The shell's sheet as rules, when the build analyzed it: a page then carries only those its document can match, after
  // its render, and the head sent before the render carries none (page-style.mjs, LLP 1048.007 D4).
  let rules = null;
  try { rules = JSON.parse(read('.gen/page-style.json').toString('utf8')); } catch (error) { if (error.code !== 'ENOENT') throw error; }
  const sheet = rules ? /<style>[\s\S]*?<\/style>\n?/ : /(?!)/;
  const rebase = head => generation ? withGenerationBase(head, generation) : head;
  // A rendered page paints without the runtime, which only adopts it, so its preloads are low priority (page.rs `push_low`).
  const headOf = (preload, language) => rebase(shell.slice(0, title).replace(/<html[^>]*>/, () => htmlTag(language)) + `<script>${capture}</script>\n`
    + shell.slice(stop, early).replace(/(<link rel="modulepreload" href="[^"]*")>\n/g, preload ? '$1 fetchpriority="low">\n' : '')
    + shell.slice(early, root).replace(sheet, ''));
  const preloads = (shell.slice(stop, early).match(/<link rel="modulepreload" href="[^"]*">\n/g) ?? []).map(l => l.replace('>', ' fetchpriority="low">')).join('');
  // A realm for one render: a document, a context with the server bundle run in it, and its location, which `begin`
  // fills in. Nothing has run in it but the bundle's own loading, so making it ahead takes that off a request's path
  // and every render still has a realm of its own (LLP 1048.000 D10, as the render host's `make_realm`).
  const realm = () => {
    const document = createDocument(shell);
    // The bake's page facts (runner/src/page.rs): visible, online, focused, no share sheet or pickers. The
    // base is the shell's `<base href="/">`, against which the runtime checks that a link navigates (rt.js `navigable`).
    Object.assign(document, { visibilityState: 'visible', hasFocus: () => true, baseURI: 'http://render.invalid/' });
    const location = { pathname: '/', search: '', href: 'http://render.invalid/', origin: 'http://render.invalid' };
    // What the render read that another render may not read alike: how long its answers stay fresh for any reader
    // (http-cache.mjs `FRESH`), and whether a source drew a random number (its only other reading the clock and
    // `Math.random` refuse, ts-fetch.js) — so how long its page may be given again (`keep`), and whether it may be
    // shared at all (`drew`).
    const read = { fresh: Infinity, random: false }, prefers = new Set();
    const noted = response => { read.fresh = Math.min(read.fresh, response?.[FRESH] ?? 0); return response; };
    // A call the platform refuses drew nothing
    const drew = f => (...args) => { const drawn = f(...args); read.random = true; return drawn; };
    // The `crypto.subtle` calls that draw nothing (LLP 1069.005 D2): hashing; reading, writing, checking, decrypting and
    // deriving; and the signatures, encryptions and key wraps of algorithms that take no random input. Every other call
    // that succeeds drew, an algorithm a newer platform adds included.
    const pure = ['digest', 'importKey', 'exportKey', 'getPublicKey', 'verify', 'decrypt', 'unwrapKey', 'deriveBits', 'deriveKey', 'decapsulateBits', 'decapsulateKey'];
    const encrypts = ['AES-CTR', 'AES-CBC', 'AES-GCM', 'AES-OCB', 'CHACHA20-POLY1305'];
    const deterministic = { sign: ['HMAC', 'RSASSA-PKCS1-V1_5', 'ED25519', 'ED448'], encrypt: encrypts, wrapKey: [...encrypts, 'AES-KW'] };
    const salted = (name, a) => {
      if (pure.includes(name)) return false;
      const given = a[name === 'wrapKey' ? 3 : 0], algorithm = String(typeof given === 'string' ? given : given?.name).toUpperCase();
      // A PSS signature with no salt takes no random input (RFC 8017 §9.1.1); its length truncates, as WebIDL converts it
      if (name === 'sign' && algorithm === 'RSA-PSS' && Math.trunc(Number(given?.saltLength)) === 0) return false;
      return !(Object.hasOwn(deterministic, name) && deterministic[name].includes(algorithm));
    };
    // `SubtleCrypto`'s own operations, the calls `salted` judges; what it inherits, such as `toString`, passes through
    const operations = new Set(Object.getOwnPropertyNames(SubtleCrypto.prototype).filter(name => name !== 'constructor'));
    const owner = new AbortController(), timers = new Set(), errors = [];
    let disposed = false;
    const dispose = () => { disposed = true; owner.abort(); for (const timer of timers) clearTimeout(timer); timers.clear(); };
    const failedCallback = error => { if (!disposed) errors.push(`callback: ${error?.message ?? error}`); };
    const callback = (fn, ...args) => {
      if (disposed) return;
      try {
        const result = fn(...args);
        if (result?.then) Promise.resolve(result).catch(failedCallback);
      } catch (error) { failedCallback(error); }
    };
    const later = (fn, ms, ...args) => {
      if (disposed) return 0;
      const id = setTimeout(() => { timers.delete(id); callback(fn, ...args); }, ms);
      timers.add(id); return id;
    };
    const stopTimer = id => { timers.delete(id); clearTimeout(id); };
    const fetchOwned = (input, init) => {
      if (disposed) return Promise.reject(owner.signal.reason);
      const given = init?.signal, signal = given === undefined && input instanceof Request ? input.signal : given;
      return fetched(input, { ...init, signal: signal ? AbortSignal.any([owner.signal, signal]) : owner.signal })
        .then(noted, error => { read.fresh = 0; throw error; });
    };
    // No code from a string, by any route (a function's own `constructor` too): as on Hermes, and as the page under
    // the render server's CSP, which admits no `'unsafe-eval'`. The module's `Function` and `eval` throw Hermes's
    // error (ts-fetch.js); what reaches the realm's own throws its EvalError.
    const ctx = vm.createContext({
      document, location,
      // The locale a runner has before a host reports the reader's (runner/src/time.rs), as `exactTime` answers in a
      // render: the page is not the reader's, and its strings read the base (rt.js `locale`).
      navigator: { onLine: true, language: 'en-US' },
      getComputedStyle: el => ({ fontSize: '16px', visibility: document.visibilityOf(el) }), devicePixelRatio: 1,
      history: { replaceState() {}, pushState() {}, go() {} }, localStorage: { length: 0, key() {}, getItem() { return null; } },
      addEventListener() {}, removeEventListener() {}, requestAnimationFrame: () => 0,
      // No reader's device facts: use runner/src/viewport.rs's default size and media bits.
      // The reader's viewport as its request tells it (`viewportOf`), set by `begin`; else runner/src/viewport.rs's default.
      innerWidth: 390, innerHeight: 844,
      matchMedia: media => ({ media, matches: prefers.has(media.replace(/\s+/g, '')), addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }),
      setTimeout: later, clearTimeout: stopTimer, queueMicrotask: fn => queueMicrotask(() => callback(fn)),
      performance, console, Request, Response, Headers, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, AbortSignal,
      ReadableStream, WritableStream, TransformStream, CountQueuingStrategy, ByteLengthQueuingStrategy, CompressionStream, DecompressionStream,
      fetch: fetchOwned,
      crypto: { subtle: new Proxy(crypto.subtle, { get: (subtle, name) => !operations.has(name) ? Reflect.get(subtle, name) : (...a) => {
        const made = subtle[name](...a);
        return salted(name, a) ? made.then(result => { read.random = true; return result; }) : made;
      } }), getRandomValues: view => { const filled = crypto.getRandomValues(view); if (filled.byteLength > 0) read.random = true; return filled; },
      randomUUID: drew(() => crypto.randomUUID()) },
      WebAssembly, atob, btoa, Event: class {}, CustomEvent: class {}, __exactRender: true, __files: files,
      __exactEntryUrl: entryUrl,
      // A draw a Rust module reports (rust-data.js)
      __exactDrew: () => { read.random = true; },
      ...(closed ? { __exactMarkdown: new Map() } : {}),
      __exactMarkdownBuilt: JSON.parse(builtMarkdown(shell, seen)),
    }, { codeGeneration: { strings: false } });
    ctx.globalThis = ctx; ctx.self = ctx;
    // (read once by admission.js as it loads; never replaced by the realm's code)
    Object.defineProperty(ctx, '__exactAddresses', { value: addresses, writable: false, configurable: false, enumerable: false });
    if (!process.listeners('unhandledRejection').includes(unhandledRejection)) process.on('unhandledRejection', unhandledRejection);
    for (const prototype of realmPrototypes.runInContext(ctx)) rejectionOwners.set(prototype, failedCallback);
    utcIntl.runInContext(ctx);
    try { script.runInContext(ctx); } catch (error) { dispose(); throw error; }
    // What loading the bundle read is every render's alike.
    Object.assign(read, { fresh: Infinity, random: false });
    return { ctx, location, read, prefers, dispose, errors };
  };
  // The next render's realm, made once the last render is done and nothing waits (`render.ahead` false turns it off).
  let ahead = null, making = false;
  const makeAhead = () => {
    if (ahead || making || render.ahead === false) return;
    making = true;
    setImmediate(() => { making = false; if (!ahead && render.ahead !== false) ahead = realm(); });
  };
  /** Begin at the page's boot state; `finish` settles its data and composes the document. */
  async function begin(location, viewport = PAGE) {
    const page = pageAt(location), url = page.location;
    const made = ahead ?? realm();
    ahead = null;
    const { ctx, read } = made;
    Object.assign(made.location, url);
    ctx.document.URL = page.url;
    Object.assign(made.ctx, { innerWidth: viewport.width, innerHeight: viewport.height });
    made.prefers.clear();
    for (const [on, query] of [[fixedScheme ? fixedScheme === 'dark' : viewport.dark, '(prefers-color-scheme:dark)'], [viewport.reducedMotion, '(prefers-reduced-motion:reduce)'], [viewport.reducedTransparency, '(prefers-reduced-transparency:reduce)']]) if (on) made.prefers.add(query);
    let info;
    try { info = await ctx.__start(); } catch (error) { made.dispose(); throw error; }
    // The capture script imports the entry by the policy; an interaction
    // page drops the head's modulepreloads, and an undeclared one adds them
    // after its head once its render chose `eager` (page.rs `head_js`).
    const head = headOf(info.activate !== 'interaction' && info.activate !== 'inferred', info.language);
    return { ...info, location, head, dispose: made.dispose, async finish(deadline = DEADLINE) {
      try {
        const out = await ctx.__render(deadline, info.canSetStatus !== false);
        out.failed = [...(out.failed ?? []), ...made.errors];
        const activate = info.activate === 'inferred' ? infer(out) : info.activate;
        const late = info.activate === 'inferred' && activate !== 'interaction' ? preloads : '';
        const wake = activate === 'interaction' && out.wake.length ? ` data-wake="${esc(JSON.stringify(out.wake))}"` : '';
        const fields = `<title>${esc(out.title ?? name)}</title><meta name="viewport" content="${viewportMeta}">${crawled(out, url.pathname + url.search)}`;
        const revalidate = info.activate !== 'never' && (out.outstanding || out.continuing);
        const checkpoint = `{"location":${JSON.stringify(url.pathname + url.search)},"time":${JSON.stringify(out.time)},"logic":null,"answers":${out.answers},"pending":${JSON.stringify(out.pending)}${out.open.length ? `,"open":${JSON.stringify(out.open)}` : ''}${out.readers.length ? `,"readers":${JSON.stringify(out.readers)}` : ''}${revalidate ? ',"revalidate":true' : ''}}`;
        const digest = createHash('sha256').update(out.root).digest('hex').slice(0, 16);
        const style = rules ? `<style data-exact-page>${select(rules, tokens(out.root + shell.slice(root)))}</style>\n` : '';
        // A page made per request that waits for the reader names its answers past 1 KB rather than holding them: they
        // are needed only once the reader acts, and the capture script fetches them with the runtime (LLP 1048.007 D10).
        const deferred = activate === 'interaction' && (info.policy === 'request' || info.policy === 'cached') && checkpoint.length > 1024;
        const src = deferred ? ` data-src="/.exact/checkpoint/${deferAnswers(checkpoint)}.json"` : '';
        const body = late => `${fields}\n${late}${style}${out.hero}<div id="exact-root"${rootAttrs}>${out.root}</div>${shell.slice(root + ROOT[0].length, entry)}`
          + `<script type="application/vnd.exact.checkpoint" data-digest="${digest}" data-activate="${activate}"${wake}${src}>${deferred ? '' : checkpoint.replace(/</g, '\\u003c')}</script>${shell.slice(entryEnd)}`;
        // A complete page marks html and names the preloads in its head; a streamed head has gone already, so the rest
        // marks it before the body and names them after the head's fields, as page.rs does.
        const whole = late ? headOf(true, info.language) : head;
        // The canvas a bound root background gave the html element (canvas.rs).
        const canvas = ctx.document.documentElement.style.getPropertyValue('--exact-root-background');
        const htmlAttrs = (out.scrollDocument ? 'data-scrolldocument ' : '') + (canvas ? `style="--exact-root-background:${esc(canvas)}" ` : '');
        const markedHead = htmlAttrs ? whole.replace('<html ', `<html ${htmlAttrs}`) : whole;
        const mark = [out.scrollDocument && 'document.documentElement.setAttribute("data-scrolldocument","")',
          canvas && `document.documentElement.style.setProperty("--exact-root-background",${JSON.stringify(canvas).replace(/</g, '\\u003c')})`].filter(Boolean).join(';');
        const marked = mark ? `<script>${mark}</script>\n` : '';
        makeAhead();
        // The HTTP status, as the render host gives it (lib.rs `Rendered::status`, LLP 1048.000 D11): a location the router
        // sends to its notfound route is 404, or 410 if its head says so; a render at its deadline 503; else the head's own.
        // Settled when no work was left in flight, whatever is still pending (lib.rs `Settled::Complete`).
        const refused = out.refused, settled = !out.outstanding;
        const status = info.notfound ? (out.status === 410 ? 410 : 404) : !settled ? 503 : out.status ?? 200;
        // A page made only of answers any reader may still be given (one at least), by a render that drew nothing at
        // random and read no clock or reader's device (the plan's `kept`), from TypeScript sources alone, is the page
        // another render would make until the first of those answers goes stale: it may be given again until then, for
        // at most 60 s (LLP 1048.007 D8).
        const keep = status === 200 && settled && !out.failed?.length && out.activation?.kept === false && !out.rust && !read.random && read.fresh > 0 && read.fresh < Infinity ? Math.min(read.fresh, 60000) : 0;
        return { html: markedHead + body(''), rest: marked + body(late), status, settled, failed: out.failed ?? [], refused, render: out.render, location, policy: info.policy, activate, keep, drew: read.random, robots: out.robots, origin: out.origin };
      } finally { made.dispose(); }
    } };
  }
  const render = async (location, deadline = DEADLINE) => (await begin(location)).finish(deadline);
  render.begin = begin;
  render.pages = async ({ name, pattern, source, args }, deadline = DEADLINE) => {
    let made, timer;
    try {
      made = realm();
      const expired = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error("it didn't answer before the deadline")), deadline); });
      const locations = await Promise.race([made.ctx.__pages(pattern, source, args, deadline), expired]);
      return locations.map(location => ({ location, notfound: false }));
    } catch (error) {
      throw new Error(`route \`${name}\`'s pages (${source}): ${error?.message ?? error}`);
    } finally { clearTimeout(timer); made?.dispose(); }
  };
  render.markdown = async () => {
    const { ctx } = realm();
    await ctx.__start();
    return ctx.__markdown();
  };
  return render;
}

const refusedLine = ([name, api]) => `resource ${name} is pending: a page rendered on the server has no storage (${api}); the reader's page asks it`;

/** A page per request for one built dist, as the Rust render server sends it (host/render/src/serve.rs, stream.rs):
 * `page(location, header)`, where `header(name)` reads a request header, answers `{ status, headers, body }`, the body
 * a string, bytes, or a ReadableStream of bytes. A `cached` route's page is kept at the origin for its public lifetime
 * (60 s, 64 locations); brotli (quality 5) when the reader takes it. A navigation whose page can declare a status waits
 * for the render; others get the head at once. `serve` answers with it, through `sitePages`. */
// runner/src/viewport.rs's page viewport, and a desktop's that sends no width (host/render/src/viewport.rs `DESKTOP`).
const PAGE = { width: 390, height: 844 }, DESKTOP = { width: 1280, height: 800 };
/** The viewport a request is rendered at, as the render host chooses it (LLP 1048.006 D2, viewport.rs `Hints`): its client
 * hints, else the class its user agent names — a desktop browser's 1280×800, a phone's or a client that says nothing the
 * page viewport. */
export function viewportOf(header) {
  const get = name => header(name)?.trim().replace(/^"|"$/g, '');
  const size = v => { const n = Number(v); return v && n >= 100 && n <= 10000 ? n : null; };
  const ua = get('user-agent'), phoneUA = ua?.startsWith('Mozilla/') ? /Mobi|Android|iPhone|iPod/.test(ua) : null, said = get('sec-ch-ua-mobile');
  const mobile = said === '?1' || phoneUA === true ? true : said === '?0' || phoneUA === false ? false : null;
  const at = mobile === false ? DESKTOP : PAGE;
  return { width: size(get('sec-ch-viewport-width') ?? get('viewport-width')) ?? at.width, height: size(get('sec-ch-viewport-height')) ?? at.height,
    dark: get('sec-ch-prefers-color-scheme') === 'dark', reducedMotion: get('sec-ch-prefers-reduced-motion') === 'reduce', reducedTransparency: get('sec-ch-prefers-reduced-transparency') === 'reduce' };
}
// What a page laid out by the viewport asks for and varies by (LLP 1048.006 D3).
const HINTS = 'Sec-CH-Viewport-Width, Sec-CH-Viewport-Height, Sec-CH-Prefers-Color-Scheme, Sec-CH-Prefers-Reduced-Motion, Sec-CH-Prefers-Reduced-Transparency';

export function pageServer(dist, render = renderer(dist), log = console.log) {
  const cache = new Map();
  // Whether the plan reads the viewport, from its first render: then a page asks for the hints and varies by them.
  let reads = false;
  const brotli = header => /\bbr\b/.test(header('accept-encoding') ?? '');
  const varies = extra => ({ vary: `Accept-Encoding${reads ? `, ${HINTS}, Sec-CH-UA-Mobile, User-Agent` : ''}`, ...(reads ? { 'accept-ch': HINTS } : {}), ...extra });
  const send = (header, html, status, cacheControl) => {
    const headers = varies({ 'content-type': 'text/html; charset=utf-8', 'cache-control': cacheControl, ...(status === 503 ? { 'retry-after': '1' } : {}) });
    if (!brotli(header)) return { status, headers, body: html };
    headers['content-encoding'] = 'br';
    return { status, headers, body: brotliCompressSync(html, { params: { [constants.BROTLI_PARAM_QUALITY]: 5 } }) };
  };
  const shared = page => page.policy === 'cached' && !page.drew;
  return async function page(location, header) {
    // Laid out for the reader's viewport (LLP 1048.006), and kept per viewport.
    const viewport = viewportOf(header), key = `${location} ${JSON.stringify(viewport)}`;
    const t = performance.now(), hit = cache.get(key);
    const asked = directives(header('cache-control')), revalidate = asked.has('no-cache') || asked.has('no-store') || Number(asked.get('max-age')) === 0;
    if (hit && hit.until > Date.now() && !revalidate) return send(header, hit.html, hit.status, hit.cacheControl);
    const begun = await render.begin(location, viewport);
    reads = !!begun.readsViewport;
    const keep = page => {
      // Keep a `cached` route's page 60 s and share it, unless its render drew randomness: a draw is the device's (LLP
      // 1069.005 D2), and a shared page gives every reader the same one. Keep a `request` route's page as long as what
      // it was made of (`keep`). Keep nothing for a request that asks no cache to store its response (RFC 9111
      // §5.2.1.5), as the render host does.
      const ms = page.status !== 200 || asked.has('no-store') ? 0 : shared(page) ? 60000 : page.policy === 'request' ? page.keep : 0;
      if (ms > 0) { if (cache.size >= 64) cache.delete(cache.keys().next().value); cache.set(key, { html: page.html, status: page.status, until: Date.now() + ms, cacheControl: shared(page) ? 'public, max-age=0, s-maxage=60' : 'no-store' }); }
      log(`render ${page.location} ${page.status} ${(performance.now() - t).toFixed(1)}ms bytes=${page.html.length}${page.flushed ? ' flushed' : ''}`);
      for (const failure of page.failed) log(`  ${page.location}: resource ${failure}`);
      for (const refused of page.refused) log(`  ${page.location}: ${refusedLine(refused)}`);
    };
    // A browser's navigation gets the head now and the rest after the
    // render (host/render/src/stream.rs): a 200, `private, no-cache`; the
    // not-found page and a page that can declare a status wait for the render.
    if (header('sec-fetch-dest') === 'document' && !begun.notfound && begun.canSetStatus === false) {
      const br = brotli(header);
      let z;
      const body = new ReadableStream({ async start(out) {
        z = br && createBrotliCompress({ params: { [constants.BROTLI_PARAM_QUALITY]: 5 } });
        // A reader that went away closes the stream under us: its bytes go nowhere.
        if (z) z.on('data', d => { try { out.enqueue(d); } catch {} });
        const put = text => new Promise(ok => { if (!z) { out.enqueue(new TextEncoder().encode(text)); ok(); } else { z.write(text); z.flush(constants.BROTLI_OPERATION_FLUSH, ok); } });
        await put(begun.head);
        const page = await begun.finish().catch(e => ({ error: e }));
        await put(page.error ? "<title>Unavailable</title>\n<p>This page couldn't be rendered.</p>\n" : page.rest);
        if (z) await new Promise(ok => { z.on('end', ok); z.end(); });
        try { out.close(); } catch {}
        if (page.error) log(`render ${location} 500 ${page.error.message}`); else keep({ ...page, flushed: true });
      }, cancel() { z?.destroy?.(); } });
      const headers = varies({ 'content-type': 'text/html; charset=utf-8', 'cache-control': begun.policy === 'request' ? 'no-store' : 'private, no-cache' });
      if (br) headers['content-encoding'] = 'br';
      return { status: 200, headers, body };
    }
    const page = await begun.finish();
    keep(page);
    return send(header, page.html, page.status, shared(page) && page.status === 200 ? 'public, max-age=0, s-maxage=60' : 'no-store');
  };
}

/** `serve`'s pages for the JS-target build at `dist`: `(id, location, header)`, the page for `location` rendered from
 * build generation `id` (servedFile's), its base that generation's. Every file the renderer reads, as it is made or
 * during a render, is read from wherever that generation is at that moment (`dist`, or `<dist>.gen/<id>` once another
 * replaced it), so a navigation's head can go before the render and the page is still one build's. Between a swap's
 * two renames the generation is in neither place: a read waits while the swap holds `dist.lock`, up to a second, and
 * the page is then a 503. Null for a build with no server bundle (`--render none`), or a generation no longer kept,
 * whose `render=request` and `cached` routes are then served their shell. */
export function sitePages(dist, { pageServer: makeServer = (read, id) => pageServer(dist, renderer(dist, { read, generation: id })) } = {}) {
  const swapping = () => lockHeld(dist + '.lock');
  const identity = tree => { try { const st = statSync(tree); return st.dev + ':' + st.ino; } catch { return null; } };
  const treeOf = id => generationOf(dist) === id ? dist : resolve(dist + '.gen', id);
  // `op(tree)` on generation `id`'s tree: its answer when that tree was the generation's from before it to after it.
  // Synchronous, as the renderer's reads are; the wait is only for a swap's renames.
  const inGeneration = (id, op) => {
    if (!id) return op(dist);
    for (const end = Date.now() + 1000; ;) {
      const tree = treeOf(id), before = identity(tree);
      let value, error = null;
      try { value = op(tree); } catch (e) { error = e; }
      if (before && generationOf(tree) === id && identity(tree) === before) { if (error) throw error; return value; }
      // Moved, or replaced by the same bytes: asked again where it is now. A swap moves a generation once.
      if (treeOf(id) !== tree || (generationOf(tree) === id && identity(tree) !== before)) continue;
      if (!swapping()) throw Object.assign(new Error(`build generation ${id} is no longer kept`), { gone: true });
      if (Date.now() >= end) throw Object.assign(new Error('the build is being replaced'), { busy: true });
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 10);
    }
  };
  const servers = new Map(); // generation -> its page server, a `cached` route's pages kept in it
  const serverOf = id => {
    if (!servers.has(id)) {
      const read = path => inGeneration(id, tree => readFileSync(resolve(tree, path)));
      const server = inGeneration(id, tree => existsSync(resolve(tree, '.gen/server.js'))) ? makeServer(read, id) : null;
      if (servers.size >= 8) servers.delete(servers.keys().next().value);
      servers.set(id, server);
    }
    return servers.get(id);
  };
  const pages = async (id, location, header) => {
    // Uncompressed (no `accept-encoding`): `serve` compresses what it sends. Laid out for the viewport the request
    // tells (`viewportOf`, LLP 1048.006), and a navigation's head sent before the render (`sec-fetch-dest`).
    const asked = name => name === 'cache-control' || name === 'user-agent' || name === 'sec-fetch-dest' || name.startsWith('sec-ch-') || name === 'viewport-width' ? header(name) : undefined;
    try {
      const render = serverOf(id ?? null), page = render && await render(location, asked);
      if (!page) return null;
      const { status, headers, body } = page;
      const sent = { status, cacheControl: headers['cache-control'], vary: headers.vary, acceptCH: headers['accept-ch'], retryAfter: headers['retry-after'] };
      return body instanceof ReadableStream ? { ...sent, stream: body } : { ...sent, html: Buffer.from(body).toString('utf8') };
    } catch (error) {
      if (error.gone) return null;
      if (error.busy) return { status: 503, cacheControl: 'no-store', retryAfter: '1', html: 'The build is being replaced; retry this page.\n' };
      throw error;
    }
  };
  pages.answers = path => {
    const hash = deferredPath(path);
    if (!hash) return null;
    const body = deferredAnswers(hash);
    return body === undefined ? { status: 404, body: "These answers are no longer kept; the page builds itself afresh.\n" } : { status: 200, body };
  };
  return pages;
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const dist = resolve(args[0]);
  const opt = (n, d) => { const i = args.indexOf(n); return i < 0 ? d : args[i + 1]; };
  if (args.includes('--serve')) {
    const port = Number(opt('--port', 8830));
    const { serve } = await import('../web/serve.mjs');
    process.exitCode = await serve([dist, '--port', String(port), '--loopback'], { js: true, sitePages });
  } else {
    const render = renderer(dist);
    if (args.includes('--build')) {
      const listed = JSON.parse(readFileSync(resolve(dist, '.gen/pages.json'), 'utf8')), pages = [], docs = [];
      render.ahead = false;
      for (const route of listed) {
        const locations = route.source ? await render.pages(route) : [route];
        for (const page of locations) pages.push(page);
      }
      const routes = JSON.parse(readFileSync(resolve(dist, 'routes.json'), 'utf8')).routes;
      const files = buildPageFiles(dist, pages, routes);
      let origin = null;
      for (const [i, p] of pages.entries()) {
        const page = await render(p.location);
        docs.push({ location: canonical(p.location), notfound: p.notfound, status: page.status, robots: page.robots });
        origin ??= page.origin;
        const file = files[i];
        mkdirSync(dirname(resolve(dist, file)), { recursive: true });
        writeFileSync(resolve(dist, file), page.html);
        console.log(`${p.location} → ${file} (${page.html.length} B${page.settled ? '' : ', at the deadline'})`);
        for (const failure of page.failed) console.log(`  ${p.location}: resource ${failure}`);
        for (const refused of page.refused) console.log(`  ${p.location}: ${refusedLine(refused)}`);
      }
      writeCrawlerFiles(dist, docs, origin, routes);
    } else for (const location of args.slice(1)) {
      const page = await render(location);
      for (const failure of page.failed) console.error(`${location}: resource ${failure}`);
      process.stdout.write(page.html);
    }
  }
}
