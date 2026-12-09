// Signed web delivery in Chromium, Firefox and WebKit (LLP 1172.014 E1, E4, E5). Hello is
// published with a `delivery.json` naming a loopback origin this suite serves, and its own
// `delivery.js` verifies each release with the browser's WebCrypto Ed25519 and SHA-256, keeps
// its state in the origin's `localStorage` under the Web Locks API, and fetches from the origin.
// The published page runs its embedded build and stages; a loader page on the same origin runs
// the selected release, as a page that renders a staged generation does, and its crash
// evidence and blessing come from the browser's own `error` event and timers. The journey: the
// embedded build runs and stages sequence 2; a reload selects sequence 2 and refuses a forged
// targets signature and a validly signed sequence 1; the loader runs sequence 2 and blesses it
// after 30 seconds; sequence 3, whose plan does not decode, fails before first pixel on two
// loads, and the third load runs sequence 2 again. `web/tests/delivery.rs` builds the site,
// signs the releases, and runs each seed (a mutated `delivery.js`) against this suite.
import assert from 'node:assert/strict';
import { afterAll, test } from 'bun:test';
import { existsSync, mkdirSync, readFileSync } from 'node:fs';
import { dirname, extname, join, normalize, resolve } from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { createInterface } from 'node:readline';
import { suiteBrowser } from '../../tools/browser/launch.mjs';

const vectorsPath = process.env.EXACT_WEB_DELIVERY_BROWSER;
const vectors = vectorsPath ? JSON.parse(readFileSync(vectorsPath, 'utf8')) : null;
const engines = (process.env.EXACT_WEB_DELIVERY_ENGINES ?? 'chromium,firefox,webkit').split(',');
// A seeded run serves a mutated module in place of the published `delivery.js`.
const seeded = process.env.EXACT_WEB_DELIVERY_BROWSER_MODULE;
const firefox = process.env.FIREFOX_BIN ? { executablePath: process.env.FIREFOX_BIN } : {};
const root = resolve(import.meta.dir, '../..');
const STABILITY_MS = 30_000;

// The loader runs the selected release's `app.html`, whose text is JSON naming what it shows.
// A plan that does not decode throws in a task of its own, before first pixel, which the
// browser reports to the page's `error` listeners. It reads the stability window on the page's
// own clock: `firstPixelAt` when it starts the window, `stableAt` when the blessing `watchBoot`
// schedules leaves the client stable.
const LOADER = `<!doctype html>
<meta charset="utf-8"><title>Delivery loader</title>
<p id="release"></p>
<script type="module">
import { createDeliveryClient, storageKey, watchBoot } from './delivery.js';
const bootstrap = await (await fetch('./delivery.json', { cache: 'no-store' })).json();
window.exactStorageKey = storageKey(bootstrap.domain, bootstrap.channel);
const client = createDeliveryClient({ bootstrap, storage: window.localStorage });
const boot = watchBoot(client, window);
const began = performance.now();
const launched = await client.launch();
const opened = performance.now();
const embedded = { 'app.html': new TextEncoder().encode('{"text":"embedded"}') };
const bytes = await client.openAsset('app.html', embedded);
const read = performance.now();
window.exactLoader = { client, launched, launchMs: opened - began, readMs: read - opened };
const markHealthy = client.markHealthy.bind(client);
client.markHealthy = async (...args) => {
  const result = await markHealthy(...args);
  if (client.status().stable) window.exactLoader.stableAt ??= performance.now();
  return result;
};
setTimeout(() => {
  const plan = JSON.parse(new TextDecoder().decode(bytes));
  document.getElementById('release').textContent = plan.text;
  window.exactLoader.rendered = plan.text;
  requestAnimationFrame(() => {
    window.exactLoader.firstPixelAt = performance.now();
    boot.firstPixel();
  });
});
</script>
`;

// Runs before the published page's scripts: when `delivery.js` hands its script element the
// boot promise, it notes on the page's clock the moment the handle's update check settles, so
// the stage time is read where it happens, not after a round trip from the test.
const STAGE_CLOCK = `
Object.defineProperty(HTMLScriptElement.prototype, 'exactDelivery', {
  configurable: true,
  get() { return undefined; },
  set(boot) {
    Object.defineProperty(this, 'exactDelivery', { value: boot, configurable: true, writable: true });
    Promise.resolve(boot).then((handle) => handle?.checked.then(() => { window.exactCheckedAt = performance.now(); }));
  },
});
`;

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json', '.wasm': 'application/wasm', '.css': 'text/css' };

let served = null;
const requests = [];
const server = vectors
  ? Bun.serve({
      hostname: '127.0.0.1',
      port: vectors.port,
      fetch(request) {
        const path = new URL(request.url).pathname;
        requests.push(path);
        if (path === '/update/metadata.json') return new Response(served, { headers: { 'content-type': 'application/json' } });
        if (path.startsWith('/update/blobs/')) {
          const blob = vectors.blobs[path.slice('/update/blobs/'.length)];
          return blob ? new Response(Buffer.from(blob, 'base64')) : new Response('', { status: 404 });
        }
        if (path === '/loader.html') return new Response(LOADER, { headers: { 'content-type': 'text/html' } });
        const file = path === '/delivery.js' && seeded ? seeded : join(vectors.site, normalize(path === '/' ? '/index.html' : path));
        if (!file.startsWith(vectors.site) && file !== seeded) return new Response('', { status: 403 });
        if (!existsSync(file)) return new Response('', { status: 404 });
        return new Response(readFileSync(file), { headers: { 'content-type': TYPES[extname(file)] ?? 'application/octet-stream' } });
      },
    })
  : null;

afterAll(() => server?.stop(true));

function serve(release) {
  served = JSON.stringify(release);
  requests.length = 0;
}

// The published page's delivery handle: what it launched, its update check and when it ended.
async function published(page, origin) {
  await page.goto(`${origin}/index.html`);
  // A load can finish before the page's module has run; the module hands its script element
  // the boot promise when it does.
  await page.waitForFunction(() => document.querySelector('script[data-exact-delivery]')?.exactDelivery !== undefined, null, {
    timeout: 10_000,
  });
  return page.evaluate(async () => {
    const handle = await document.querySelector('script[data-exact-delivery]').exactDelivery;
    if (!handle) return null;
    const staged = await handle.checked;
    const fetched = performance.getEntriesByType('resource').find((e) => e.name.endsWith('/update/metadata.json'));
    return {
      launched: handle.launched,
      update: handle.status().update,
      staged,
      checkMs: fetched && window.exactCheckedAt !== undefined ? window.exactCheckedAt - fetched.startTime : null,
      text: document.body.innerText,
    };
  });
}

// The release blob in the origin's CacheStorage and origin-private file system: written by
// one page, read back by the next after a reload, its SHA-256 compared with its name. An engine
// that lacks either API reports it absent; one that has it and fails reports the failure.
async function storeBlob(page, blob) {
  return page.evaluate(async (blob) => {
    const url = `/update/blobs/${blob}`;
    const bytes = await (await fetch(url)).arrayBuffer();
    const out = {};
    if (typeof caches === 'undefined') out.cacheStorage = 'absent';
    else {
      try {
        await (await caches.open('exact-delivery-suite')).put(url, new Response(bytes));
        out.cacheStorage = 'written';
      } catch (error) {
        out.cacheStorage = `failed: ${error}`;
      }
    }
    if (!navigator.storage?.getDirectory) out.opfs = 'absent';
    else {
      try {
        const file = await (await navigator.storage.getDirectory()).getFileHandle(blob, { create: true });
        const writable = await file.createWritable();
        await writable.write(bytes);
        await writable.close();
        out.opfs = 'written';
      } catch (error) {
        out.opfs = `failed: ${error}`;
      }
    }
    return out;
  }, blob);
}

async function readBlob(page, blob) {
  return page.evaluate(async (blob) => {
    const digest = async (bytes) =>
      [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))].map((b) => b.toString(16).padStart(2, '0')).join('');
    const out = {};
    try {
      const hit = await (await caches.open('exact-delivery-suite')).match(`/update/blobs/${blob}`);
      out.cacheStorage = hit ? await digest(await hit.arrayBuffer()) : 'missing';
    } catch (error) {
      out.cacheStorage = `failed: ${error}`;
    }
    try {
      const file = await (await navigator.storage.getDirectory()).getFileHandle(blob);
      out.opfs = await digest(await (await file.getFile()).arrayBuffer());
    } catch (error) {
      out.opfs = `failed: ${error}`;
    }
    return out;
  }, blob);
}

async function loader(page, origin) {
  await page.goto(`${origin}/loader.html`);
  await page.waitForFunction(() => window.exactLoader !== undefined, null, { timeout: 10_000 });
  return page.evaluate(() => {
    const { launched, launchMs, readMs } = window.exactLoader;
    return { launched, launchMs, readMs };
  });
}

// A Playwright engine: one context of the suite's shared browser.
async function playwrightEngine(engine) {
  const browser = await suiteBrowser(engine, engine === 'firefox' ? firefox : {});
  const context = await browser.newContext();
  await context.addInitScript(STAGE_CLOCK);
  const page = await context.newPage();
  const close = async () => {
    await context.close();
    await browser.close();
  };
  return { page, version: `${engine} ${browser.browser.version()}`, close };
}

// The system WebKit, through `delivery-browser/WebKitDriver.swift`, built here for this run,
// behind the page methods the suite uses. Playwright's WebKit build does not start on every
// macOS this suite runs on; this is the WebKit the system's Safari runs.
async function webkitEngine() {
  const driver = join(root, 'target/delivery-browser/webkit-driver');
  mkdirSync(dirname(driver), { recursive: true });
  const built = spawnSync('xcrun', ['swiftc', '-O', join(import.meta.dir, 'delivery-browser/WebKitDriver.swift'), '-o', driver], { encoding: 'utf8' });
  assert.equal(built.status, 0, `the WebKit driver builds: ${built.stderr}`);
  const child = spawn(driver, [], { stdio: ['pipe', 'pipe', 'inherit'] });
  const waiting = new Map();
  const listeners = [];
  let next = 0;
  createInterface({ input: child.stdout }).on('line', (line) => {
    const reply = JSON.parse(line);
    if (reply.event === 'pageerror') return listeners.forEach((listener) => listener({ message: reply.message }));
    const { resolve: done, reject } = waiting.get(reply.id);
    waiting.delete(reply.id);
    if ('error' in reply) reject(new Error(reply.error));
    else done(reply.value);
  });
  const ended = new Promise((resolve) => child.on('exit', resolve));
  ended.then(() => waiting.forEach(({ reject }) => reject(new Error('the WebKit driver exited'))));
  const send = (command) =>
    new Promise((done, reject) => {
      const id = ++next;
      waiting.set(id, { resolve: done, reject });
      child.stdin.write(`${JSON.stringify({ id, ...command })}\n`);
    });
  const evaluate = (fn, arg) => send({ op: 'eval', body: `return await (${fn})(${JSON.stringify(arg ?? null)});` });
  await send({ op: 'init', source: STAGE_CLOCK });
  const page = {
    on: (event, listener) => event === 'pageerror' && listeners.push(listener),
    goto: (url) => send({ op: 'goto', url }),
    evaluate,
    textContent: (selector) => send({ op: 'eval', body: `return document.querySelector(${JSON.stringify(selector)})?.textContent ?? null;` }),
    async waitForFunction(fn, _arg, { timeout = 30_000, polling = 100 } = {}) {
      const until = performance.now() + timeout;
      while (!(await evaluate(fn))) {
        if (performance.now() > until) throw new Error(`Timeout ${timeout}ms exceeded`);
        await new Promise((r) => setTimeout(r, polling));
      }
    },
  };
  const version = await send({ op: 'version' });
  const close = async () => {
    child.stdin.end();
    await Promise.race([ended, new Promise((r) => setTimeout(r, 5_000))]);
    if (child.exitCode === null) {
      child.kill('SIGKILL');
      throw new Error('the WebKit driver did not exit within 5 s');
    }
    assert.equal(child.exitCode, 0, 'the WebKit driver empties its data store and exits');
  };
  return { page, version, close };
}

const readings = {};

for (const engine of engines) {
  // Plain `bun test` finds this file without the vectors `web/tests/delivery.rs` writes; there
  // each case is skipped, and that driver asserts every engine ran and passed.
  test.skipIf(!vectors)(`${engine}: signed releases stage, refuse and roll back in the browser`, async () => {
    assert.ok(vectors, 'EXACT_WEB_DELIVERY_BROWSER names the vectors web/tests/delivery.rs writes');
    const origin = `http://127.0.0.1:${vectors.port}`;
    const { v1, v2, v3, forged } = vectors.releases;
    const { page, version, close } = engine === 'webkit' ? await webkitEngine() : await playwrightEngine(engine);
    const errors = [];
    page.on('pageerror', (error) => errors.push(error.message));
    const reading = (readings[engine] = { version });
    // Each step is printed as it begins, so a hung step is named in the output.
    const step = (name) => console.log(`delivery step ${engine}: ${name}`);
    let closed = null;
    try {
      // (a) The embedded build runs, and the check after its first frame stages sequence 2.
      step('embedded build stages sequence 2');
      serve(v2.metadata);
      let run = await published(page, origin);
      assert.ok(run, 'the published page boots delivery');
      assert.equal(run.launched.kind, 'embedded', 'the first load runs the embedded build');
      assert.equal(run.launched.selected, null, 'the first load selects no release');
      assert.match(run.text, /Hello world/, 'the embedded build renders');
      assert.equal(run.update.state, 'staged', `sequence 2 is staged: ${run.update.error}`);
      assert.equal(run.staged.sequence, 2, 'sequence 2 is staged');
      assert.deepEqual(requests.filter((p) => p.startsWith('/update/')), ['/update/metadata.json', `/update/blobs/${v2.blob}`]);
      assert.ok(run.checkMs > 0, `the stage time is read on the page's clock: ${run.checkMs}`);
      reading.stageMs = run.checkMs;

      // The origin's other stores: the staged blob written to CacheStorage and the
      // origin-private file system persists across a reload, beside the delivery state the
      // reloads below read from localStorage.
      step('CacheStorage and OPFS persist across a reload');
      const before = await readBlob(page, v2.blob);
      assert.notEqual(before.cacheStorage, v2.blob, 'CacheStorage starts without the blob');
      assert.notEqual(before.opfs, v2.blob, 'OPFS starts without the blob');
      const written = await storeBlob(page, v2.blob);
      await page.goto(`${origin}/index.html`);
      const read = await readBlob(page, v2.blob);
      const observed = { localStorage: 'delivery state' };
      for (const store of ['cacheStorage', 'opfs']) {
        if (written[store] === 'absent') {
          observed[store] = 'absent';
          continue;
        }
        assert.equal(written[store], 'written', `${store} takes the blob`);
        assert.equal(read[store], v2.blob, `${store} keeps the blob across a reload`);
        observed[store] = 'kept';
      }
      assert.equal(observed.cacheStorage, 'kept', `${engine} keeps the blob in CacheStorage`);
      assert.equal(observed.opfs, 'kept', `${engine} keeps the blob in OPFS`);
      reading.storage = observed;

      // (b, c) A reload selects sequence 2 and refuses a forged targets signature.
      step('reload refuses a forged signature');
      serve(forged.metadata);
      run = await published(page, origin);
      assert.deepEqual(run.launched.selected, { kind: 'staged', sequence: 2, manifest_sha256: v2.manifest }, 'a reload selects sequence 2');
      assert.equal(run.update.state, 'failed', 'forged metadata is refused');
      assert.match(run.update.error, /targets: signature threshold not met/, 'forged metadata is refused by its signature');
      reading.forged = run.update.error;

      // (c) A validly signed sequence 1 is refused as a rollback.
      step('reload refuses sequence 1');
      serve(v1.metadata);
      run = await published(page, origin);
      assert.deepEqual(run.launched.selected, { kind: 'staged', sequence: 2, manifest_sha256: v2.manifest }, 'sequence 2 stays selected after the forgery');
      assert.equal(run.update.state, 'failed', 'sequence 1 is refused');
      assert.match(run.update.error, /rollback refused/, 'sequence 1 is refused as a rollback');
      reading.rollback = run.update.error;

      // The loader runs sequence 2 by digest, and the stability window blesses it.
      step('loader runs sequence 2');
      let loaded = await loader(page, origin);
      assert.equal(loaded.launched.kind, 'staged', 'the loader runs the selected release');
      assert.equal(loaded.launched.sequence, 2, 'sequence 2 stays selected after the rollback');
      await page.waitForFunction(() => window.exactLoader.rendered !== undefined, null, { timeout: 10_000 });
      assert.equal(await page.textContent('#release'), 'web sequence 2', 'the loader renders sequence 2');
      Object.assign(reading, { launchMs: loaded.launchMs, readMs: loaded.readMs });
      await page
        .waitForFunction(() => window.exactLoader.stableAt !== undefined, null, {
          timeout: STABILITY_MS + 15_000,
          polling: 250,
        })
        .catch((error) => {
          throw new Error(`sequence 2 is blessed after the stability window: ${error.message}`);
        });
      const window_ = await page.evaluate(() => window.exactLoader.stableAt - window.exactLoader.firstPixelAt);
      assert.ok(window_ >= STABILITY_MS, `the stability window lasts at least 30 seconds on the page's clock: ${window_} ms`);
      reading.windowMs = Math.round(window_);

      // (d) Sequence 3 is staged; its plan does not decode, and two loads fail before first pixel.
      step('sequence 3 fails twice and rolls back');
      serve(v3.metadata);
      run = await published(page, origin);
      assert.equal(run.staged?.sequence, 3, `sequence 3 is staged: ${run.update.error}`);
      for (const attempt of [1, 2]) {
        loaded = await loader(page, origin);
        assert.equal(loaded.launched.sequence, 3, `load ${attempt} of sequence 3 runs it`);
        step(`sequence 3 load ${attempt}`);
        await page.waitForFunction(
          () => JSON.parse(localStorage.getItem(window.exactStorageKey)).pending?.crashed === true,
          null,
          { timeout: 10_000 },
        );
        assert.equal(await page.textContent('#release'), '', `load ${attempt} of sequence 3 renders nothing`);
      }
      loaded = await loader(page, origin);
      assert.equal(loaded.launched.sequence, 2, 'the third load rolls back to sequence 2');
      assert.ok(loaded.launched.quarantined.includes(v3.manifest), 'sequence 3 is quarantined');
      await page.waitForFunction(() => window.exactLoader.rendered !== undefined, null, { timeout: 10_000 });
      assert.equal(await page.textContent('#release'), 'web sequence 2', 'the rolled-back load renders sequence 2');
      assert.equal(errors.filter((m) => /JSON|Unexpected|unexpected|parse/.test(m)).length, 2, `two plan faults: ${errors}`);
      reading.errors = errors;
    } finally {
      closed = await close().then(
        () => null,
        (error) => error,
      );
      console.log(`delivery-browser ${engine}: ${JSON.stringify(reading)}`);
    }
    if (closed) throw closed;
  }, 120_000);
}
