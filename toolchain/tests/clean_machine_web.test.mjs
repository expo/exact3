// The published `delivery.js` of each clean-machine build stages, refuses and rolls back the same
// signed releases as `delivery/tests/clean_machine.rs` (LLP 1172.014 E1, E4, E5; LLP 1207 D5).
// `toolchain/tests/clean_machine_test.py` builds Notes and Shop with the installed prebuilt CLI,
// signs their releases, serves them on a loopback origin and runs this file with
// `EXACT_CLEAN_MACHINE_VECTORS` naming what it wrote; without it every test is skipped. Each
// app's module is the `delivery.js` its build published; it verifies with Bun's WebCrypto and
// fetches `update.json` and the blobs beside it from the origin its published `delivery.json`
// names. Each step publishes one signed release as that `update.json`. A page load is a client
// over one origin's storage: a `localStorage` that refuses a write past 5 Mi UTF-16 code units,
// as browsers do, a CacheStorage, and the origin lock, all in memory.
// A boot runs the selected release's first page in Chromium: a loopback server answers each path
// from the release through its route table, and the app's sources from its `data/` replies. Each
// module the import map lists must match its integrity. The boot fails on any page or console
// error, before first pixel, and passes once the page shows text only its scripts render.
import { afterAll, expect, test } from 'bun:test';
import { copyFileSync, readFileSync, readdirSync } from 'node:fs';
import { extname, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { suiteBrowser } from '../../tools/browser/launch.mjs';

const vectorsPath = process.env.EXACT_CLEAN_MACHINE_VECTORS;
const vectors = vectorsPath ? JSON.parse(readFileSync(vectorsPath, 'utf8')) : null;
const names = vectors ? Object.keys(vectors.apps).sort() : [];
const STABILITY_MS = 30_000;
const LOCAL_STORAGE_QUOTA = 5 * 1024 * 1024;
// What each app's first page fetches, answered from its `data/` replies, and the text its scripts
// render from them in every release.
const APPS = {
  notes: {
    reply: (request) => (request.url() === 'https://notes.example/notes' ? 'notes.json' : null),
    ready: 'Groceries',
  },
  shop: {
    reply: (request) =>
      request.method() === 'POST' && JSON.parse(request.postData() ?? '{}').operationName === 'Home' ? 'home.json' : null,
    ready: 'Best sellers',
  },
};
let browser = null;
afterAll(() => browser?.close());

function files(root, dir = root, out = {}) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) files(root, path, out);
    else out[path.slice(root.length + 1)] = new Uint8Array(readFileSync(path));
  }
  return out;
}

const hex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
const sha256 = async (bytes) => new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));

// An origin's CacheStorage: named caches of response bodies by request URL.
function memoryCaches() {
  const stores = new Map();
  const urlOf = (request) => (typeof request === 'string' ? request : request.url);
  return {
    stores,
    async open(name) {
      if (!stores.has(name)) stores.set(name, new Map());
      const entries = stores.get(name);
      return {
        async match(request) {
          const body = entries.get(urlOf(request));
          return body ? new Response(body.slice()) : undefined;
        },
        async put(request, response) {
          entries.set(urlOf(request), new Uint8Array(await response.arrayBuffer()));
        },
        async keys() {
          return [...entries.keys()].map((url) => new Request(url));
        },
        async delete(request) {
          return entries.delete(urlOf(request));
        },
      };
    },
  };
}

// One origin's storage: `localStorage` with the browsers' quota, its CacheStorage unless
// `cacheStorage` is false, and the origin's exclusive lock.
function originStorage({ cacheStorage = true } = {}) {
  const map = new Map();
  const used = () => [...map].reduce((n, [k, v]) => n + k.length + v.length, 0);
  let tail = Promise.resolve();
  const lock = (_name, fn) => {
    const run = tail.then(fn);
    tail = run.catch(() => {});
    return run;
  };
  return {
    lock,
    used,
    caches: cacheStorage ? memoryCaches() : undefined,
    getItem: (k) => (map.has(k) ? map.get(k) : null),
    setItem(k, v) {
      const value = String(v);
      const held = map.has(k) ? k.length + map.get(k).length : 0;
      if (used() - held + k.length + value.length > LOCAL_STORAGE_QUOTA) {
        throw new DOMException('localStorage quota exceeded', 'QuotaExceededError');
      }
      map.set(k, value);
    },
  };
}

// The SHA-256 of every body the origin's CacheStorage holds.
async function cachedDigests(storage) {
  const out = [];
  for (const entries of storage.caches?.stores.values() ?? []) {
    for (const body of entries.values()) out.push(hex(await sha256(body)));
  }
  return out.sort();
}

async function appOf(name) {
  const app = vectors.apps[name];
  const delivery = await import(pathToFileURL(app.module).href);
  const bootstrap = JSON.parse(readFileSync(app.bootstrap, 'utf8'));
  return { name, ...app, delivery, bootstrap, embeddedFiles: files(app.embedded) };
}

// Makes the release under `label` the one the origin serves as the app's `update.json`.
function publish(app, label) {
  const file = new URL(app.bootstrap.origin).pathname.split('/').pop();
  copyFileSync(app.releases[label].metadata, join(app.origin, file));
}

// One page load of the app: a client over the origin's storage, launched to render its release.
async function load(app, storage, options = {}) {
  load.tabs = (load.tabs ?? 0) + 1;
  globalThis.caches = storage.caches;
  const client = app.delivery.createDeliveryClient({
    bootstrap: app.bootstrap,
    storage,
    lock: storage.lock,
    tabId: `tab-${load.tabs}`,
    ...options,
  });
  const launched = await client.launch();
  return { client, launched };
}

// `sha256-` and the unpadded URL-safe Base64 of the digest, as the build names integrity.
async function integrity(bytes) {
  const base64 = btoa(String.fromCharCode(...(await sha256(bytes))));
  return `sha256-${base64.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')}`;
}

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json', '.css': 'text/css' };
const CORS = { 'access-control-allow-origin': '*', 'access-control-allow-headers': '*', 'access-control-allow-methods': '*' };

// Boots the selected release in Chromium and returns the text its first page shows once its
// scripts have rendered `ready`. Each path is read from the release; `/` is the document the
// route table names for it. The page's `delivery.js` is answered empty: the client under test
// is the harness's. `seed === 'throwing'` makes the page's entry point, its first plain
// `<script>`, throw before anything else it runs.
async function boot(app, client, { seed = null } = {}) {
  const open = (name) => client.openAsset(name, app.embeddedFiles);
  const text = async (name) => new TextDecoder('utf-8', { fatal: true }).decode(await open(name));
  const document = JSON.parse(await text('routes.json')).find((row) => row.pattern === '/')?.document;
  if (!document) throw new Error('routes.json names no document for /');
  let page = await text(document);
  if (!page.includes(app.marker)) throw new Error(`${app.name}: ${document} lacks ${app.marker}`);
  const map = page.match(/<script type="importmap">(.*?)<\/script>/s);
  for (const [path, expected] of Object.entries(map ? JSON.parse(map[1]).integrity : {})) {
    const name = path.replace(/^\//, '');
    if ((await integrity(await open(name))) !== expected) throw new Error(`${name}: integrity mismatch`);
  }
  if (seed === 'throwing') {
    if (!page.includes('<script>')) throw new Error(`${document} has no entry point to seed`);
    page = page.replace('<script>', () => '<script>throw new Error("seeded: the entry point throws");');
  }
  const server = Bun.serve({
    hostname: '127.0.0.1',
    port: 0,
    async fetch(request) {
      const path = new URL(request.url).pathname;
      const name = path === '/' ? document : decodeURIComponent(path.slice(1));
      const headers = { 'content-type': TYPES[extname(name)] ?? 'application/octet-stream' };
      if (name === document) return new Response(page, { headers });
      if (name === 'delivery.js') return new Response('', { headers });
      try {
        return new Response(await open(name), { headers });
      } catch {
        return new Response('', { status: 404 });
      }
    },
  });
  browser ??= await suiteBrowser('chromium');
  const tab = await (await browser.newContext()).newPage();
  const errors = [];
  tab.on('pageerror', (error) => errors.push(`${error.name}: ${error.message}`));
  tab.on('console', (message) => message.type() === 'error' && errors.push(message.text()));
  const { reply, ready } = APPS[app.name];
  await tab.route(/^https:\/\//, (route) => {
    const request = route.request();
    if (request.method() === 'OPTIONS') return route.fulfill({ status: 204, headers: CORS });
    const file = reply(request);
    if (!file) return route.fulfill({ status: 204, headers: CORS });
    const body = readFileSync(join(import.meta.dir, '../../apps', app.name, 'data', file));
    return route.fulfill({ status: 200, headers: { ...CORS, 'content-type': 'application/json' }, body });
  });
  try {
    await tab.goto(server.url.href);
    for (const deadline = Date.now() + 20_000; ; ) {
      if (errors.length) throw new Error(`${app.name}: ${document} failed before first pixel: ${errors.join('; ')}`);
      const shown = await tab.evaluate(() => document.body?.innerText ?? '');
      if (errors.length) throw new Error(`${app.name}: ${document} failed before first pixel: ${errors.join('; ')}`);
      if (shown.includes(ready)) return shown;
      if (Date.now() > deadline) throw new Error(`${app.name}: ${document} never showed ${ready}`);
      await sleep(25);
    }
  } finally {
    await tab.context().close();
    server.stop(true);
  }
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// The whole journey for one app over a fresh origin storage. `seed` breaks one claimed
// behaviour: 'tampered' changes one byte of sequence 2's first downloaded blob and
// 'throwing' makes sequence 2's entry point throw as its page starts. `realClock`
// blesses sequence 2 on the platform's clock after the 30-second window.
async function journey(app, storage, { seed = null, realClock = false } = {}) {
  const { v2 } = app.releases;
  const blobs = [];
  const blobsAt = new URL('./blobs/', app.bootstrap.origin).href;
  const blobFetcher = async (url, bytes) => {
    if (!url.startsWith(blobsAt)) throw new Error(`${url} is not beside the origin's update.json`);
    const data = await app.delivery.fetchBoundedBytes(url, bytes, { exact: true });
    if (seed === 'tampered' && blobs.length === 0) data[data.length >> 1] ^= 1;
    blobs.push(data.length);
    return data;
  };

  // (1) A cold load runs the embedded build, then stages and activates sequence 2.
  let { client, launched } = await load(app, storage, { blobFetcher });
  expect(launched.kind).toBe('embedded');
  expect(await boot(app, client)).not.toContain(app.shown);
  publish(app, 'v2');
  let staged;
  try {
    staged = await client.checkAndStageUpdate();
  } catch (error) {
    throw new Error(`${app.name}: stage sequence 2 before activation: ${error.message}`);
  }
  expect(staged).toEqual({ sequence: 2, manifest_sha256: v2.manifest_sha256 });

  // (2) The next load boots sequence 2 by its verified digest, and blesses it after the window.
  ({ client, launched } = await load(app, storage));
  expect([launched.kind, launched.sequence, launched.manifest_sha256]).toEqual(['staged', 2, v2.manifest_sha256]);
  expect(await boot(app, client, { seed })).toContain(app.shown);
  for (const [name, data] of Object.entries(files(app.updated))) {
    expect(await client.openAsset(name)).toEqual(data);
  }
  if (realClock) {
    await client.markFirstPixel();
    await sleep(STABILITY_MS + 50);
    await client.markHealthy();
  } else {
    await client.markFirstPixel(1_000);
    await client.markHealthy(1_000 + STABILITY_MS);
  }
  expect(client.status().stable).toBe(true);

  // (3) A forged targets signature, the signed sequence 1, a timestamp at sequence 1 bound to
  // sequence 2's targets and one at sequence 3 bound to sequence 1's are refused; 2 stays selected.
  ({ client, launched } = await load(app, storage));
  await client.markFirstPixel(1_000);
  publish(app, 'forged');
  await expect(client.checkAndStageUpdate()).rejects.toThrow(/^targets: signature threshold not met/);
  // The host refuses this release by its timestamp floor (`TimestampRollback`), as it checks the
  // timestamp before the targets; this module checks the targets floor first.
  publish(app, 'v1');
  await expect(client.checkAndStageUpdate()).rejects.toThrow(/^targets: sequence rollback refused$/);
  publish(app, 'ts-rollback');
  await expect(client.checkAndStageUpdate()).rejects.toThrow(/^timestamp: rollback refused$/);
  publish(app, 'targets-rollback');
  await expect(client.checkAndStageUpdate()).rejects.toThrow(/^targets: sequence rollback refused$/);
  await client.markCleanExit();
  await checkRollback(app, storage);
  return blobs;
}

// Both boots must fail before a first pixel for sequence 3 to roll back.
async function checkRollback(app, storage, { prematureFirstPixel = false } = {}) {
  const { v3 } = app.releases;
  let { client, launched } = await load(app, storage);
  expect([launched.kind, launched.sequence]).toEqual(['staged', 2]);
  await client.markFirstPixel(1_000);
  publish(app, 'v3');
  expect(await client.checkAndStageUpdate()).toEqual({ sequence: 3, manifest_sha256: v3.manifest_sha256 });
  for (const attempt of [1, 2]) {
    ({ client, launched } = await load(app, storage));
    expect([attempt, launched.sequence]).toEqual([attempt, 3]);
    if (prematureFirstPixel) await client.markFirstPixel(1_000);
    await expect(boot(app, client)).rejects.toThrow(/failed before first pixel: .*SyntaxError/);
  }
  ({ client, launched } = await load(app, storage));
  if (launched.sequence !== 2) {
    throw new Error(`${app.name}: two failures before first pixel did not roll back to sequence 2`);
  }
  expect(launched.quarantined).toContain(v3.manifest_sha256);
  expect(await boot(app, client)).toContain(app.shown);
  await expect(client.checkAndStageUpdate()).rejects.toThrow(/quarantined/);
}

// The state names each blob it holds in the cache; the cache holds exactly those.
async function assertStoredAsCached(app, storage) {
  const state = JSON.parse(storage.getItem(app.delivery.storageKey(app.bootstrap.domain, app.bootstrap.channel)));
  const named = Object.entries(state.blobs);
  expect(named.length).toBeGreaterThan(0);
  expect(named.filter(([, stored]) => stored?.cached === undefined)).toEqual([]);
  expect(await cachedDigests(storage)).toEqual(named.map(([digest]) => digest).sort());
}

test.skipIf(!vectors)('notes and shop stage, refuse and roll back their clean builds', async () => {
  expect(names).toEqual(['notes', 'shop']);
  for (const name of names) {
    const app = await appOf(name);
    const storage = originStorage();
    const blobs = await journey(app, storage, { realClock: name === 'notes' });
    await assertStoredAsCached(app, storage);
    const fetched = blobs.reduce((a, b) => a + b, 0);
    console.log(`${name}: ${blobs.length} blobs, ${fetched} bytes fetched and kept in CacheStorage; ` +
      `localStorage holds ${storage.used()} code units; journey passed`);
  }
  // Without CacheStorage the blobs are inline in localStorage, which holds Notes' release.
  const notes = await appOf('notes');
  const inline = originStorage({ cacheStorage: false });
  await journey(notes, inline);
  console.log(`notes without CacheStorage: localStorage holds ${inline.used()} code units; journey passed`);
}, 180_000);

test.skipIf(!vectors)('seeded: Shop stays on its embedded build when origin storage is full', async () => {
  const app = await appOf('shop');
  const storage = originStorage({ cacheStorage: false });
  const { client } = await load(app, storage);
  const key = 'saved draft';
  storage.setItem(key, 'x'.repeat(LOCAL_STORAGE_QUOTA - storage.used() - key.length));
  publish(app, 'v2');
  await expect(client.checkAndStageUpdate()).rejects.toThrow(/localStorage quota exceeded/);
  storage.setItem(key, '');
  const next = await load(app, storage);
  expect(next.launched.kind).toBe('embedded');
  expect(await boot(app, next.client)).not.toContain(app.shown);
}, 60_000);

test.skipIf(!vectors)('seeded: a tampered release byte is refused before activation', async () => {
  for (const name of names) {
    const app = await appOf(name);
    const storage = originStorage();
    await expect(journey(app, storage, { seed: 'tampered' })).rejects.toThrow(
      /stage sequence 2 before activation: blob SHA-256 mismatch/,
    );
    expect(await cachedDigests(storage)).toEqual([]);
    const { client, launched } = await load(app, storage);
    expect(launched.kind).toBe('embedded');
    expect(await boot(app, client)).not.toContain(app.shown);
  }
}, 60_000);

test.skipIf(!vectors)('seeded: an entry point that throws fails its boot before first pixel', async () => {
  for (const name of names) {
    const app = await appOf(name);
    const storage = originStorage();
    await expect(journey(app, storage, { seed: 'throwing' })).rejects.toThrow(
      /failed before first pixel: .*seeded: the entry point throws/,
    );
    const state = JSON.parse(storage.getItem(app.delivery.storageKey(app.bootstrap.domain, app.bootstrap.channel)));
    expect([state.active.sequence, state.pending.stage, state.stable]).toEqual([2, 'pre_first_pixel', false]);
  }
}, 60_000);

test.skipIf(!vectors)('seeded: an uncounted pre-first-pixel failure is refused', async () => {
  for (const name of names) {
    const app = await appOf(name);
    const storage = originStorage();
    const embedded = await load(app, storage);
    publish(app, 'v2');
    await embedded.client.checkAndStageUpdate();
    const { client, launched: updated } = await load(app, storage);
    expect(updated.sequence).toBe(2);
    expect(await boot(app, client)).toContain(app.shown);
    await client.markFirstPixel(1_000);
    await client.markHealthy(1_000 + STABILITY_MS);
    await client.markCleanExit();
    await expect(checkRollback(app, storage, { prematureFirstPixel: true })).rejects.toThrow(
      /two failures before first pixel did not roll back to sequence 2/,
    );
    const { launched } = await load(app, storage);
    expect(launched.sequence).toBe(3);
  }
}, 60_000);
