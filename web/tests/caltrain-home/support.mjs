import assert from 'node:assert/strict';
import { join } from 'node:path';
import { brotliCompressSync, constants } from 'node:zlib';

const files = new Map([
  ['/', ['index.html', 'text/html']],
  ['/stations', ['stations/index.html', 'text/html']],
  ['/stations/', ['stations/index.html', 'text/html']],
  ['/detail', ['detail/index.html', 'text/html']],
  ['/middle', ['middle/index.html', 'text/html']],
  ['/404.html', ['404.html', 'text/html']],
  ['/assets/caltrain.png', ['assets/caltrain.png', 'image/png']],
]);

export function serve(publication, compress = false, cacheable = false) {
  const cache = new Map();
  return Bun.serve({
    hostname: '127.0.0.1',
    port: 0,
    async fetch(request) {
      const path = new URL(request.url).pathname;
      if (cacheable && path === '/outside') return new Response('Outside', {
        headers: {'content-type': 'text/html'},
      });
      const [file, mime] = files.get(path) ?? (
        /^\/assets\/caltrain\.[0-9a-f]{12}\.png$/.test(path) ? [path.slice(1), 'image/png'] :
        /^(\/regions\/[\w-]{43}|\/drawers\/(?:[\w-]{22}|[0-9a-f]{64}))\.js$/.test(path) ? [path.slice(1), 'application/javascript'] :
        /^\/drawers\/(?:[\w-]{22}\d+|[0-9a-f]{64})\.wasm$/.test(path) ? [path.slice(1), 'application/wasm'] : []
      );
      if (!file) return new Response(null, {status: 404});
      const asset = Bun.file(join(publication, file));
      if (!await asset.exists()) return new Response(null, {status: 404});
      const headers = {'content-type': mime, 'cache-control': cacheable ? 'max-age=60' : 'no-store'};
      if (!compress) return new Response(asset, {headers});
      if (!cache.has(file)) {
        const bytes = brotliCompressSync(await asset.bytes(), {
          params: {[constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_LGWIN]: 22},
        });
        cache.set(file, bytes);
      }
      return new Response(cache.get(file), {headers: {...headers, 'content-encoding': 'br'}});
    },
  });
}

// A release boot fetches the declared press loader. The first navigation
// then fetches the continuation and the two route templates.
export async function openRoutedSample(page, url, mode) {
  const requests = [];
  page.on('request', request => {
    if (new URL(request.url()).pathname.startsWith('/regions/')) requests.push(request.url());
  });
  const response = await page.goto(url);
  if (mode === 'release') {
    const loader = (await response.text()).match(/const regionPress="(regions\/[^"]+\.js)";/);
    assert.ok(loader, 'the cold document must declare its press loader');
    const address = new URL('/' + loader[1], url).href;
    if (!requests.length) await page.waitForRequest(address);
    assert.deepEqual(requests.splice(0), [address], 'the press loader is the only cold request');
  }
  return requests;
}

export function leaves(page, id) {
  return page.getByTestId(id).evaluate(node => {
    const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
    const texts = [];
    while (walker.nextNode()) {
      const text = walker.currentNode.nodeValue;
      if (text.trim()) texts.push(text);
    }
    return texts;
  });
}

export async function interceptPublication(page, url, anchor, replacement, ...additional) {
  await page.route(url, async route => {
    const response = await route.fetch();
    const html = await response.text();
    const edits = [[anchor, replacement], ...additional];
    for (const [from] of edits) {
      if (html.split(from).length !== 2) throw Error('Expected exactly one seed anchor: ' + from);
    }
    const body = edits.reduce((source, [from, to]) => source.replace(from, () => to), html);
    if (body === html) throw Error('The seed did not change the publication');
    await route.fulfill({response, body});
  });
}

export async function mobileProfile(page) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Network.enable');
  await cdp.send('Network.setCacheDisabled', {cacheDisabled:true});
  await cdp.send('Emulation.setCPUThrottlingRate', {rate:4});
  await cdp.send('Network.emulateNetworkConditions', {
    offline:false, latency:150, downloadThroughput:200_000, uploadThroughput:93_750,
    connectionType:'cellular3g',
  });
}

export function drawClock() {
  let now = 0, callback;
  globalThis.exactClock = {
    now: () => now,
    set: next => { callback = next; return 1; },
    clear: () => { callback = undefined; },
  };
  globalThis.tickDraw = elapsed => {
    now = elapsed;
    if (!callback) throw Error('No timer is armed');
    const time = performance.now();
    callback();
    return performance.now()-time;
  };
}
