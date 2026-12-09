import { beforeAll, expect, test } from 'bun:test';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { hostFixtureFile } from '../web/tests/glue-fixture.mjs';
import { seededModule } from '../web/tests/seeded-module.mjs';
import { webCompiler } from './module.mjs';
import { pageAt as renderPageAt } from './render.mjs';

let pageAt = renderPageAt;

// A data fetch's relative URL resolves against the page before its grants are checked (admission.js `fetchTarget`,
// `fetchURL`): in a browser against the page's own URL, never the document's base (the build's `<base href="/">` or a
// generation's), and in a render against the page URL its embedder gave (render.mjs `pageAt`), whose realm `location`
// is that page's; with no page origin it is refused with its fix, and no refusal repeats the URL. A render admits each
// redirect hop before it is sent (LLP 1172.000 E18). admission.js runs as a build lays it out, over the network the
// test stands in for, which it captures as it loads; the grants are the compiler's.
const ROOT = resolve(import.meta.dir, '../..');
const seededRender = edits => seededModule(resolve(ROOT, 'host/web-js/render.mjs'), edits);

let GRANTS;
beforeAll(() => {
  GRANTS = Object.fromEntries(['https://app.test', 'https://other.test', 'https://site.test'].map(origin => [origin, grantSet(`net.fetch ${origin}`)]));
  GRANTS.both = grantSet('net.fetch https://site.test\nnet.fetch https://cdn.test');
  GRANTS.named = grantSet('net.fetch https://site.test\nnet.fetch https://169.254.7.7');
}, 600_000);
function grantSet(text) {
  const { cmd, pre = [], env } = webCompiler();
  if (cmd === 'cargo') throw new Error('build the compiler first: cargo build -p exact-web-js');
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-relative-grants-')), file = resolve(dir, 'grants');
  try {
    writeFileSync(file, text);
    const run = spawnSync(cmd, [...pre, 'normalize-grants', file], { env: env ?? process.env, cwd: ROOT, encoding: 'utf8' });
    if (run.status !== 0) throw new Error(run.stderr);
    return JSON.parse(run.stdout);
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

async function admission(edit = [], grants = null) {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-relative-fetch-'));
  for (const name of ['grant-admission.js', 'faults.js', 'address-space.js', 'navigation.js', 'storage-environment.js', 'http-body.js'])
    writeFileSync(resolve(dir, name), hostFixtureFile(resolve(ROOT, 'host/web', name)));
  let source = readFileSync(resolve(ROOT, 'host/web-js/admission.js'), 'utf8').replaceAll("'../web/", "'./");
  for (const [from, to] of edit) {
    const parts = source.split(from);
    if (parts.length !== 2) throw new Error(`seed anchor must match once: ${from}`);
    source = parts.join(to);
  }
  writeFileSync(resolve(dir, 'admission.js'), source);
  writeFileSync(resolve(dir, 'rt.js'), 'export const clock={agent:false,now:0},journal=[],inflight={n:0};export const Origin={now:()=>"app"};\n');
  writeFileSync(resolve(dir, 'rt-link.js'), "import * as rt from './rt.js'; export { rt };\n");
  writeFileSync(resolve(dir, 'ts-fetch.js'), readFileSync(resolve(ROOT, 'host/web-js/ts-fetch.js')));
  writeFileSync(resolve(dir, 'admission-data.js'), `import { createGrantSet } from './admission.js'; export const tsGrantSet = createGrantSet(${JSON.stringify(grants)});\n`);
  const at = name => pathToFileURL(resolve(dir, name)).href;
  const tsf = await import(at('ts-fetch.js'));
  Object.assign(tsf.answering, { loose() {}, heldReply() {} });
  return { dir, module: await import(at('admission.js')), tsf };
}

// The stand-in network: a redirect named here is followed unseen where a request asks `follow` (as a browser follows
// it), and answered as such where it asks `manual`.
const REDIRECTS = {
  'https://site.test/away': 'https://evil.test/x?token=s3cret', 'https://site.test/hop': '/data.json',
  'https://site.test/post': '/data.json', 'https://site.test/cdn': 'https://cdn.test/file', 'https://site.test/bad': 'http://[bad?token=s3cret',
};
const SEE_OTHER = new Set(['https://site.test/post']);
async function scenario(edit) {
  const saved = { fetch: globalThis.fetch, document: globalThis.document, location: globalThis.location, render: globalThis.__exactRender, addresses: globalThis.__exactAddresses };
  const sent = [], asked = [];
  // Every name the render resolves is public here; render-hops below resolves names to private addresses.
  globalThis.__exactAddresses = async () => ['203.0.113.7'];
  globalThis.fetch = async (input, init = {}) => {
    let url = typeof input === 'string' ? input : input.url;
    for (;;) {
      sent.push(url);
      asked.push([url, init.method ?? 'GET', new Headers(init.headers).get('authorization'), init.body ?? null]);
      const to = REDIRECTS[url];
      if (!to) return Object.defineProperty(new Response('ok'), 'url', { value: url });
      if (init.redirect === 'manual') return Object.defineProperty(new Response(null, { status: SEE_OTHER.has(url) ? 303 : 302, headers: { location: to } }), 'url', { value: url });
      if (init.redirect === 'error') throw new TypeError('redirected');
      url = new URL(to, url).href;
    }
  };
  const { dir, module: { fetchTarget, fetchWith, createGrantSet }, tsf } = await admission(edit, GRANTS['https://app.test']);
  const outcome = async f => { try { return await f(); } catch (e) { return `${e.name} ${e.kind}: ${e.message}`; } };
  const out = {};
  try {
    // In a browser, against the page's URL, whatever the document's base: the build's root, or a generation's.
    globalThis.location = new URL('https://app.test/notes/list?x=1');
    delete globalThis.__exactRender;
    out.browser = {};
    for (const base of ['https://app.test/', 'https://app.test/.exact/gen/g1/']) {
      globalThis.document = { baseURI: base };
      out.browser[base] = ['items.json', '/api/items', '../top', 'https:stats', 'https://api.test/v1', '/assets/icon.png'].map(input => fetchTarget(input));
    }
    out.request = fetchTarget(new Request('https://api.test/r')).url;
    const app = createGrantSet(GRANTS['https://app.test']), other = createGrantSet(GRANTS['https://other.test']);
    out.admitted = await outcome(async () => (await fetchWith(app, '/api/items')).status);
    out.refused = await outcome(() => fetchWith(other, '/api/items'));
    out.unparsed = await outcome(() => fetchWith(app, 'http://[bad?token=s3cret'));
    // A data module's fetch (ts-fetch.js), with the app's grants.
    out.module = await outcome(async () => (await tsf.fetch('../api/items')).status);
    out.sent = [...sent];
    // In a render: the page URL its embedder gave and the realm's `location` as `begin` sets it (`pageAt`).
    globalThis.__exactRender = true;
    const site = createGrantSet(GRANTS['https://site.test']);
    let page = pageAt('https://site.test/articles/entry?q=1');
    globalThis.document = { baseURI: 'http://render.invalid/', URL: page.url };
    globalThis.location = page.location;
    out.rendered = fetchTarget('data.json');
    out.renderAdmitted = await outcome(async () => (await fetchWith(site, 'data.json')).status);
    out.renderAsset = await outcome(async () => (await fetchWith(site, '/assets/icon.png')).status);
    // Each redirect hop is admitted before it is sent: one within the grants is followed, one outside them is not sent.
    out.hop = await outcome(async () => { const r = await fetchWith(site, '/hop'); return [r.status, r.url]; });
    out.away = await outcome(() => fetchWith(site, '/away'));
    out.unparsedHop = await outcome(() => fetchWith(site, '/bad'));
    // A 303 goes again as a GET with no body; a hop to another origin carries no credentials.
    const ask = asked.length;
    await outcome(() => fetchWith(site, '/post', { method: 'POST', body: 'x=1', headers: { authorization: 'Bearer t' } }));
    await outcome(() => fetchWith(createGrantSet(GRANTS.both), '/cdn', { headers: { authorization: 'Bearer t' } }));
    out.asked = asked.slice(ask);
    page = pageAt('/articles/entry');
    globalThis.document = { baseURI: 'http://render.invalid/', URL: page.url };
    globalThis.location = page.location;
    out.pathOnly = await outcome(async () => fetchTarget('data.json?token=s3cret'));
    out.pathOnlyFetch = await outcome(() => fetchWith(app, 'data.json?token=s3cret'));
    out.pathOnlyAsset = await outcome(() => fetchWith(app, '/assets/icon.png'));
    out.sent2 = sent.slice(out.sent.length);
    return out;
  } finally {
    for (const [k, v] of Object.entries({ fetch: saved.fetch, document: saved.document, location: saved.location, __exactRender: saved.render, __exactAddresses: saved.addresses }))
      if (v === undefined) delete globalThis[k]; else globalThis[k] = v;
    rmSync(dir, { recursive: true, force: true });
  }
}

const FIX = 'FetchError Refused: relative fetch has no page origin: render the page at an absolute HTTP(S) URL, or fetch an absolute URL';
const BROWSER = ['https://app.test/notes/items.json', 'https://app.test/api/items', 'https://app.test/top', 'https://app.test/notes/stats', 'https://api.test/v1', '/assets/icon.png'];
const expected = {
  browser: { 'https://app.test/': BROWSER, 'https://app.test/.exact/gen/g1/': BROWSER },
  request: 'https://api.test/r',
  admitted: 200,
  refused: "FetchError Refused: outside the app's grants (net.fetch)",
  unparsed: 'FetchError Network: Invalid URL',
  module: 200,
  sent: ['https://app.test/api/items', 'https://app.test/api/items'],
  rendered: 'https://site.test/articles/data.json',
  renderAdmitted: 200,
  renderAsset: 200,
  hop: [200, 'https://site.test/data.json'],
  away: "FetchError Refused: outside the app's grants (net.fetch): redirected to https://evil.test",
  unparsedHop: 'FetchError Network: a redirect named no valid URL',
  asked: [
    ['https://site.test/post', 'POST', 'Bearer t', 'x=1'], ['https://site.test/data.json', 'GET', 'Bearer t', null],
    ['https://site.test/cdn', 'GET', 'Bearer t', null], ['https://cdn.test/file', 'GET', null, null],
  ],
  pathOnly: FIX,
  pathOnlyFetch: FIX,
  pathOnlyAsset: FIX,
  sent2: ['https://site.test/articles/data.json', 'https://site.test/assets/icon.png', 'https://site.test/hop', 'https://site.test/data.json', 'https://site.test/away',
    'https://site.test/bad', 'https://site.test/post', 'https://site.test/data.json', 'https://site.test/cdn', 'https://cdn.test/file'],
};

test("a relative data fetch resolves against the page before the app's grants are checked", async () => {
  expect(await scenario()).toEqual(expected);
});

test('a render names its page origin only from an absolute URL its embedder gave, parsed once', () => {
  const at = href => ({ pathname: new URL(href).pathname, search: new URL(href).search, href, origin: new URL(href).origin });
  expect(pageAt('https://site.test/a/b?c=1#f')).toEqual({ url: 'https://site.test/a/b?c=1', location: at('https://site.test/a/b?c=1') });
  // A URL without slashes after its scheme is still one URL, never its host spelled again as a path.
  expect(pageAt('http:example.test/items')).toEqual({ url: 'http://example.test/items', location: at('http://example.test/items') });
  expect(pageAt('/a/b?c=1')).toEqual({ url: undefined, location: at('http://render.invalid/a/b?c=1') });
  // A request target that begins with two slashes is a path, not an authority: `/a` is not its page.
  expect(pageAt('//evil.test/a')).toEqual({ url: undefined, location: at('http://render.invalid//evil.test/a') });
  expect(() => pageAt('javascript:alert(1)')).toThrow('a render takes a page path or an absolute HTTP(S) URL');
});

test('no fetch refusal repeats the URL it was given', async () => {
  const out = await scenario();
  for (const said of [out.unparsed, out.pathOnly, out.pathOnlyFetch, out.away, out.unparsedHop]) expect(said).not.toContain('s3cret');
});

// Seeds, each refused by the check above for its own reason.
const seededScenario = async edits => {
  const out = await scenario(edits);
  return Object.fromEntries(Object.entries(out).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(expected[k])));
};
test('seed: a relative fetch parsed without the page is refused', async () => {
  const seeded = await seededScenario([["fetchURL(String(input));\n  }\n  catch (error) { throw error instanceof FetchError", "new URL(String(input)).href;\n  }\n  catch (error) { throw error instanceof FetchError"], ['  return fetchURL(String(input));\n}', '  return input;\n}']]);
  expect([seeded.admitted, seeded.module]).toEqual(['FetchError Network: Invalid URL', 'FetchError Network: Invalid URL']);
});
test("seed: a render that resolves against its stand-in base is refused", async () => {
  const seeded = await seededScenario([["(globalThis.__exactRender ? globalThis.document?.URL : globalThis.location?.href)", "globalThis.location?.href"]]);
  // Resolved against the stand-in origin, and the asset sent there.
  expect([seeded.pathOnly, seeded.sent2.filter(url => url.startsWith('http://render.invalid/'))])
    .toEqual(['http://render.invalid/articles/data.json?token=s3cret', ['http://render.invalid/assets/icon.png']]);
});
test("seed: a browser that resolves against the document's base is refused", async () => {
  const seeded = await seededScenario([["(globalThis.__exactRender ? globalThis.document?.URL : globalThis.location?.href)", "(globalThis.__exactRender ? globalThis.document?.URL : globalThis.document?.baseURI)"]]);
  expect(seeded.browser['https://app.test/.exact/gen/g1/'][0]).toBe('https://app.test/.exact/gen/g1/items.json');
});
test('seed: a fetch that parses an absolute URL before resolving against the page is refused', async () => {
  const seeded = await seededScenario([['  const base = pageURL();\n', '  const base = pageURL();\n  if (URL.canParse(value)) return new URL(value).href;\n']]);
  expect(seeded.browser['https://app.test/'][3]).toBe('https://stats/');
});
test('seed: a refusal that names the URL is refused', async () => {
  const seeded = await seededScenario([["or fetch an absolute URL');", "or fetch an absolute URL (' + value + ')');"]]);
  expect(seeded.pathOnlyFetch).toContain('s3cret');
});
test("seed: a render whose realm keeps the stand-in origin refuses the page's own asset", async () => {
  const { pageAt: seededPageAt } = await seededRender([['search: at.search, href: at.href, origin: at.origin }', "search: at.search, href: at.href, origin: 'http://render.invalid' }"]]);
  expect(seededPageAt('https://site.test/a').location.origin).toBe('http://render.invalid');
  const saved = pageAt;
  try {
    pageAt = seededPageAt;
    expect((await seededScenario()).renderAsset).toBe("FetchError Refused: outside the app's grants (net.fetch): redirected to https://site.test");
  } finally { pageAt = saved; }
});
test('seed: a hop that keeps its method, body and credentials is refused', async () => {
  const seeded = await seededScenario([["if (response.status === 303 ? method !== 'HEAD' : response.status <= 302 && method === 'POST') {", 'if (false) {'], ["if (next.origin !== new URL(url).origin) {", 'if (false) {']]);
  expect(seeded.asked).toEqual([
    ['https://site.test/post', 'POST', 'Bearer t', 'x=1'], ['https://site.test/data.json', 'POST', 'Bearer t', 'x=1'],
    ['https://site.test/cdn', 'GET', 'Bearer t', null], ['https://cdn.test/file', 'GET', 'Bearer t', null],
  ]);
});
test('seed: a render that lets the platform follow redirects unseen is refused', async () => {
  const seeded = await seededScenario([["globalThis.__exactRender && redirect === 'follow'\n", 'false\n']]);
  expect(seeded.sent2).toContain('https://evil.test/x?token=s3cret');
});

// A render's own hops over a stand-in network, at page https://site.test/articles/entry: `table` answers a URL with a
// redirect, `[status, location, then]` (`then` runs as it answers), or else 200; `addresses` is what each host resolves
// to (a public address where it names none), or a function of the host that answers it. `sent` lists each request as
// it went out: URL, method and body. A request whose signal has ended is never sent, as `fetch` rejects it. `pins`, if
// given, collects the addresses each request was to connect to.
const CONNECT = Symbol.for('exact.connect');
async function renderHops(edit, table, addresses, run, pins = null) {
  const saved = { fetch: globalThis.fetch, document: globalThis.document, location: globalThis.location, render: globalThis.__exactRender, addresses: globalThis.__exactAddresses };
  const sent = [];
  globalThis.fetch = async (input, init = {}) => {
    const request = input instanceof Request ? input : null, signal = init.signal !== undefined ? init.signal : request?.signal;
    let url = request ? request.url : String(input);
    if (signal?.aborted) throw signal.reason;
    const method = init.method ?? request?.method ?? 'GET', body = init.body != null ? await new Response(init.body).text() : init.body === undefined && request?.body ? await request.text() : null;
    pins?.push(init[CONNECT]);
    for (;;) {
      sent.push([url, method, body ?? null]);
      const [status, location, then] = table[url] ?? [];
      then?.();
      if (!status) return Object.defineProperty(new Response('ok'), 'url', { value: url });
      if (init.redirect === 'manual') return Object.defineProperty(new Response(null, { status, headers: { location } }), 'url', { value: url });
      url = new URL(location, url).href;
    }
  };
  globalThis.__exactAddresses = async host => (typeof addresses === 'function' ? addresses(host) : addresses[host] ?? ['203.0.113.7']);
  globalThis.__exactRender = true;
  const page = pageAt('https://site.test/articles/entry');
  globalThis.document = { baseURI: 'http://render.invalid/', URL: page.url };
  globalThis.location = page.location;
  const { dir, module } = await admission(edit, GRANTS['https://site.test']);
  try {
    let outcome;
    try { outcome = await run(module); } catch (e) { outcome = e.kind ? `${e.name} ${e.kind}: ${e.message}` : e.name; }
    return { outcome, sent };
  } finally {
    for (const [k, v] of Object.entries({ fetch: saved.fetch, document: saved.document, location: saved.location, __exactRender: saved.render, __exactAddresses: saved.addresses }))
      if (v === undefined) delete globalThis[k]; else globalThis[k] = v;
    rmSync(dir, { recursive: true, force: true });
  }
}
const answer = r => [r.status, r.url, r.redirected];

// A host asset's redirect is admitted before each hop as the page's own origin: a hop through another origin is
// refused before it is sent, though the chain would end back at the page.
const AWAY_AND_BACK = { 'https://site.test/assets/moved.png': [302, 'https://cdn.test/assets/x.png'], 'https://cdn.test/assets/x.png': [302, 'https://site.test/assets/icon.png'] };
const assetRead = ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS['https://site.test']), '/assets/moved.png').then(answer);
test("a render's asset read admits each redirect hop before it is sent", async () => {
  expect(await renderHops([], AWAY_AND_BACK, {}, assetRead)).toEqual({
    outcome: "FetchError Refused: outside the app's grants (net.fetch): redirected to https://cdn.test",
    sent: [['https://site.test/assets/moved.png', 'GET', null]],
  });
  // A redirect within the page's origin is followed.
  expect(await renderHops([], { 'https://site.test/assets/moved.png': [301, '/assets/icon.png'] }, {}, assetRead)).toEqual({
    outcome: [200, 'https://site.test/assets/icon.png', true],
    sent: [['https://site.test/assets/moved.png', 'GET', null], ['https://site.test/assets/icon.png', 'GET', null]],
  });
});
test('seed: a render that lets the platform follow an asset read\'s redirects is refused', async () => {
  const seeded = await renderHops([["globalThis.__exactRender && redirect === 'follow'\n", "globalThis.__exactRender && redirect === 'follow' && !asset\n"]], AWAY_AND_BACK, {}, assetRead);
  // The other origin was asked, and only the last hop checked.
  expect(seeded.sent.map(([url]) => url)).toEqual(['https://site.test/assets/moved.png', 'https://cdn.test/assets/x.png', 'https://site.test/assets/icon.png']);
  expect(seeded.outcome).toEqual([200, 'https://site.test/assets/icon.png', false]);
});

// A granted name in the public space reaches a private address only where a grant names that address: the first
// request and every redirect hop are refused before they are sent (LLP 1172.000 E18).
// An IPv4-mapped IPv6 address is named as a resolver answers it, in its dotted form.
const PRIVATE = { 'site.test': ['169.254.7.7'], 'ula.test': ['fd12:3456::5'], 'cdn.test': ['127.0.0.1'], 'meta.test': ['169.254.169.254'], 'six.test': ['2001:db8::1', '::1'], 'zero.test': ['0.0.0.0'],
  'mapped-loop.test': ['::ffff:127.0.0.1'], 'mapped-meta.test': ['::ffff:169.254.169.254'], 'mapped-zero.test': ['::ffff:0.0.0.0'], 'mapped-link.test': ['::ffff:169.254.7.7'],
  'mapped-zero-net.test': ['::ffff:0.1.2.3'] };
const reach = (grants, url) => ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS[grants]), url).then(answer);
const refusedAt = (host, space) => `FetchError Refused: NotAllowedError: ${host} resolves to a ${space} address, which its grant does not reach`;
test("a render refuses a granted name that resolves to a private address, at the first request and at each hop", async () => {
  const out = {};
  for (const [name, grants, url, table] of [
    ['first', 'https://site.test', 'https://site.test/data.json', {}],
    ['hop', 'both', 'https://site.test/cdn', { 'https://site.test/cdn': [302, 'https://cdn.test/file'] }],
    ['named', 'named', 'https://site.test/data.json', {}],
  ]) out[name] = await renderHops([], table, { ...PRIVATE, 'site.test': name === 'hop' ? ['203.0.113.7'] : PRIVATE['site.test'] }, reach(grants, url));
  expect(out).toEqual({
    first: { outcome: refusedAt('site.test', 'local'), sent: [] },
    hop: { outcome: refusedAt('cdn.test', 'loopback'), sent: [['https://site.test/cdn', 'GET', null]] },
    // A grant that names the address reaches it.
    named: { outcome: [200, 'https://site.test/data.json', false], sent: [['https://site.test/data.json', 'GET', null]] },
  });
});
test('the address rule: every private space, and a public address passes', async () => {
  const { module: { createGrantSet } } = await admission([], null);
  const { resolvedRefusal, resolvable } = await import('../web/address-space.js');
  const set = createGrantSet(GRANTS['https://site.test']);
  expect(Object.fromEntries(Object.entries(PRIVATE).map(([host, list]) => [host, resolvedRefusal(set, 'https://site.test/x', list)]))).toEqual({
    'site.test': 'site.test resolves to a local address, which its grant does not reach',
    'ula.test': 'site.test resolves to a local address, which its grant does not reach',
    'cdn.test': 'site.test resolves to a loopback address, which its grant does not reach',
    'meta.test': 'site.test resolves to a local address, which its grant does not reach',
    'six.test': 'site.test resolves to a loopback address, which its grant does not reach',
    'zero.test': 'site.test resolves to a loopback address, which its grant does not reach',
    'mapped-loop.test': 'site.test resolves to a loopback address, which its grant does not reach',
    'mapped-meta.test': 'site.test resolves to a local address, which its grant does not reach',
    'mapped-zero.test': 'site.test resolves to a loopback address, which its grant does not reach',
    'mapped-link.test': 'site.test resolves to a local address, which its grant does not reach',
    'mapped-zero-net.test': 'site.test resolves to a loopback address, which its grant does not reach',
  });
  // A public address passes, in either family and mapped; a name in place of an address does not.
  expect(resolvedRefusal(set, 'https://site.test/x', ['203.0.113.7', '2001:db8::1', '::ffff:203.0.113.7'])).toBe(null);
  expect(resolvedRefusal(set, 'https://site.test/x', ['localhost'])).toBe('site.test resolves to something that is not an address');
  // Every non-literal hostname (including mDNS local names and `localhost`) is resolved and pinned; IP literals are classified directly.
  const mdns = ['printer', 'local'].join('.');
  expect(['https://site.test/x', 'https://169.254.7.7/x', 'https://203.0.113.7/x', 'https://[::1]/x', 'http://localhost:3000/x', `http://${mdns}/x`].map(resolvable))
    .toEqual(['site.test', null, null, null, 'localhost', mdns]);
});
test("the address rule with the render's own resolver: localhost's addresses are loopback", async () => {
  const { resolveHost } = await import('./render.mjs');
  const { resolvedRefusal } = await import('../web/address-space.js');
  const { module: { createGrantSet } } = await admission([], null);
  const addresses = await resolveHost('localhost');
  expect(addresses.length).toBeGreaterThan(0);
  expect(resolvedRefusal(createGrantSet(GRANTS['https://site.test']), 'https://site.test/x', addresses)).toBe('site.test resolves to a loopback address, which its grant does not reach');
  // A name that does not resolve is the fetch's Network failure, never sent.
  await expect(resolveHost('nowhere.invalid')).rejects.toBeDefined();
});
test("seed: a render that sends its first request without resolving the host is refused", async () => {
  const seeded = await renderHops([['    const pinned = globalThis.__exactRender ? await reachable(set, value, origin, ends) : null;\n', '    const pinned = null;\n']], {}, PRIVATE, reach('https://site.test', 'https://site.test/data.json'));
  expect(seeded.sent).toEqual([['https://site.test/data.json', 'GET', null]]);
});
test("seed: a render that sends a redirect hop without resolving its host is refused", async () => {
  const seeded = await renderHops([['  return reachable(set, next.href, origin, signal);\n', '  return null;\n']], { 'https://site.test/cdn': [302, 'https://cdn.test/file'] },
    { ...PRIVATE, 'site.test': ['203.0.113.7'] }, reach('both', 'https://site.test/cdn'));
  expect(seeded.sent.map(([url]) => url)).toEqual(['https://site.test/cdn', 'https://cdn.test/file']);
});

// Each hop sends what the hop before it did: a POST Request's 303 goes on as a GET with no body, and the next 302
// keeps it so, never reading the first request's body again; one that followed a redirect says so; and the signal the
// first Request carries ends every later hop.
const POSTED = { 'https://site.test/form': [303, '/step'], 'https://site.test/step': [302, '/done'] };
const postForm = ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS['https://site.test']), new Request('https://site.test/form', { method: 'POST', body: 'x=1' })).then(answer);
test("a render's redirect chain carries each hop's method, body and signal, and answers redirected", async () => {
  expect(await renderHops([], POSTED, {}, postForm)).toEqual({
    outcome: [200, 'https://site.test/done', true],
    sent: [['https://site.test/form', 'POST', 'x=1'], ['https://site.test/step', 'GET', null], ['https://site.test/done', 'GET', null]],
  });
  const ended = new AbortController();
  const aborted = await renderHops([], { 'https://site.test/slow': [302, '/later', () => ended.abort()] }, {},
    ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS['https://site.test']), new Request('https://site.test/slow', { signal: ended.signal })).then(answer));
  expect(aborted).toEqual({ outcome: 'AbortError', sent: [['https://site.test/slow', 'GET', null]] });
});
test("seed: a hop that reads the first request's body again is refused", async () => {
  const seeded = await renderHops([["typeof body.getReader === 'function') throw", "typeof body.getReader === 'function' || first.body && body == null) throw"]], POSTED, {}, postForm);
  expect(seeded.outcome).toBe('FetchError Network: a redirect cannot send a streamed body again');
});
test('seed: a followed redirect that answers not redirected is refused', async () => {
  const seeded = await renderHops([['  return n ? markRedirected(response) : response;\n', '  return response;\n']], POSTED, {}, postForm);
  expect(seeded.outcome).toEqual([200, 'https://site.test/done', false]);
});
// (a hop to a granted address, which no lookup precedes, so only the hop's own request can see the signal end)
test("seed: a later hop that drops the first Request's signal is refused", async () => {
  const run = async edit => {
    const ended = new AbortController();
    return renderHops(edit, { 'https://site.test/slow': [302, 'https://169.254.7.7/later', () => ended.abort()] }, {},
      ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS.named), new Request('https://site.test/slow', { signal: ended.signal })).then(answer));
  };
  expect(await run([])).toEqual({ outcome: 'AbortError', sent: [['https://site.test/slow', 'GET', null]] });
  const seeded = await run([['...(signal ? { signal } : {}), ...connecting(pinned) });', '...connecting(pinned) });']]);
  expect(seeded).toEqual({ outcome: [200, 'https://169.254.7.7/later', true], sent: [['https://site.test/slow', 'GET', null], ['https://169.254.7.7/later', 'GET', null]] });
});

test("seed: a render that reads the resolver from the global at each fetch is refused", async () => {
  // An app's write to the global after admission.js loaded: the captured resolver still answers the private address.
  const run = edit => renderHops(edit, {}, PRIVATE, async module => {
    globalThis.__exactAddresses = async () => ['203.0.113.7'];
    return reach('https://site.test', 'https://site.test/data.json')(module);
  });
  expect(await run([])).toEqual({ outcome: refusedAt('site.test', 'local'), sent: [] });
  const seeded = await run([['resolve = resolveAddresses;', 'resolve = globalThis.__exactAddresses;']]);
  expect(seeded.sent).toEqual([['https://site.test/data.json', 'GET', null]]);
});

const seededSpace = edits => seededModule(resolve(ROOT, 'host/web/address-space.js'), edits);
test('seed: an address read as the resolver wrote it, not as a URL writes it, is refused', async () => {
  const { module: { createGrantSet } } = await admission([], null);
  const set = createGrantSet(GRANTS['https://site.test']);
  const { resolvedRefusal } = await seededSpace([['host = URL.canParse(written) ? new URL(written).hostname : null;', "host = given.includes(':') ? `[${given}]` : given;"]]);
  // The dotted mapped forms read as public addresses.
  expect(['::ffff:127.0.0.1', '::ffff:169.254.169.254', '::ffff:0.0.0.0', '::ffff:169.254.7.7'].map(a => resolvedRefusal(set, 'https://site.test/x', [a]))).toEqual([null, null, null, null]);
});
test('seed: an unspecified address recognised only as IPv4 writes it is refused', async () => {
  const { module: { createGrantSet } } = await admission([], null);
  const set = createGrantSet(GRANTS['https://site.test']);
  const { resolvedRefusal } = await seededSpace([['(a.length === 4 ? a[0] === 0 :', '(a.length === 4 ? /^0\\./.test(given) :']]);
  expect(resolvedRefusal(set, 'https://site.test/x', ['0.0.0.0'])).toBe('site.test resolves to a loopback address, which its grant does not reach');
  expect(['::ffff:0.0.0.0', '::ffff:0.1.2.3'].map(a => resolvedRefusal(set, 'https://site.test/x', [a]))).toEqual([null, null]);
});

// A render looks a host up once per hop, and the request connects to the addresses that lookup answered and its
// admission checked (pinned-fetch.mjs), never to a second answer: a resolver that answers a public address first and a
// loopback one after (DNS rebinding) is asked once, and the request carries the first answer.
const rebinding = (calls, later = ['127.0.0.1']) => host => (calls.push(host), calls.length === 1 ? ['203.0.113.7'] : later);
test("a render's request carries the addresses its one lookup answered, at the first request and at each hop", async () => {
  const calls = [], pins = [];
  const first = await renderHops([], {}, rebinding(calls), reach('https://site.test', 'https://site.test/data.json'), pins);
  expect({ ...first, calls, pins }).toEqual({ outcome: [200, 'https://site.test/data.json', false], sent: [['https://site.test/data.json', 'GET', null]], calls: ['site.test'], pins: [['203.0.113.7']] });
  // Each hop is looked up once, and connects to its own answer.
  const hopCalls = [], hopPins = [];
  const hop = await renderHops([], { 'https://site.test/cdn': [302, 'https://cdn.test/file'] }, rebinding(hopCalls, ['198.51.100.9']), reach('both', 'https://site.test/cdn'), hopPins);
  expect({ outcome: hop.outcome, calls: hopCalls, pins: hopPins }).toEqual({ outcome: [200, 'https://cdn.test/file', true], calls: ['site.test', 'cdn.test'], pins: [['203.0.113.7'], ['198.51.100.9']] });
});
test("seed: a render's first request that leaves its host to be looked up again is refused", async () => {
  const pins = [];
  await renderHops([["{ ...init, redirect: 'manual', ...connecting(pinned) }", "{ ...init, redirect: 'manual' }"]], {}, rebinding([]), reach('https://site.test', 'https://site.test/data.json'), pins);
  expect(pins).toEqual([undefined]);
});
test("seed: a render's hop that leaves its host to be looked up again is refused", async () => {
  const pins = [];
  await renderHops([['...(signal ? { signal } : {}), ...connecting(pinned) });', '...(signal ? { signal } : {}) });']], { 'https://site.test/cdn': [302, 'https://cdn.test/file'] },
    rebinding([], ['198.51.100.9']), reach('both', 'https://site.test/cdn'), pins);
  expect(pins).toEqual([['203.0.113.7'], undefined]);
});

// The same over real sockets: a server on 127.0.0.1, a name no DNS answers (`rebind.test`), granted with that address,
// and the render's own transport (pinned-fetch.mjs `renderFetch`). The lookup answers the server's address once and an
// unroutable one after; the request reaches the server, under its own name.
async function realRender(transport, run) {
  const { createServer } = await import('node:http');
  const { gzipSync } = await import('node:zlib');
  const server = createServer((req, res) => {
    let body = '';
    req.on('data', d => { body += d; });
    req.on('end', () => {
      const said = JSON.stringify({ host: req.headers.host, from: req.socket.remoteAddress, method: req.method, body });
      if (req.url === '/gz') res.writeHead(200, { 'content-encoding': 'gzip' }).end(gzipSync(said)); else res.end(said);
    });
  });
  await new Promise(ok => server.listen(0, '127.0.0.1', ok));
  const port = server.address().port, calls = [];
  const saved = { fetch: globalThis.fetch, document: globalThis.document, location: globalThis.location, render: globalThis.__exactRender, addresses: globalThis.__exactAddresses };
  globalThis.fetch = transport;
  globalThis.__exactAddresses = async host => (calls.push(host), calls.length === 1 ? ['127.0.0.1'] : ['192.0.2.1']);
  globalThis.__exactRender = true;
  const page = pageAt('https://site.test/articles/entry');
  globalThis.document = { baseURI: 'http://render.invalid/', URL: page.url };
  globalThis.location = page.location;
  const grants = grantSet(`net.fetch http://rebind.test:${port}\nnet.fetch http://127.0.0.1:${port}`);
  const { dir, module } = await admission([], grants);
  try {
    let outcome;
    try { outcome = await run(module.fetchWith, module.createGrantSet(grants), `http://rebind.test:${port}`); } catch (e) { outcome = e.kind ? `${e.name} ${e.kind}: ${e.message.replace(/\d{4,5}/g, 'PORT')}` : e.name; }
    return { outcome, calls };
  } finally {
    for (const [k, v] of Object.entries({ fetch: saved.fetch, document: saved.document, location: saved.location, __exactRender: saved.render, __exactAddresses: saved.addresses }))
      if (v === undefined) delete globalThis[k]; else globalThis[k] = v;
    rmSync(dir, { recursive: true, force: true });
    server.close();
  }
}
const said = async response => [response.status, JSON.parse(await response.text())];
const realRuns = async transport => ({
  get: await realRender(transport, async (fetchWith, set, base) => said(await fetchWith(set, `${base}/x`))),
  post: await realRender(transport, async (fetchWith, set, base) => said(await fetchWith(set, `${base}/x`, { method: 'POST', body: 'payload' }))),
  gzip: await realRender(transport, async (fetchWith, set, base) => said(await fetchWith(set, `${base}/gz`))),
});
test("a render's request connects to the address its lookup answered, under its own name, and to no other", async () => {
  const { renderFetch } = await import('./pinned-fetch.mjs');
  const out = await realRuns(renderFetch);
  const host = expect.stringMatching(/^rebind\.test:\d+$/);
  expect(out).toEqual({
    get: { outcome: [200, { host, from: '127.0.0.1', method: 'GET', body: '' }], calls: ['rebind.test'] },
    post: { outcome: [200, { host, from: '127.0.0.1', method: 'POST', body: 'payload' }], calls: ['rebind.test'] },
    // A coded body is decoded, as `fetch` decodes it.
    gzip: { outcome: [200, { host, from: '127.0.0.1', method: 'GET', body: '' }], calls: ['rebind.test'] },
  });
}, 15_000);
test("seed: a render's transport that looks the name up again is refused", async () => {
  const { renderFetch } = await seededModule(resolve(ROOT, 'host/web-js/pinned-fetch.mjs'), [['(init?.[CONNECT] ? connectFetch(input, init)', '(false ? connectFetch(input, init)']]);
  // The platform looks `rebind.test` up itself, and no DNS answers it.
  const out = await realRender(renderFetch, async (fetchWith, set, base) => said(await fetchWith(set, `${base}/x`)));
  expect(out.outcome).toStartWith('FetchError Network:');
});
// Over TLS the server name the client sends is the URL's host, not the address it connects to.
test("a render's TLS request to a pinned address names its host to the server", async () => {
  const { connectFetch, CONNECT: key } = await import('./pinned-fetch.mjs');
  const { createServer } = await import('node:tls');
  const names = [];
  const server = createServer({ SNICallback: (name, done) => { names.push(name); done(new Error('no certificate here')); } });
  server.on('tlsClientError', () => {});
  await new Promise(ok => server.listen(0, '127.0.0.1', ok));
  try {
    const failed = await connectFetch(`https://rebind.test:${server.address().port}/x`, { redirect: 'manual', [key]: ['127.0.0.1'] }).then(() => null, e => e.name);
    expect([failed, names]).toEqual(['TypeError', ['rebind.test']]);
  } finally { server.close(); }
});

// A host asset is read from the page's origin only at an address its grants reach: at the first request and at each
// hop, a page host that resolves (or resolves again) to a loopback or metadata address is refused before it is sent.
const assetIcon = ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS['https://site.test']), '/assets/icon.png').then(answer);
const twice = (calls, after) => host => (calls.push(host), calls.length === 1 ? ['203.0.113.7'] : after);
test("a render's asset read is refused at a private address, at the first request and at each hop", async () => {
  const out = {
    loopback: await renderHops([], {}, { 'site.test': ['127.0.0.1'] }, assetIcon),
    metadata: await renderHops([], {}, { 'site.test': ['169.254.169.254'] }, assetIcon),
    hop: await renderHops([], { 'https://site.test/assets/moved.png': [302, '/assets/icon.png'] }, twice([], ['169.254.169.254']), assetRead),
  };
  expect(out).toEqual({
    loopback: { outcome: refusedAt('site.test', 'loopback'), sent: [] },
    metadata: { outcome: refusedAt('site.test', 'local'), sent: [] },
    hop: { outcome: refusedAt('site.test', 'local'), sent: [['https://site.test/assets/moved.png', 'GET', null]] },
  });
});
test("seed: a render's asset read sent without looking its host up is refused", async () => {
  const seeded = await renderHops([['await reachable(set, value, origin, ends) : null;', 'await (asset ? null : reachable(set, value, origin, ends)) : null;']], {}, { 'site.test': ['127.0.0.1'] }, assetIcon);
  expect(seeded).toEqual({ outcome: [200, 'https://site.test/assets/icon.png', false], sent: [['https://site.test/assets/icon.png', 'GET', null]] });
});
test("seed: a render's asset hop sent without looking its host up is refused", async () => {
  const seeded = await renderHops([['  return reachable(set, next.href, origin, signal);\n', '  return asset ? null : reachable(set, next.href, origin, signal);\n']],
    { 'https://site.test/assets/moved.png': [302, '/assets/icon.png'] }, twice([], ['169.254.169.254']), assetRead);
  expect(seeded.sent.map(([url]) => url)).toEqual(['https://site.test/assets/moved.png', 'https://site.test/assets/icon.png']);
});

// A tool's or a wake's fetch reaches the private address a public name resolves to only with the local network's
// permission (LLP 1133.036 D6), though the app's grants name that address; the app's own fetch reaches it.
const asked = origin => ({ fetchWith, createGrantSet, redirectOf }) => {
  const init = {};
  return fetchWith(createGrantSet(GRANTS.named), 'https://site.test/data.json', init, null, redirectOf('https://site.test/data.json', init), undefined, origin).then(answer);
};
test("a tool's or a wake's render fetch is refused at a granted private address without the local network's permission", async () => {
  const at = { 'site.test': ['169.254.7.7'] };
  const out = { app: await renderHops([], {}, at, asked('app')), tool: await renderHops([], {}, at, asked('tool')), wake: await renderHops([], {}, at, asked('wake')) };
  const refused = { outcome: 'FetchError Refused: NotAllowedError: site.test resolves to a local address: person-required', sent: [] };
  expect(out).toEqual({ app: { outcome: [200, 'https://site.test/data.json', false], sent: [['https://site.test/data.json', 'GET', null]] }, tool: refused, wake: refused });
});
test("seed: a render's address check that does not ask who fetched is refused", async () => {
  const seeded = await renderHops([['resolvedRefusal(set, url, addresses, origin)', 'resolvedRefusal(set, url, addresses)']], {}, { 'site.test': ['169.254.7.7'] }, asked('tool'));
  expect(seeded.sent).toEqual([['https://site.test/data.json', 'GET', null]]);
});

// A lookup ends when the request's signal does, with its reason: an abort before or during it, at the first request or
// at a hop, rejects at once as the abort, never as a failed lookup and never sent; a deadline is the fetch's Timeout.
// The resolver here answers slowly (a second) and then fails, as a lookup that times out does; `at once` is within half
// of that, where the abort comes after 20 ms.
const slow = (calls, hosts = null, onCall = null) => host => {
  calls.push(host);
  if (hosts && !hosts.includes(host)) return ['203.0.113.7'];
  onCall?.();
  return new Promise((_, failed) => setTimeout(() => failed(new Error('timed out')), 1000));
};
const abortable = (url, init) => async ({ fetchWith, createGrantSet }) => {
  const set = createGrantSet(GRANTS[url.includes('/cdn') ? 'both' : 'https://site.test']);
  const started = performance.now(), answered = fetchWith(set, url, init).then(answer);
  return [await answered.catch(e => (e.kind ? `${e.name} ${e.kind}: ${e.message}` : e.name)), performance.now() - started < 500];
};
async function lookups(edit = []) {
  const out = {};
  const before = new AbortController();
  before.abort();
  let calls = [];
  out.before = { ...(await renderHops(edit, {}, slow(calls), abortable('https://site.test/data.json', { signal: before.signal }))), calls };
  const during = new AbortController();
  calls = [];
  out.during = { ...(await renderHops(edit, {}, slow(calls, null, () => setTimeout(() => during.abort(), 20)), abortable('https://site.test/data.json', { signal: during.signal }))), calls };
  calls = [];
  out.deadline = { ...(await renderHops(edit, {}, slow(calls), abortable('https://site.test/data.json', { exactTimeout: 20 }))), calls };
  const hop = new AbortController();
  calls = [];
  out.hop = { ...(await renderHops(edit, { 'https://site.test/cdn': [302, 'https://cdn.test/file', () => setTimeout(() => hop.abort(), 20)] }, slow(calls, ['cdn.test']),
    abortable('https://site.test/cdn', { signal: hop.signal }))), calls };
  return out;
}
const LOOKUPS = {
  before: { outcome: ['AbortError', true], sent: [], calls: [] },
  during: { outcome: ['AbortError', true], sent: [], calls: ['site.test'] },
  deadline: { outcome: ['FetchError Timeout: the request timed out after 20 ms', true], sent: [], calls: ['site.test'] },
  hop: { outcome: ['AbortError', true], sent: [['https://site.test/cdn', 'GET', null]], calls: ['site.test', 'cdn.test'] },
};
test("a render's lookup ends with the request's abort or deadline, at the first request and at each hop", async () => {
  expect(await lookups()).toEqual(LOOKUPS);
});
test("seed: a render's lookup that waits for the resolver past an abort is refused", async () => {
  const seeded = await lookups([['addresses = await (signal ? Promise.race([resolve(host), new Promise((_, ended) => signal.addEventListener(\'abort\', stop = () => ended(signal.reason), { once: true }))]) : resolve(host));', 'addresses = await resolve(host);']]);
  // Each waits out the slow lookup before it ends.
  expect([seeded.during.outcome, seeded.deadline.outcome, seeded.hop.outcome]).toEqual([['AbortError', false], ['FetchError Timeout: the request timed out after 20 ms', false], ['AbortError', false]]);
});
test("seed: a render's lookup that takes an abort for a failed lookup is refused", async () => {
  const seeded = await lookups([['    if (signal?.aborted) throw signal.reason;\n    throw new FetchError(\'Network\'', '    throw new FetchError(\'Network\'']]);
  expect([seeded.during.outcome, seeded.deadline.outcome, seeded.hop.outcome]).toEqual([
    ['FetchError Network: site.test did not resolve', true], ['FetchError Network: site.test did not resolve', true], ['FetchError Network: cdn.test did not resolve', true]]);
});
test("seed: a render's lookup asked after its request was aborted is refused", async () => {
  const seeded = await lookups([['  signal?.throwIfAborted();\n  let addresses, stop;', '  let addresses, stop;']]);
  expect(seeded.before.calls).toEqual(['site.test']);
});

// A 307 or 308 sends the body again: a `Request`'s from a copy taken before the first hop, at each such hop; only a
// stream the init gave, read once, is refused. A followed redirect answers `redirected`, and so does its clone.
const REPLAYED = { 'https://site.test/form7': [307, '/step8'], 'https://site.test/step8': [308, '/done'] };
const postRequest = ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS['https://site.test']), new Request('https://site.test/form7', { method: 'POST', body: 'payload' }))
  .then(r => [...answer(r), r.clone().redirected]);
const postStream = ({ fetchWith, createGrantSet }) => fetchWith(createGrantSet(GRANTS['https://site.test']), 'https://site.test/form7',
  { method: 'POST', body: new ReadableStream({ start(c) { c.enqueue(new TextEncoder().encode('streamed')); c.close(); } }), duplex: 'half' });
test("a render's 307 and 308 send a Request's body again, refuse a stream read once, and answer redirected on a clone", async () => {
  expect({ request: await renderHops([], REPLAYED, {}, postRequest), stream: await renderHops([], REPLAYED, {}, postStream) }).toEqual({
    request: {
      outcome: [200, 'https://site.test/done', true, true],
      sent: [['https://site.test/form7', 'POST', 'payload'], ['https://site.test/step8', 'POST', 'payload'], ['https://site.test/done', 'POST', 'payload']],
    },
    stream: { outcome: 'FetchError Network: a redirect cannot send a streamed body again', sent: [['https://site.test/form7', 'POST', 'streamed']] },
  });
});
test("seed: a 307 that keeps no copy of a Request's body is refused", async () => {
  const seeded = await renderHops([['let replay = body === undefined && request?.body ? request.clone() : null;', 'let replay = null;']], REPLAYED, {}, postRequest);
  expect(seeded.sent.slice(1)).toEqual([['https://site.test/step8', 'POST', null], ['https://site.test/done', 'POST', null]]);
});
test("seed: a redirected response whose clone answers not redirected is refused", async () => {
  const seeded = await renderHops([['    clone: { value() { return markRedirected(clone.call(this)); }, configurable: true, writable: true },\n', '']], REPLAYED, {}, postRequest);
  expect(seeded.outcome).toEqual([200, 'https://site.test/done', true, false]);
});

test("pinned transport rejects malformed responses, ignores inherited Content-Encoding names, keeps 300 and clone().url, and aborts stalled uploads", async () => {
  const { connectFetch, CONNECT: key } = await import('./pinned-fetch.mjs');
  const { createServer: createNetServer } = await import('node:net');
  const { createServer: createHttpServer } = await import('node:http');
  // 1. Raw sockets: invalid header char rejects cleanly; DEL in statusText never crashes the process.
  const badHeader = createNetServer(sock => {
    sock.once('data', () => sock.end('HTTP/1.1 200 OK\r\nX-A: b\x00c\r\nContent-Length: 2\r\n\r\nhi'));
  });
  const badStatus = createNetServer(sock => {
    sock.once('data', () => sock.end('HTTP/1.1 200 O\x7fK\r\nContent-Length: 2\r\n\r\nhi'));
  });
  await new Promise(ok => badHeader.listen(0, '127.0.0.1', ok));
  await new Promise(ok => badStatus.listen(0, '127.0.0.1', ok));
  // 2. HTTP server for inherited Content-Encoding, 300 with Location and 302 without Location under redirect:'error', and clone().url.
  const good = createHttpServer((req, res) => {
    if (req.url === '/enc') res.writeHead(200, { 'content-encoding': 'constructor' }).end('raw');
    else if (req.url === '/choices') res.writeHead(300, { location: '/other' }).end('pick');
    else if (req.url === '/bare302') res.writeHead(302).end();
    else if (req.url === '/echo') {
      const chunks = [];
      req.on('data', d => chunks.push(d));
      req.on('end', () => res.writeHead(200).end(Buffer.concat(chunks)));
    }
    else res.writeHead(200).end('ok');
  });
  await new Promise(ok => good.listen(0, '127.0.0.1', ok));
  try {
    const hdrRes = await connectFetch(`http://rebind.test:${badHeader.address().port}/x`, { redirect: 'manual', [key]: ['127.0.0.1'] })
      .then(() => 'ok', e => e.name);
    expect(hdrRes).toBe('TypeError');
    const stRes = await connectFetch(`http://rebind.test:${badStatus.address().port}/x`, { redirect: 'manual', [key]: ['127.0.0.1'] })
      .then(r => ['ok', r.status], e => ['err', e.name]);
    expect(stRes[0] === 'err' ? stRes[1] === 'TypeError' : stRes[1] === 200).toBe(true);
    // Callback throw guard: a Response construction failure inside the HTTP response callback rejects cleanly.
    const { connectFetch: throwingFetch } = await seededModule(resolve(ROOT, 'host/web-js/pinned-fetch.mjs'), [
      ['const response = new Response(', 'const response = (() => { throw new TypeError("invalid statusText"); })('],
    ]);
    const caught = await throwingFetch(`http://rebind.test:${good.address().port}/ok`, { redirect: 'manual', [key]: ['127.0.0.1'] })
      .then(() => 'ok', e => `${e.name}: ${e.message}`);
    expect(caught).toBe('TypeError: invalid statusText');
    const enc = await connectFetch(`http://rebind.test:${good.address().port}/enc`, { redirect: 'manual', [key]: ['127.0.0.1'] });
    const encClone = enc.clone();
    expect([enc.status, await enc.text(), enc.url, encClone.url, await encClone.text()]).toEqual([200, 'raw', `http://rebind.test:${good.address().port}/enc`, `http://rebind.test:${good.address().port}/enc`, 'raw']);
    // Seed: plain-object DECODE picks up Object.prototype.constructor for Content-Encoding: constructor and fails.
    const { connectFetch: protoDecode } = await seededModule(resolve(ROOT, 'host/web-js/pinned-fetch.mjs'), [
      ['const DECODE = Object.assign(Object.create(null), {', 'const DECODE = ({'],
    ]);
    const badDecode = await protoDecode(`http://rebind.test:${good.address().port}/enc`, { redirect: 'manual', [key]: ['127.0.0.1'] })
      .then(() => 'ok', e => e.name);
    expect(badDecode).toBe('TypeError');
    const choices = await connectFetch(`http://rebind.test:${good.address().port}/choices`, { redirect: 'error', [key]: ['127.0.0.1'] });
    expect([choices.status, await choices.text()]).toEqual([300, 'pick']);
    const bare302 = await connectFetch(`http://rebind.test:${good.address().port}/bare302`, { redirect: 'error', [key]: ['127.0.0.1'] })
      .then(() => 'ok', e => e.name);
    expect(bare302).toBe('TypeError');
    // 3. Stalled upload stream aborts promptly and cancels its source when signal fires.
    const ctrl = new AbortController();
    setTimeout(() => ctrl.abort(), 20);
    let cancelled = false;
    const stalled = new ReadableStream({ start() {}, cancel() { cancelled = true; } });
    const t0 = performance.now();
    const aborted = await connectFetch(`http://rebind.test:${good.address().port}/up`, { method: 'POST', body: stalled, redirect: 'manual', signal: ctrl.signal, [key]: ['127.0.0.1'] })
      .then(() => ['ok', false], e => [e.name, performance.now() - t0 < 500]);
    expect([aborted, cancelled, stalled.locked]).toEqual([['AbortError', true], true, false]);
    // 3b. readStreamBytes rejects with signal.reason (never resolves partial bytes) when aborted after delivering a chunk.
    const { readStreamBytes } = await import('../web/address-space.js');
    const partialCtrl = new AbortController();
    let partialCancelled = false;
    const partialReason = new Error('stopped-mid-stream');
    const partialStream = new ReadableStream({
      start(c) { c.enqueue(new Uint8Array([42])); setTimeout(() => partialCtrl.abort(partialReason), 10); },
      cancel() { partialCancelled = true; },
    });
    const partialOut = await readStreamBytes(partialStream, partialCtrl.signal).then(b => ['ok', b], e => ['err', e]);
    expect([partialOut, partialCancelled, partialStream.locked]).toEqual([['err', partialReason], true, false]);
    // 4. All supported chunk types (Uint8Array, nonzero-offset view, raw ArrayBuffer, non-ASCII string)
    // yield the same bytes in pinned fetch and 307/308 redirect replay.
    const encUtf8 = s => new TextEncoder().encode(s);
    const backing = encUtf8('XXdv-XX').buffer;
    const multiStream = () => new ReadableStream({
      start(c) {
        c.enqueue(encUtf8('u8-'));
        c.enqueue(new DataView(backing, 2, 3));
        c.enqueue(encUtf8('ab-').buffer);
        c.enqueue('é');
        c.close();
      },
    });
    const echoed = await connectFetch(`http://rebind.test:${good.address().port}/echo`, { method: 'POST', body: multiStream(), redirect: 'manual', [key]: ['127.0.0.1'] });
    expect([echoed.status, new Uint8Array(await echoed.arrayBuffer())]).toEqual([200, encUtf8('u8-dv-ab-é')]);
    const abReplay = await renderHops([], REPLAYED, {}, ({ fetchWith, createGrantSet }) =>
      fetchWith(createGrantSet(GRANTS['https://site.test']), new Request('https://site.test/form7', { method: 'POST', body: multiStream(), duplex: 'half' })).then(answer));
    expect(abReplay.sent).toEqual([
      ['https://site.test/form7', 'POST', 'u8-dv-ab-é'],
      ['https://site.test/step8', 'POST', 'u8-dv-ab-é'],
      ['https://site.test/done', 'POST', 'u8-dv-ab-é'],
    ]);
  } finally { badHeader.close(); badStatus.close(); good.close(); }
});

test("a render's asset read preserves caller identity and checks private IP literals and .local hosts", async () => {
  const assetBy = origin => ({ fetchWith, createGrantSet }) =>
    fetchWith(createGrantSet(GRANTS.named), '/assets/icon.png', {}, null, 'follow', undefined, origin).then(answer);
  const at = { 'site.test': ['169.254.7.7'] };
  expect(await renderHops([], {}, at, assetBy('app'))).toEqual({ outcome: [200, 'https://site.test/assets/icon.png', false], sent: [['https://site.test/assets/icon.png', 'GET', null]] });
  expect(await renderHops([], {}, at, assetBy('tool'))).toEqual({ outcome: 'FetchError Refused: NotAllowedError: site.test resolves to a local address: person-required', sent: [] });
  expect(await renderHops([], {}, at, assetBy('wake'))).toEqual({ outcome: 'FetchError Refused: NotAllowedError: site.test resolves to a local address: person-required', sent: [] });
  // Private literal origin without grant is refused; public literal origin passes; .local resolves & pins and refuses metadata.
  const runAt = async (pageHref, grants, resolver = {}) => {
    const saved = { fetch: globalThis.fetch, document: globalThis.document, location: globalThis.location, render: globalThis.__exactRender, addresses: globalThis.__exactAddresses };
    const sent = [], pins = [];
    globalThis.fetch = async (input, init = {}) => {
      const url = input instanceof Request ? input.url : String(input);
      sent.push(url);
      pins.push(init[Symbol.for('exact.connect')]);
      return Object.defineProperty(new Response('ok', { status: 200 }), 'url', { value: url });
    };
    globalThis.__exactAddresses = async host => resolver[host] ?? ['203.0.113.7'];
    globalThis.__exactRender = true;
    const page = pageAt(pageHref);
    globalThis.document = { baseURI: 'http://render.invalid/', URL: page.url };
    globalThis.location = page.location;
    const { dir, module } = await admission([], grants);
    try {
      let outcome;
      try { outcome = answer(await module.fetchWith(module.createGrantSet(grants), '/assets/icon.png')); }
      catch (e) { outcome = e.kind ? `${e.name} ${e.kind}: ${e.message}` : e.name; }
      return { outcome, sent, pins };
    } finally {
      for (const [k, v] of Object.entries({ fetch: saved.fetch, document: saved.document, location: saved.location, __exactRender: saved.render, __exactAddresses: saved.addresses }))
        if (v === undefined) delete globalThis[k]; else globalThis[k] = v;
      rmSync(dir, { recursive: true, force: true });
    }
  };
  expect(await runAt('http://127.0.0.1:8080/page', GRANTS['https://site.test'])).toEqual({
    outcome: 'FetchError Refused: NotAllowedError: 127.0.0.1 resolves to a loopback address, which its grant does not reach', sent: [], pins: [],
  });
  expect(await runAt('http://169.254.169.254/page', GRANTS['https://site.test'])).toEqual({
    outcome: 'FetchError Refused: NotAllowedError: 169.254.169.254 resolves to a local address, which its grant does not reach', sent: [], pins: [],
  });
  expect(await runAt('http://203.0.113.7/page', GRANTS['https://site.test'])).toEqual({
    outcome: [200, 'http://203.0.113.7/assets/icon.png', false], sent: ['http://203.0.113.7/assets/icon.png'], pins: [undefined],
  });
  const mdns = ['printer', 'local'].join('.');
  expect(await runAt(`http://${mdns}/page`, GRANTS['https://site.test'], { [mdns]: ['169.254.169.254'] })).toEqual({
    outcome: `FetchError Refused: NotAllowedError: ${mdns} resolves to a local address, which its grant does not reach`, sent: [], pins: [],
  });
  const localGrant = grantSet(`net.fetch http://${mdns}`);
  expect(await runAt(`http://${mdns}/page`, localGrant, { [mdns]: ['169.254.7.7'] })).toEqual({
    outcome: [200, `http://${mdns}/assets/icon.png`, false], sent: [`http://${mdns}/assets/icon.png`], pins: [['169.254.7.7']],
  });
});
