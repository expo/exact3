import { expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import * as crawl from '../crawl.mjs';
import * as generations from '../generations.mjs';
import * as serve from '../serve.mjs';
import * as render from '../../web-js/render.mjs';
import { seededModule } from './seeded-module.mjs';

const seeded = (name, edits) => seededModule(resolve(import.meta.dir, '..', name), edits);

// One URL per page (LLP 1048.000 D7, D11): `serve` answers a page's path spelled with an empty segment with a 301 to
// the page's own path, its query kept, and the build refuses a page whose file a literal route's URL is also served
// from. The build is a stand-in: a route table, a shell and the pages made at build.
const ROUTE_TABLE = [
  { pattern: '/', render: 'build' },
  { pattern: '/live', render: 'request' },
  { pattern: '/docs', render: 'build' },
  { pattern: '/drawn', render: 'client' },
  { pattern: '/items/:id', render: 'client' },
];
function standIn(dist, routes = ROUTE_TABLE, receipt = null) {
  mkdirSync(resolve(dist, 'docs'), { recursive: true });
  writeFileSync(resolve(dist, 'routes.json'), JSON.stringify({ routes }));
  writeFileSync(resolve(dist, 'shell.html'), '<!doctype html><base href="/"><div id="exact-root"></div>');
  writeFileSync(resolve(dist, 'index.html'), '<!doctype html><base href="/"><p>home</p>');
  writeFileSync(resolve(dist, 'docs/index.html'), '<!doctype html><base href="/"><p>docs</p>');
  if (receipt) writeFileSync(resolve(dist, '.exact-build.json'), JSON.stringify({ files: receipt }));
  return dist;
}
// A request with its target exactly as given (a client's `fetch` would parse `//live` and send `/live`): the answer's
// status and `Location` (null where it has none).
function ask(port, method, target) {
  return new Promise((ok, fail) => {
    let head = '';
    const socket = connect(port, '127.0.0.1', () => socket.write(`${method} ${target} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/html\r\nConnection: close\r\n\r\n`));
    socket.setTimeout(3000, () => socket.destroy(new Error('no answer')));
    socket.on('data', d => { head += d.toString('latin1'); });
    socket.on('error', fail);
    socket.on('close', () => {
      const lines = head.split('\r\n\r\n', 1)[0].split('\r\n');
      const location = lines.slice(1).find(l => /^location:/i.test(l));
      ok([Number(lines[0].split(' ')[1]), location ? location.slice(location.indexOf(':') + 1).trim() : null]);
    });
  });
}
async function served(paths, { serveBuildTree } = serve, { routes = ROUTE_TABLE, pages = null } = {}) {
  const dist = standIn(mkdtempSync(resolve(tmpdir(), 'exact-one-url-')), routes);
  const server = createServer((req, res) => serveBuildTree(dist, req, res, { pages }));
  await new Promise(ok => server.listen(0, '127.0.0.1', ok));
  try {
    const out = {};
    for (const [method, path] of paths) {
      out[`${method} ${path}`] = await ask(server.address().port, method, path);
    }
    return out;
  } finally {
    await new Promise(ok => server.close(ok));
    rmSync(dist, { recursive: true, force: true });
  }
}

test("a page's path with an empty segment is a 301 to the page's own, its query kept", async () => {
  expect(await served([
    ['GET', '/live//'], ['GET', '/live/?q=1'], ['HEAD', '/drawn//'], ['GET', '/items//7?x=y'], ['GET', '/docs/'], ['GET', '/docs//'],
    ['POST', '/live/'], ['GET', '/live'], ['GET', '/nowhere//'],
  ])).toEqual({
    'GET /live//': [301, '/live'],
    'GET /live/?q=1': [301, '/live?q=1'],
    'HEAD /drawn//': [301, '/drawn'],
    'GET /items//7?x=y': [301, '/items/7?x=y'],
    // A directory's page made at build for its route is that route's, at the route's own path.
    'GET /docs/': [301, '/docs'],
    'GET /docs//': [301, '/docs'],
    // Only a read is redirected; a path no route matches stays a miss.
    'POST /live/': [404, null],
    'GET /live': [200, null],
    'GET /nowhere//': [404, null],
  });
}, 30000);

// The request target as sent: `//live` is the path `/live` with an empty first segment, never host `live` and path `/`.
const LEADING = [['GET', '//live'], ['GET', '///items/7'], ['GET', '//evil.test/live'], ['GET', '//?q=1'], ['GET', '/%2F%2Fevil.test//'], ['GET', '/items//%2Fevil.test']];
test('a path with leading empty segments redirects to its page, and a redirect never names another host', async () => {
  expect(await served(LEADING)).toEqual({
    'GET //live': [301, '/live'],
    'GET ///items/7': [301, '/items/7'],
    // `/evil.test/live` is no page: a miss, never `/live`.
    'GET //evil.test/live': [404, null],
    'GET //?q=1': [301, '/?q=1'],
    'GET /%2F%2Fevil.test//': [404, null],
    'GET /items//%2Fevil.test': [301, '/items/%2Fevil.test'],
  });
}, 30000);

// Every build writes the root's index.html, so `//` is the root's page spelled with an empty segment, whatever the
// root's render policy: a client's, a request's or a cached one is redirected as one made at build is.
const rooted = render => ROUTE_TABLE.map(r => (r.pattern === '/' ? { ...r, render } : r));
test("the root's path with an empty segment redirects to the root, whatever its render policy", async () => {
  const out = {};
  for (const render of ['client', 'request', 'cached']) out[render] = await served([['GET', '//?q=1'], ['GET', '//']], serve, { routes: rooted(render) });
  const redirected = { 'GET //?q=1': [301, '/?q=1'], 'GET //': [301, '/'] };
  expect(out).toEqual({ client: redirected, request: redirected, cached: redirected });
}, 30000);

test("seed: a root redirect that yields to the root's index.html is refused", async () => {
  // (`serveBuildTree` reaches the file rule through generations.mjs, so the seeded rule is asked directly)
  const { buildTreeFile } = await seeded('serve.mjs', [["(!index || own.render === 'build' || one === '/')", "(!index || own.render === 'build')"]]);
  const dist = standIn(mkdtempSync(resolve(tmpdir(), 'exact-one-url-')), rooted('client'));
  try {
    const look = rule => { const { status, location, route } = rule(dist, '//', 'text/html', { miss: true }); return { status, location, route }; };
    expect(look(serve.buildTreeFile)).toEqual({ status: 301, location: '/', route: undefined });
    // The root's index.html at a second URL.
    expect(look(buildTreeFile)).toEqual({ status: undefined, location: undefined, route: '//index.html' });
  } finally { rmSync(dist, { recursive: true, force: true }); }
}, 30000);

// A render per request (here the notfound route's) is given the request's path: a target that begins with two
// slashes is that path at the render's stand-in origin (render.mjs `pageAt`), never a host and its path, so it never
// draws another route's page. The stand-in render draws `/live` at its path and the notfound page anywhere else.
const draws = pageAt => async (_, location) => pageAt(location).location.pathname === '/live'
  ? { status: 200, html: '<p>live</p>', cacheControl: 'no-store' } : { status: 404, html: '<p>missing</p>', cacheControl: 'no-store' };
const RENDERED_MISS = [...ROUTE_TABLE, { name: 'missing', pattern: '/404', notfound: true, render: 'request' }];
test('a render per request draws a target with leading empty segments at its own path, never at the host it seems to name', async () => {
  expect(await served([['GET', '//evil.test/live'], ['GET', '/live']], serve, { routes: RENDERED_MISS, pages: draws(render.pageAt) }))
    .toEqual({ 'GET //evil.test/live': [404, null], 'GET /live': [200, null] });
}, 30000);

test("seed: a render that parses its path as a URL reference is refused", async () => {
  const { pageAt } = await seededModule(resolve(import.meta.dir, '../../web-js/render.mjs'), [
    ["new URL(`http://render.invalid${location.startsWith('/') ? '' : '/'}${location}`)", "new URL(location, 'http://render.invalid')"]]);
  // `/live`'s page at a second URL.
  expect(await served([['GET', '//evil.test/live']], serve, { routes: RENDERED_MISS, pages: draws(pageAt) })).toEqual({ 'GET //evil.test/live': [200, null] });
}, 30000);

test('seed: a request target parsed as a URL reference is refused', async () => {
  const module = await seeded('serve.mjs', [["if (typeof raw !== 'string' || !raw.startsWith('//')) return webRequestURL(raw);", 'return webRequestURL(raw);']]);
  const out = await served(LEADING.slice(0, 4), module);
  // `//live` answered as `/`, `///items/7` as `/7`, `//evil.test/live` as `/live`.
  expect(out).toEqual({ 'GET //live': [200, null], 'GET ///items/7': [404, null], 'GET //evil.test/live': [200, null], 'GET //?q=1': [404, null] });
}, 30000);

test('seed: a path with an empty segment served as a page of its own is refused', async () => {
  const module = await seeded('serve.mjs', [["  if (r.status === 301) { res.writeHead(", "  if (false) { res.writeHead("]]);
  const out = await served([['GET', '/live//']], module);
  // (the redirect's status, sent with no page to go to)
  expect(out['GET /live//']).toEqual([301, null]);
}, 30000);

// Under a mount (`base`), under a generation's prefix and for a drive's pinned generation, the redirect stays there,
// and it is the answer of the generation asked for: a swap during the look does not answer from the new build.
async function generationCase(look, from = generations) {
  const top = mkdtempSync(resolve(tmpdir(), 'exact-one-url-gen-')), dist = resolve(top, 'dist');
  try {
    standIn(dist, ROUTE_TABLE, { old: 1 });
    const old = generations.generationOf(dist);
    // The next build declares `/x`, which the pinned one does not.
    const next = standIn(resolve(top, 'next'), [...ROUTE_TABLE, { pattern: '/x', render: 'client' }], { next: 2 });
    const swap = () => { mkdirSync(`${dist}.gen`); renameSync(dist, resolve(`${dist}.gen`, old)); renameSync(next, dist); };
    return await look({ servedFile: from.servedFile, dist, old, swap });
  } finally { rmSync(top, { recursive: true, force: true }); }
}
const pick = ({ status, location }) => (status === 301 ? { status, location } : { status });
const SWAPPED = async ({ servedFile, dist, old, swap }) => {
  const asked = servedFile(dist, '/x//', 'text/html', { pinned: old });
  swap();
  return pick(await asked);
};

test('a redirect keeps the mount and the generation it was asked under', async () => {
  const out = await generationCase(async ({ servedFile, dist, old }) => ({
    old,
    mounted: pick(await servedFile(dist, '/app//docs', 'text/html', { base: '/app/' })),
    mountedItem: pick(await servedFile(dist, '/app/items//7', 'text/html', { base: '/app/' })),
    generation: pick(await servedFile(dist, `/.exact/gen/${old}//live`, 'text/html')),
    pinned: pick(await servedFile(dist, '/live//', 'text/html', { pinned: old })),
  }));
  expect(out).toEqual({
    old: expect.stringMatching(/^[0-9a-f]{32}$/),
    mounted: { status: 301, location: '/app/docs' },
    mountedItem: { status: 301, location: '/app/items/7' },
    generation: { status: 301, location: `/.exact/gen/${out.old}/live` },
    pinned: { status: 301, location: '/live' },
  });
}, 30000);

test('seed: a redirect that drops the mount or generation it was asked under is refused', async () => {
  const module = await seeded('generations.mjs', [['location: pathname.slice(0, pathname.length - location.length) + found.location }', 'location: found.location }']]);
  expect(await generationCase(async ({ servedFile, dist, old }) => [
    pick(await servedFile(dist, '/app//docs', 'text/html', { base: '/app/' })),
    pick(await servedFile(dist, `/.exact/gen/${old}//live`, 'text/html')),
  ], module)).toEqual([{ status: 301, location: '/docs' }, { status: 301, location: '/live' }]);
}, 30000);

test('a swap during the look answers from the pinned generation, never with the new build\'s redirect', async () => {
  expect(await generationCase(SWAPPED)).toEqual({ status: 404 });
}, 30000);

test('seed: a redirect returned without checking the generation after the look is refused', async () => {
  const anchor = "      if (found?.status === 503) return 'busy'; // (its route table unreadable: serve.mjs `buildTreeFile`)\n";
  const module = await seeded('generations.mjs', [[anchor, anchor + '      if (found?.status === 301) return found;\n']]);
  expect(await generationCase(SWAPPED, module)).toEqual({ status: 301, location: '/x' });
}, 30000);

const pages = (...locations) => locations.map(location => ({ location }));
const ROUTES = [
  { name: 'literal', pattern: '/product/a&b', render: 'client' },
  { name: 'served', pattern: '/product/c&d', render: 'request' },
  { name: 'mixed', pattern: '/product/a%26b&c', render: 'client' },
  { name: 'cased', pattern: '/product/e', render: 'build' },
  { name: 'product', pattern: '/product/:id', render: 'build' },
];
const refusal = (location, file, at, name) => `route \`product\` page ${JSON.stringify(location)} (value ${JSON.stringify(decodeURIComponent(location.split('/').pop()))}): its file ${file} is also served at ${JSON.stringify(at)}, which is route \`${name}\`'s. Give one of them another path`;

test("the build refuses a page whose file a literal route's URL is served from, by the file system's key", () => {
  const { buildPageFiles } = crawl;
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-one-url-pages-'));
  try {
    expect(() => buildPageFiles(dir, pages('/product/a%26b'), ROUTES)).toThrow(refusal('/product/a%26b', 'product/a&b/index.html', '/product/a&b', 'literal'));
    // Any spelling that maps to the literal's file: `/product/a%26b&c` is served from `product/a&b&c/index.html` too.
    expect(() => buildPageFiles(dir, pages('/product/a%26b%26c'), ROUTES)).toThrow(refusal('/product/a%26b%26c', 'product/a&b&c/index.html', '/product/a%26b&c', 'mixed'));
    expect(() => buildPageFiles(dir, pages('/product/a&b%26c'), ROUTES)).toThrow(refusal('/product/a&b%26c', 'product/a&b&c/index.html', '/product/a%26b&c', 'mixed'));
    // Where the file system folds case, a page another case of a literal's path takes its file.
    expect(() => buildPageFiles(dir, pages('/product/E'), ROUTES, undefined, 'darwin')).toThrow(refusal('/product/E', 'product/E/index.html', '/product/e', 'cased'));
    // A literal rendered per request gets its own page from the server; another value, or another case where the file
    // system keeps case, is written; the literal's own page is its own.
    expect(buildPageFiles(dir, pages('/product/c%26d', '/product/x', '/product/E', '/product/e'), ROUTES, undefined, 'linux'))
      .toEqual(['product/c&d/index.html', 'product/x/index.html', 'product/E/index.html', 'product/e/index.html']);
    // A literal's own page, though a parameter route before it in the table matches its path too.
    expect(buildPageFiles(dir, pages('/product/e'), [ROUTES[4], ROUTES[3]], undefined, 'darwin')).toEqual(['product/e/index.html']);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("seed: a build that writes a literal route's file for a parameter's page is refused", async () => {
  const { buildPageFiles } = await seeded('crawl.mjs', [['literal = page.notfound ? null : literals.get(key)?.find(', 'literal = null && literals.get(key)?.find(']]);
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-one-url-pages-'));
  try { expect(buildPageFiles(dir, pages('/product/a%26b%26c', '/product/a%26b'), ROUTES, undefined, 'linux')).toEqual(['product/a&b&c/index.html', 'product/a&b/index.html']); }
  finally { rmSync(dir, { recursive: true, force: true }); }
});

// Two literal routes whose files the file system takes for one (darwin folds case): the page made at build for one is
// refused whichever the table declares first.
const CASED = [{ name: 'drawn', pattern: '/product/e', render: 'client' }, { name: 'built', pattern: '/product/E', render: 'build' }];
const casedRefusal = `route \`built\` page "/product/E": its file product/E/index.html is also served at "/product/e", which is route \`drawn\`'s. Give one of them another path`;
test("a literal route's page is refused where another literal's URL is served from its file, in either order", () => {
  const { buildPageFiles } = crawl;
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-one-url-pages-'));
  try {
    for (const routes of [CASED, [...CASED].reverse()]) expect(() => buildPageFiles(dir, pages('/product/E'), routes, undefined, 'darwin')).toThrow(casedRefusal);
    // Where the file system keeps case, each is its own file.
    expect(buildPageFiles(dir, pages('/product/E'), CASED, undefined, 'linux')).toEqual(['product/E/index.html']);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('seed: a build that keeps one literal route per file key is refused', async () => {
  const { buildPageFiles } = await seeded('crawl.mjs', [['(literals.get(key) ?? literals.set(key, []).get(key)).push({ route: r, at });', 'literals.set(key, [{ route: r, at }]);']]);
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-one-url-pages-'));
  // The client route declared first is forgotten, and its file written for the other's page.
  try { expect(buildPageFiles(dir, pages('/product/E'), CASED, undefined, 'darwin')).toEqual(['product/E/index.html']); }
  finally { rmSync(dir, { recursive: true, force: true }); }
});
