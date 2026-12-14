import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {existsSync, readFileSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {performance} from 'node:perf_hooks';
import {isDeepStrictEqual} from 'node:util';
import {suiteBrowser} from '../../../tools/browser/launch.mjs';
import {siteFor} from '../routes-browser.mjs';
import {documentFor} from '../routes-publication.mjs';
import {seedChunk} from '../route-loading/literal-browser.mjs';
import {once} from '../support/differential.mjs';

const scripts = {
  press: ['press'],
  'press/reload': ['press', 'reload'],
  'type/reload': ['type', 'reload'],
  'press/link': ['press', 'link'],
  'link/back': ['link', 'back'],
  'link/detail-press/back/forward': ['link', 'detail-press', 'back', 'forward'],
  'scroll/link/back': ['focus-link', 'scroll', 'enter-link', 'back'],
  'arm/wait/link/wait': ['press', 'wait', 'link', 'wait'],
  'arm/link/wait': ['press', 'link', 'wait'],
};
const requestWalks = [
  {name:'open request', steps:[], addresses:['/detail/cold']},
  {name:'link/back/forward/reload', steps:['link', 'back', 'forward', 'reload'],
    addresses:['/', '/detail/linked', '/', '/detail/linked', '/detail/linked']},
];
const launchTag = '<script data-exact-route-requests>';
const hasLink = axes => ['both', 'href', 'redirect'].includes(axes.link);
const hasTimer = axes => ['once', 'repeat'].includes(axes.home);
const hasPress = axes => axes.home !== 'quiet' || axes.derive !== 'none' || axes.write === 'home-push' || axes.read === 'action-top';
const applicable = (axes, steps) =>
  (!steps.includes('press') || hasPress(axes)) &&
  (!steps.includes('type') || axes.home === 'input') &&
  (!steps.includes('link') || hasLink(axes)) &&
  (steps.includes('scroll') === Boolean(axes.scroll)) &&
  (!steps.includes('wait') || hasTimer(axes));

function label(axes) {
  return ['home', 'read', 'write', 'link', 'derive', 'request', 'shallow', 'scroll'].filter(axis => axis in axes)
    .map(axis => axes[axis] === true ? axis : axes[axis]).join(' / ');
}

function serve(site, mutate = (_, bytes) => bytes) {
  const table = JSON.parse(readFileSync(join(site, 'routes.json')));
  // Chunks load as modules: each needs a script type, and the import map names the digest
  // of the body this server sends.
  const seal = html => html.toString().replace(/<script type="importmap">([^<]*)<\/script>/, (_, text) => {
    const map = JSON.parse(text);
    for (const path of Object.keys(map.integrity)) {
      map.integrity[path] = 'sha256-' + createHash('sha256').update(mutate(path, readFileSync(join(site, path)))).digest('base64url');
    }
    return `<script type="importmap">${JSON.stringify(map)}</script>`;
  });
  return (req, res) => {
    const url = new URL(req.url, 'http://localhost');
    if (url.pathname.startsWith('/regions/') || url.pathname.startsWith('/assets/')) {
      const file = join(site, url.pathname);
      res.statusCode = existsSync(file) ? 200 : 404;
      if (file.endsWith('.js')) res.setHeader('Content-Type', 'text/javascript');
      res.end(res.statusCode === 200 ? mutate(url.pathname, readFileSync(file)) : 'Missing region');
      return;
    }
    const row = documentFor(table, req.url);
    res.writeHead(row.status ?? 200, row.redirect ? {'Location':row.redirect} : {'Content-Type':'text/html; charset=utf-8'});
    res.end(row.redirect ? undefined : seal(mutate(url.pathname, readFileSync(join(site, row.document)))));
  };
}

function publishedDocument(site, address) {
  const table = JSON.parse(readFileSync(join(site, 'routes.json')));
  return readFileSync(join(site, documentFor(table, address).document), 'utf8');
}

function resourcePath(address) {
  return address.startsWith('/detail/') ? '/test-resource/' + address.slice('/detail/'.length) : null;
}

function resourceServer() {
  const seen = new Map();
  const server = Bun.serve({
    hostname:'127.0.0.1', port:0,
    fetch(request) {
      const path = new URL(request.url).pathname;
      const origin = request.headers.get('origin');
      if (!path.startsWith('/test-resource/') || !origin || request.method !== 'GET') {
        return new Response(null, {status:404});
      }
      if (!seen.has(origin)) seen.set(origin, []);
      seen.get(origin).push(path);
      const match = /^\/test-resource\/(cold|linked)$/.exec(path);
      if (!match) return new Response(null, {status:404});
      return Response.json({label:'Answer ' + match[1]}, {headers:{
        'Access-Control-Allow-Origin':origin, 'Cache-Control':'no-store',
      }});
    },
  });
  server.unref();
  return {origin:server.url.origin, log:origin => seen.get(origin) ?? [], close:() => server.stop(true)};
}

async function checkpoint(page, errors, requests) {
  const state = await page.evaluate(async () => {
    const transition = navigation.transition;
    if (transition) await transition.finished.catch(() => {});
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const focus = document.activeElement;
    return {
      text: document.body.innerText,
      inputs: [...document.querySelectorAll('input:not([type=hidden]),textarea')]
        .filter(node => !node.closest('[inert]') && node.getClientRects().length)
        .map(node => [node.getAttribute('data-testid'), node.value]),
      address: location.pathname + location.search + location.hash,
      focus: focus?.getAttribute('data-testid') || focus?.id || focus?.localName || null,
      scroll: [scrollX, scrollY],
      entry: navigation.currentEntry?.getState() ?? null,
      entryKey: navigation.currentEntry?.key ?? null,
    };
  });
  const {entryKey, ...visible} = state;
  return {...visible, errors: [...errors], ...(requests ? {gets:requests(entryKey)} : {})};
}

async function drive(browser, origin, address, steps, resource) {
  const context = await browser.newContext();
  const page = await context.newPage();
  const errors = [];
  const scopes = new Map();
  const visits = new Map();
  let cursor = resource?.server.log(origin).length;
  const frame = async (index, step) => {
    let requests;
    if (resource) {
      const target = resource.addresses[index];
      await page.waitForURL(url => url.pathname === target, {timeout:2000});
      if (resourcePath(target)) {
        await page.getByText('Answer ' + target.split('/').at(-1), {exact:true}).waitFor({timeout:2000});
      }
      requests = key => {
        assert.ok(key, 'a request checkpoint has a browser entry');
        if (!visits.has(key) || step === 'reload') visits.set(key, {});
        const tally = visits.get(key);
        const rows = resource.server.log(origin);
        for (const path of rows.slice(cursor)) tally[path] = (tally[path] ?? 0) + 1;
        cursor = rows.length;
        return {...tally};
      };
    }
    const value = await checkpoint(page, errors, requests);
    if (typeof value.entry?.scope === 'string') {
      const scope = value.entry.scope;
      if (!scopes.has(scope)) scopes.set(scope, scopes.size);
      value.entry.scope = scopes.get(scope);
    }
    return value;
  };
  page.on('pageerror', error => errors.push(['uncaught', error.message]));
  page.on('console', line => { if (line.type() === 'error') errors.push(['console', line.text()]); });
  try {
    await page.goto(origin + address, {waitUntil:'load'});
    const frames = [await frame(0)];
    for (const step of steps) {
      if (step === 'reload') await page.reload({waitUntil:'load'});
      else if (step === 'back') await page.goBack({waitUntil:'load'});
      else if (step === 'forward') await page.goForward({waitUntil:'load'});
      else if (step === 'wait') await page.waitForTimeout(680);
      else if (step === 'focus-link') await page.getByTestId('link').focus();
      else if (step === 'scroll') {
        await page.mouse.move(400, 400);
        await page.mouse.wheel(0, 700);
        await page.waitForFunction(() => scrollY > 0);
        await page.evaluate(() => scrollTo({top:700, behavior:'instant'}));
      }
      else if (step === 'enter-link') await page.keyboard.press('Enter');
      else {
        const [action, id] = step.split(':');
        const target = page.getByTestId(id ?? (action === 'type' ? 'draft' : action)).filter({visible:true});
        if (await target.count()) {
          await target.click({timeout:1500});
          if (action === 'type') {
            await page.keyboard.press('Home');
            await page.keyboard.press('Shift+End');
            await page.keyboard.type('edited');
          }
        }
      }
      frames.push(await frame(frames.length, step));
    }
    return frames;
  } finally {
    await context.close();
  }
}

function differences(cold, full) {
  return Object.keys(full).filter(field => !isDeepStrictEqual(cold[field], full[field]))
    .map(field => ({field, cold:cold[field], full:full[field]}));
}

async function compare(browser, cold, full, address, walks, mutate, resource) {
  if (!cold.ok || !full.ok) return cold.ok === full.ok ? [] : [
    {walk:'publish', step:'publish', fields:[{field:'publication', cold:cold.ok || cold.errors, full:full.ok || full.errors}]},
  ];
  return siteFor(serve(cold.site, mutate), coldOrigin => siteFor(serve(full.site), async fullOrigin => {
    const rows = [];
    for (const [walk, steps] of walks) {
      const outcomes = await Promise.allSettled([
        drive(browser, coldOrigin, address, steps, resource), drive(browser, fullOrigin, address, steps, resource),
      ]);
      if (outcomes.some(result => result.status === 'rejected')) {
        const values = outcomes.map(result => result.reason?.message ?? null);
        rows.push({walk,step:'driver',fields:[{field:'driver',cold:values[0],full:values[1]}]});
        continue;
      }
      const [left, right] = outcomes.map(result => result.value);
      if (resource) console.log(JSON.stringify({walk, mode:resource.mode,
        cold:left.map(frame => frame.gets), full:right.map(frame => frame.gets)}));
      if (steps.includes('scroll')) {
        assert.deepEqual(right.slice(2).map(frame => frame.address), ['/', '/detail', '/']);
        assert.deepEqual(right[2].scroll, [0, 700]);
      }
      for (const [i, frame] of right.entries()) {
        const fields = differences(left[i], frame);
        if (resource) {
          const path = resourcePath(resource.addresses[i]);
          const expected = path ? {[path]:1} : {};
          if (!isDeepStrictEqual(left[i].gets, expected) || !isDeepStrictEqual(frame.gets, expected)) {
            const field = fields.find(row => row.field === 'gets');
            if (field) field.expected = expected;
            else fields.push({field:'gets', cold:left[i].gets, full:frame.gets, expected});
          }
        }
        const visible = fields.filter(({field}) => field !== 'entry');
        const entry = fields.find(({field}) => field === 'entry');
        if (visible.length || entry) rows.push({walk, step:steps[i-1] ?? 'open', fields:visible, entry});
      }
    }
    return rows;
  }));
}

const started = performance.now();
const resources = resourceServer();
console.log('COLD_ENTRY_RESOURCE_ORIGIN=' + resources.origin);
const {cases, accepted, stock, seed, deferred, shallow, subset} = JSON.parse(await Bun.stdin.text());
const observed = [];
const covered = new Set();
const group = (axes, mode, walk) => JSON.stringify([label(axes), mode, walk]);
let walks = 0, checkpoints = 0;
const browser = await suiteBrowser(process.env.EXACT_COLD_ENTRY_BROWSER);
try {
  const control = cases[0].publications[0].full;
  assert.ok(seed.ok && control.ok, 'Both legs of the press seed publish');
  const rejected = await compare(browser, seed, control, '/', [['press', ['press']]]);
  const changed = rejected.filter(row => row.fields.length);
  assert.equal(changed.length, 1, 'The wrong count diverges at one checkpoint');
  assert.equal(changed[0].step, 'press');
  assert.deepEqual(changed[0].fields.find(field => field.field === 'text'), {
    field:'text', cold:'Home\n3\nPress\nDetail link', full:'Home\n2\nPress\nDetail link',
  });
  console.log('Press seed refused at the trusted press: 3 instead of 2.');
  assert.ok(deferred.ok, 'The deferred entry seed publishes');
  const rootReload = await compare(browser, deferred, cases[shallow].publications[0].full, '/',
    [['press/reload', ['press', 'reload']]]);
  assert.deepEqual(rootReload.flatMap(row => row.fields), [], 'Both publications initialize the root count on reload');
  const shallowPair = cases[shallow].publications[0];
  if (!process.env.EXACT_COLD_ENTRY_OBSERVE) {
    const focusWalk = [['link/back', scripts['link/back']]];
    const capture = seedChunk(shallowPair.cold.site, shallowPair.cold.regions.press, source =>
      once(source, 'const path=routePath(document.activeElement),fields=', 'const path=[],fields='));
    const losingFocus = (path, bytes) => path === capture.path ? capture.body : bytes;
    const focus = await compare(browser, shallowPair.cold, shallowPair.full, '/', focusWalk, losingFocus);
    assert.deepEqual(focus.find(row => row.step === 'back')?.fields, [
      {field:'focus', cold:'body', full:'link'},
    ]);
    console.log('Departure seed refused after Back: focus falls to the body instead of the link.');
    console.error('');
    console.error('seed refused: losingFocus :: focus falls to the body instead of the link after Back');
    if (!subset) {
      const document = cases.find(({axes}) => axes.scroll).publications[0].full;
      const parts = readFileSync(join(document.site, 'index.html'), 'utf8').split('</body>');
      assert.equal(parts.length, 2, 'One document receives the scroll seed');
      const script = '<script>navigation.addEventListener("currententrychange",event=>{if(event.navigationType==="traverse")requestAnimationFrame(()=>scrollTo(0,0))})</script>';
      const resetScroll = (path, bytes) => path === '/' ? parts.join(script + '</body>') : bytes;
      const frames = await compare(browser, document, document, '/', [['scroll/link/back', scripts['scroll/link/back']]], resetScroll);
      assert.deepEqual(frames.find(row => row.step === 'back')?.fields, [
        {field:'scroll', cold:[0, 0], full:[0, 700]},
      ]);
      console.log('Scroll seed refused after Back: the viewport returns to 0 instead of 700.');
    }
  }
  for (let i = 0; i < cases.length; i += 4) {
    const rows = await Promise.all(cases.slice(i, i+4).map(async ({axes, findings, publications}) => {
      if (axes.request === 'url-source') return [];
      const inputs = Object.entries(scripts).filter(([walk, steps]) => applicable(axes, steps) &&
        (!subset || ['press/reload', 'link/back', 'scroll/link/back'].includes(walk)));
      if (!inputs.length) inputs.push(['open', []]);
      const rows = [];
      for (const {mode, cold, full} of publications) {
        covered.add(group(axes, mode, 'publish'));
        for (const [walk] of inputs) covered.add(group(axes, mode, walk));
        if (cold.ok && full.ok) {
          walks += inputs.length;
          checkpoints += inputs.reduce((sum, [, steps]) => sum + steps.length + 1, 0);
        }
        try {
          const address = axes.read === 'search' ? '/?q=chosen' : axes.read === 'fragment' ? '/#chosen' : '/';
          const differences = await compare(browser, cold, full, address, inputs);
          if (differences.length) rows.push({axes, findings, mode, differences});
        } catch (error) {
          rows.push({axes, findings, mode, differences:[{walk:'driver',step:'driver',fields:[{field:'driver',cold:error.message}]}]});
        }
      }
      return rows;
    }));
    observed.push(...rows.flat());
  }
  if (!subset) {
    const requestsStarted = performance.now();
    const requestCase = cases.find(({axes}) => axes.request === 'url-source');
    assert.ok(requestCase, 'the generator includes the URL-source case');
    for (const {mode, cold, full} of requestCase.publications) {
      assert.ok(cold.ok && full.ok, JSON.stringify({mode, cold:cold.errors, full:full.errors}));
      for (const publication of [cold, full]) {
        const html = publishedDocument(publication.site, '/detail/cold');
        assert.equal(html.split(launchTag).length, 2, mode + ' selects exactly one early request script');
      }
      const differences = [];
      for (const {name, steps, addresses} of requestWalks) {
        const resource = {server:resources, addresses, mode};
        differences.push(...await compare(browser, cold, full, addresses[0], [[name, steps]], undefined, resource));
        covered.add(group(requestCase.axes, mode, name));
        walks++;
        checkpoints += addresses.length;
      }
      if (differences.length) observed.push({axes:requestCase.axes, mode, findings:[], differences});

      const {name, steps, addresses} = requestWalks[0];
      const url = resources.origin + resourcePath(addresses[0]);
      const doubleGet = (path, bytes) => {
        if (path !== addresses[0]) return bytes;
        const segments = bytes.toString().split(launchTag);
        assert.equal(segments.length, 2, 'one early request script receives the duplicate');
        return segments.join(launchTag + 'fetch(' + JSON.stringify(url) + ');');
      };
      const seeded = await compare(browser, cold, full, addresses[0], [[name, steps]], doubleGet,
        {server:resources, addresses, mode:mode + ' seed'});
      assert.deepEqual(seeded.find(row => row.step === 'open')?.fields.find(row => row.field === 'gets'),
        {field:'gets', cold:{'/test-resource/cold':2}, full:{'/test-resource/cold':1}, expected:{'/test-resource/cold':1}});
      console.log(mode + ' duplicate early GET seed refused at the cold-open checkpoint');
    }
    console.log(`URL-source walks and seeds took ${Math.round(performance.now() - requestsStarted)} ms`);
  }
  for (const mode of subset ? [] : ['release', 'development']) for (const [address, walk, steps] of [
    ['/', 'link/back', ['shop-link', 'back']],
    ['/docs', 'link/back', ['nav-products', 'back']],
    ['/counter', 'press/link/back', ['counter-increment', 'nav-form', 'back']],
    ['/counter', 'press/reload', ['counter-increment', 'reload']],
    ['/form', 'type/link/back', ['type:reply-address', 'nav-counter', 'back']],
    ['/form', 'type/reload', ['type:reply-address', 'reload']],
    ['/live', 'press/link/back', ['live-mark', 'nav-counter', 'back']],
    ['/products', 'link/back', ['filter-storage', 'back']],
    ['/products?category=outside', 'link/back', ['filter-light', 'back']],
    ['/products/fold-box', 'press/link/back', ['cart-add', 'product-return', 'back']],
  ]) {
    const fixture = choice => stock.find(row => row.key === `web-fixture-${mode}-${choice}`).result;
    const axes = {home:'web-fixture',read:address};
    covered.add(group(axes, mode, walk));
    const differences = await compare(browser, fixture(true), fixture(false), address, [[walk, steps]]);
    walks++;
    checkpoints += steps.length + 1;
    if (differences.length) observed.push({axes, mode, findings:[], differences});
  }
} finally {
  resources.close();
  await browser.close();
  await browser.browser.close();
}

if (!subset && process.env.EXACT_COLD_ENTRY_DIFFERENCES) {
  writeFileSync(process.env.EXACT_COLD_ENTRY_DIFFERENCES, JSON.stringify(observed, null, 2));
}
console.log('| Home / router read / router write / link / derive / request | Mode | Findings | Visible differences (walk: step.fields) | Entry differences (informational) |');
console.log('| --- | --- | --- | --- | --- |');
for (const {axes, mode, findings, differences} of observed) {
  const cells = differences.filter(row => row.fields.length).map(({walk, step, fields}) => `${walk}: ${step}.${fields.map(value => value.field).join('+')}`);
  const key = label(axes);
  const entries = differences.filter(row => row.entry).length;
  console.log(`| ${key} | ${mode} | ${findings.join(', ')} | ${cells.join('; ')} | ${entries} |`);
}
const visible = observed.filter(({differences}) => differences.some(row => row.fields.length));
console.log(`${cases.length} apps, ${accepted.join('/')} full publications accepted (release/development), ${walks} paired walks, ${checkpoints} paired checkpoints, ${visible.length} visibly differing cases/modes, ${Math.round(performance.now() - started)} ms in ${browser.browser.browserType().name()}`);
const refused = cases.flatMap(({axes, publications}) => publications.filter(({full}) => !full.ok)
  .map(({mode, full}) => ({axes, mode, errors:full.errors})));
assert.deepEqual(accepted, [cases.length, cases.length], `The full session must accept every generated app\n${JSON.stringify(refused, null, 2)}`);
assert.equal(stock.filter(row => row.result.ok).length, subset ? 0 : 16, 'Both modes of each stock app publish');
if (!process.env.EXACT_COLD_ENTRY_OBSERVE) {
  const awaited = JSON.parse(readFileSync(new URL('./awaited.json', import.meta.url)));
  const keys = rows => rows.map(row => JSON.stringify(row)).sort();
  const expected = subset ? awaited.filter(([app, mode, walk]) => covered.has(JSON.stringify([app, mode, walk]))) : awaited;
  const actual = visible.flatMap(({axes, mode, differences}) =>
    differences.flatMap(({walk, step, fields}) => fields.map(({field, cold, full}) =>
      [label(axes), mode, walk, step, field, ...(field === 'gets' ? [cold, full] : [])])));
  assert.deepEqual(keys(actual), keys(expected), 'Update the ledger only after reading the visible result');
}
