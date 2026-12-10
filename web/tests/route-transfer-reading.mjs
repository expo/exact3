import assert from 'node:assert/strict';
import {mkdtempSync, readFileSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {createServer as httpServer} from 'node:http';
import {createServer as httpsServer} from 'node:https';
import {resolve} from 'node:path';
import {serveStatic} from '../serve/serve.mjs';
import {suiteBrowser} from '../../tools/browser/launch.mjs';
import {documentFor} from './routes-publication.mjs';
import {webkit} from 'playwright-core';

const [engine, routeBuild, fixtureBuild, tlsKey, tlsCert] = process.argv.slice(2);
assert.ok(['webkit', 'chromium'].includes(engine) && routeBuild && fixtureBuild && Boolean(tlsKey) === Boolean(tlsCert),
  'Run with an engine, two release build receipts, and optional TLS key and certificate paths');

function publication(receipt) {
  const {out, regions} = JSON.parse(readFileSync(receipt, 'utf8'));
  assert.ok(regions?.continuation, 'the publication selects deferred routes');
  const paths = new Map(Object.entries({...regions.templates, continuation: regions.continuation}).map(([name, path]) => [path, name]));
  const stats = Object.fromEntries([...paths].map(([path, name]) => [name, {path, bytes: Bun.file(resolve(out, '.' + path)).size}]));
  console.log(JSON.stringify({publication: receipt, stats}));
  return {out, paths, routes: JSON.parse(readFileSync(resolve(out, 'routes.json'), 'utf8'))};
}

const route = publication(routeBuild), fixture = publication(fixtureBuild);
const useProfile = process.env.EXACT_ROUTE_READING_PERSISTENT === '1';
assert.ok(!useProfile || engine === 'webkit', 'the persistent control uses WebKit');
const profile = useProfile && mkdtempSync(resolve(tmpdir(), 'route-transfer-'));
const tls = tlsKey && {key: readFileSync(tlsKey), cert: readFileSync(tlsCert)};
const immutable = 'public, max-age=31536000, immutable';

const pick = (headers, names) =>
  Object.fromEntries(names.map(name => [name, headers[name] ?? null]));

function requestRow(paths, path, method, headers) {
  return {asset: paths.get(path), path, method, start: Date.now(),
    request: pick(headers, ['if-none-match', 'if-modified-since', 'cache-control', 'pragma', 'sec-fetch-dest', 'purpose', 'sec-purpose'])};
}

const responseNames = ['content-type', 'cache-control', 'etag', 'last-modified', 'content-length', 'content-encoding'];
function finish(row, status, bytes, headers) {
  Object.assign(row, {status, bytes, end: Date.now(), response: pick(headers, responseNames)});
}

async function listen(site, rows, documents, policy, pause) {
  if (policy !== 'static') {
    const server = Bun.serve({hostname:'127.0.0.1', port:0, ...(tls && {tls}), async fetch(request) {
      const url = new URL(request.url), path = url.pathname;
      if (path === '/favicon.ico') return new Response(null, {status: 204});
      if (!site.paths.has(path)) {
        const entry = documentFor(site.routes, path + url.search);
        documents.push({path:path + url.search, file:entry.document, status:entry.status ?? 200, at:Date.now()});
        return new Response(Bun.file(resolve(site.out, entry.document)), {status: entry.status ?? 200,
          headers: {'content-type': 'text/html; charset=utf-8'}});
      }
      const row = requestRow(site.paths, path, request.method, Object.fromEntries(request.headers));
      rows.push(row);
      await pause(row);
      const tag = JSON.stringify(path), status = row.request['if-none-match'] === tag ? 304 : 200;
      const body = status === 200 ? Bun.file(resolve(site.out, '.' + path)) : null;
      const headers = {'content-type': 'text/javascript', 'cache-control': policy, etag: tag};
      finish(row, status, body?.size ?? 0, headers);
      return new Response(body, {status, headers});
    }});
    return {origin: server.url, close: () => server.stop(true)};
  }
  const handler = async (req, res) => {
    const {pathname:path, search} = new URL(req.url, 'http://localhost');
    if (site.paths.has(path)) {
      const row = requestRow(site.paths, path, req.method, req.headers);
      rows.push(row);
      let headers, bytes = 0;
      const writeHead = res.writeHead, end = res.end;
      res.writeHead = function(status, fields) {
        headers = fields;
        return writeHead.call(this, status, fields);
      };
      res.end = function(body) {
        bytes = body ? Buffer.byteLength(body) : 0;
        return end.call(this, body);
      };
      res.once('finish', () => finish(row, res.statusCode, bytes, headers));
      await pause(row);
    } else if (req.headers.accept?.includes('text/html')) {
      const entry = documentFor(site.routes, path + search);
      documents.push({path:path + search, file:entry.document, status:entry.status ?? 200, at:Date.now()});
      if (entry.redirect) {
        res.writeHead(entry.status, {location:entry.redirect});
        res.end();
        return;
      }
      const body = readFileSync(resolve(site.out, entry.document));
      res.writeHead(entry.status ?? 200, {'content-type':'text/html; charset=utf-8',
        'cache-control':'no-cache', 'content-length':body.length});
      res.end(body);
      return;
    }
    await serveStatic(site.out, req, res);
  };
  const cb = (req,res) => handler(req,res).catch(error => res.destroy(error));
  const server = tls ? httpsServer(tls, cb) : httpServer(cb);
  await new Promise((ok, fail) => server.once('error', fail).listen(0, '127.0.0.1', ok));
  return {origin: new URL(`${tls ? 'https' : 'http'}://127.0.0.1:${server.address().port}`),
    close: () => { server.closeAllConnections(); return new Promise(ok => server.close(ok)); }};
}

async function until(done, label) {
  for (let n = 0; n < 200; n++) {
    if (done()) return;
    await Bun.sleep(20);
  }
  assert.fail(label);
}

function observeFetch() {
  const nativeFetch = window.fetch;
  let serial = 0;
  window.fetch = function(input, options) {
    const path = new URL(input instanceof Request ? input.url : input, location.href).pathname;
    if (!path.startsWith('/regions/')) return Reflect.apply(nativeFetch, this, arguments);
    const id = ++serial;
    const emit = value => console.debug('TRANSFER ' + JSON.stringify({id, path, at: Date.now(), ...value}));
    emit({kind:'fetch', cache:options?.cache ?? input?.cache ?? 'default', signal:!!options?.signal, stack:Error().stack});
    const result = Reflect.apply(nativeFetch, this, arguments);
    result.then(response => emit({kind:'headers', status:response.status}), error => emit({kind:'refused', error:String(error)}));
    return result;
  };
}

const settings = tls ? {ignoreHTTPSErrors:true} : {};
const persistent = profile && await webkit.launchPersistentContext(profile, settings);
const browser = persistent ? persistent.browser() : await suiteBrowser(engine);
let failed = false;

async function destination(page, anchor) {
  const href = await anchor.getAttribute('href');
  assert.ok(href, 'the measured control is a link');
  return new URL(href, page.url()).href;
}

async function reading(name, {site = route, policy = 'static', entry = '/', link = 'open', to = 'item',
    target = to, gesture = 'settled', back, again, next = []}) {
  const rows = [], documents = [], events = [], errors = [], headers = [], finished = [], phases = [];
  const hold = Promise.withResolvers();
  const held = gesture === 'held';
  const server = await listen(site, rows, documents, policy,
    row => held && row.asset === target ? hold.promise : undefined);
  const page = persistent ? await persistent.newPage() : await browser.newPage(settings);
  const phase = name => phases.push({name, time: Date.now()});
  let failure;
  try {
    page.on('console', message => {
      if (message.text().startsWith('TRANSFER ')) events.push(JSON.parse(message.text().slice(9)));
    });
    page.on('pageerror', error => errors.push(error.message));
    page.on('response', response => headers.push(new URL(response.url()).pathname));
    page.on('requestfinished', request => {
      const path = new URL(request.url()).pathname;
      if (site.paths.has(path)) finished.push({asset:site.paths.get(path), type:request.resourceType(), at:Date.now()});
    });
    await page.addInitScript(observeFetch);
    phase('entry');
    const document = await page.goto(new URL(entry, server.origin).href);
    assert.equal(document.status(), 200, 'the published entry is served');
    const anchor = page.getByTestId(link);
    await anchor.waitFor({timeout:4000});
    const first = await destination(page, anchor);
    let previous = page.url();
    if (gesture === 'fetch-control') {
      const path = [...site.paths].find(([, asset]) => asset === target)[0];
      for (const cache of ['default', 'default', 'reload', 'default']) {
        phase(cache);
        const bytes = await page.evaluate(async ([path, cache]) => (await (await fetch(path, {cache})).arrayBuffer()).byteLength,
          [path, cache]);
        assert.equal(bytes, Bun.file(resolve(site.out, '.' + path)).size);
        await Bun.sleep(250);
      }
    } else if (gesture === 'click-only') {
      phase('click');
      await anchor.evaluate(node => node.click());
    } else {
      const box = await anchor.boundingBox();
      assert.ok(box, link + ' is visible');
      await page.mouse.move(box.x + box.width/2, box.y + box.height/2);
      phase('press');
      await page.mouse.down();
      if (held) await until(() => rows.some(row => row.asset === target), 'the held press reaches the server');
      if (gesture === 'settled' || gesture === 'rested')
        await until(() => policy === 'no-store' ? headers.some(path => site.paths.get(path) === target)
          : finished.some(row => row.asset === target), 'the press template finishes before click');
      if (gesture === 'rested') await Bun.sleep(250);
      phase('click');
      await page.mouse.up();
      if (held) {
        await until(() => rows.some(row => row.asset === 'continuation'), 'click starts continuation with the template held');
        assert.equal(new URL(page.url()).pathname, entry, 'the held body prevents navigation');
        phase('release');
        hold.resolve();
      }
    }
    if (gesture !== 'fetch-control') {
      await page.getByTestId(to).waitFor({timeout:4000});
      assert.equal(page.url(), first, 'the first navigation reaches its URL');
      phase('arrived');
    }
    for (const leg of next) {
      const link = page.getByTestId(leg.link), address = await destination(page, link);
      previous = page.url();
      phase('new route');
      await link.click({timeout:4000});
      await page.getByTestId(leg.to).waitFor({timeout:4000});
      assert.equal(page.url(), address, 'the live link reaches its URL');
      phase('route ready');
    }
    if (back) {
      phase('Back');
      await page.goBack({timeout:4000});
      await page.getByTestId(back).waitFor({timeout:4000});
      assert.equal(page.url(), previous, 'Back reaches the departing URL');
      phase('Back ready');
    }
    if (again) {
      const link = page.getByTestId(again.link), address = await destination(page, link);
      phase('revisit');
      await link.click({timeout:4000});
      await page.getByTestId(again.to).waitFor({timeout:4000});
      assert.equal(page.url(), address, 'the revisited view reaches its URL');
      phase('revisit ready');
    }
    await until(() => rows.every(row => row.end), 'every server request completed');
    assert.deepEqual(errors, []);
  } catch (error) {
    failed = true;
    failure = error.message;
  } finally {
    hold.resolve();
    if (persistent) await page.close();
    else await page.context().close();
    await server.close();
    console.log(JSON.stringify({engine, version:(persistent ? browser : browser.browser).version(), persistent:!!persistent, protocol:server.origin.protocol,
      name, policy, phases, documents, rows, events, finished, errors, failure}));
  }
}

try {
  await reading('test immutable', {policy:immutable});
  await reading('test validate', {policy:'no-cache'});
  await reading('test uncacheable', {policy:'no-store'});
  await reading('test held', {policy:immutable, gesture:'held'});
  await reading('static settled', {});
  await reading('static rested', {gesture:'rested'});
  await reading('static held', {gesture:'held'});
  await reading('static click only', {gesture:'click-only'});
  await reading('static fetch control', {gesture:'fetch-control'});
  const form = {site:fixture, entry:'/counter', link:'nav-form', to:'form-page', target:'form',
    back:'counter-page', again:{link:'nav-form', to:'form-page'}};
  const product = {site:fixture, entry:'/products', link:'product-fold-box', to:'product-detail',
    target:'product', back:'product-list', again:{link:'product-fold-box', to:'product-detail'}};
  await reading('counter to form', {...form, gesture:'click'});
  await reading('counter to form settled', form);
  await reading('counter to form held', {...form, gesture:'held'});
  await reading('counter to form click only', {...form, gesture:'click-only'});
  await reading('products to product', {...product, gesture:'click'});
  await reading('products to product click only', {...product, gesture:'click-only'});
  await reading('live products to product', {...form, gesture:'click', back:'product-list',
    next:[{link:'nav-products', to:'product-list'}, {link:'product-fold-box', to:'product-detail'}],
    again:{link:'product-fold-box', to:'product-detail'}});
} finally {
  if (persistent) {
    await persistent.close();
    rmSync(profile, {recursive:true, force:true});
  } else {
    await browser.close();
    await browser.browser.close();
  }
}
process.exitCode = failed ? 1 : 0;
