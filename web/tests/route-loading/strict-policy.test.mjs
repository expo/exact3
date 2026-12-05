// A split app runs under the document policy its build emits: no `unsafe-eval`,
// no `unsafe-inline`; chunks load as modules authenticated by the import map.
import assert from 'node:assert/strict';
import {afterAll, beforeAll, test} from 'bun:test';
import {createHash} from 'node:crypto';
import {mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {suiteBrowser} from '../../../tools/browser/launch.mjs';
import {literalSource} from './admission-fixtures.mjs';
import {countDoors, pressModule, publicationCLI, seedPress} from './literal-browser.mjs';

const root = resolve(import.meta.dir, '../../..');
const fixture = import.meta.dir;
const contract = `routes nav
  home "/" render=build
  item "/items/:id" render=request
  about "/about" render=build

component App
  state count = 0
  action increment
    count = count + 1
  view
    column
      if top(nav).name == "home"
        link href=path("item", "one") testId="open"
          text "Open item"
      if top(nav).name == "item"
        text "Item" testId="item"
        link href=path("about") testId="about-link"
          text "About"
      if top(nav).name == "about"
        text "About" testId="about"
        link href=path("item", "one") testId="item-link"
          text "Item"
      button press=increment testId="increment"
        text count.toString() testId="count"
      text "End" height=1800
`;
const engines = {
  chromium: {},
  firefox: process.env.FIREFOX_BIN ? {executablePath: process.env.FIREFOX_BIN} : {},
  webkit: process.env.WEBKIT_BIN ? {executablePath: process.env.WEBKIT_BIN} : {},
};
let work, site, publisher;

function publishSite(name, text) {
  const app = join(work, name);
  mkdirSync(app);
  writeFileSync(join(app, 'app.contract'), text);
  writeFileSync(join(app, 'app.json'), readFileSync(join(fixture, 'app.json')));
  const out = join(work, name + '-site');
  const run = Bun.spawnSync([publisher, 'route_loading_publication', '--ignored', '--exact', '--nocapture'], {
    cwd: root, env: {...process.env, EXACT_ROUTE_LOADING_BUILD: JSON.stringify([app, out, false, true])},
  });
  assert.equal(run.exitCode, 0, run.stdout.toString() + run.stderr.toString());
  const line = run.stdout.toString().split('\n').find(l => l.startsWith('ROUTE_LOADING_JSON='));
  return {out, regions: JSON.parse(line.slice('ROUTE_LOADING_JSON='.length)).regions};
}

// The policy that names exactly a document's executable inline scripts.
function policyOf(html) {
  const inline = [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)]
    .filter(([, attributes]) => !/\bsrc=/.test(attributes) && !/type="application\//.test(attributes))
    .map(([, , body]) => `'sha256-${createHash('sha256').update(body).digest('base64')}'`);
  return `script-src 'self' ${inline.join(' ')}; worker-src 'none'`;
}

beforeAll(async () => {
  const build = Bun.spawn(['cargo', 'test', '-p', 'exact-static-web', '--test', 'cold-entries', '--no-run', '--message-format=json'], {
    cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0'}, stdout: 'pipe', stderr: 'inherit',
  });
  const messages = (await new Response(build.stdout).text()).trim().split('\n').map(line => JSON.parse(line));
  assert.equal(await build.exited, 0);
  publisher = messages.find(m => m.target?.name === 'cold-entries' && m.executable)?.executable;
  work = realpathSync(mkdtempSync(join(root, 'target/strict-policy-')));
  site = publishSite('app', contract);
}, 300000);
afterAll(() => { if (work) rmSync(work, {force: true, recursive: true}); });

// Serves a site with each cold document's own policy; `reply` may answer a chunk, `seed` may
// change a document and `press` the press loader, and a changed document is then served under
// the policy of its own inline scripts. A walk starts once the press loader's door is open.
async function walk(engine, reply, steps, {served = site, seed, press, waitUntil = 'load', violations = true, init, ready = waitUntil !== 'commit'} = {}) {
  const pressed = press && seedPress(served.out, press), loader = pressModule(served.out);
  const policy = served.regions.policies['index.html'];
  assert.match(policy, /^script-src 'self'( 'sha256-[^']+'){2,}; worker-src 'none'$/);
  const digests = text => text.match(/'sha256-[^']+'/g).sort();
  for (const [file, recorded] of Object.entries(served.regions.policies)) {
    const html = readFileSync(join(served.out, file), 'utf8');
    assert.deepEqual(digests(policyOf(html)), digests(recorded), 'the recorded policy names exactly the inline scripts');
  }
  const requests = [];
  const server = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch(request) {
    const path = new URL(request.url).pathname;
    requests.push(path);
    const custom = await reply?.(path, requests);
    if (custom) return custom;
    if (path.startsWith('/regions/')) {
      const body = pressed?.path === path ? pressed.body : Bun.file(join(served.out, path));
      return new Response(body, {headers: {'content-type': 'text/javascript'}});
    }
    const file = path === '/' ? 'index.html' : path.slice(1) + '/index.html';
    const html = readFileSync(join(served.out, file), 'utf8'), recorded = served.regions.policies[file];
    const body = pressed ? pressed.seal(seed ? seed(html) : html) : seed ? seed(html) : html;
    return new Response(body, {
      headers: {'content-type': 'text/html', 'content-security-policy': body !== html ? policyOf(body) : recorded ?? policy},
    });
  }});
  const browser = await suiteBrowser(engine, engines[engine]);
  const page = await browser.newPage();
  try {
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    if (init) await page.addInitScript(init);
    await page.addInitScript(countDoors);
    await page.addInitScript(() => {
      self.violations = [];
      addEventListener('securitypolicyviolation', e => self.violations.push(e.violatedDirective));
    });
    await page.goto(server.url.href, {waitUntil});
    await page.getByTestId('open').waitFor();
    const counted = () => requests.filter(p => p.startsWith('/regions/')).length;
    if (ready) {
      await page.waitForFunction(() => self.doors > 0);
      assert.deepEqual(requests.filter(p => p.startsWith('/regions/')), [loader],
        'a cold load requests its press loader once, after its map, and no chunk');
    }
    await steps({page, counted, requests});
    if (violations) assert.deepEqual(await page.evaluate(() => self.violations), [], engine + ' policy violations');
    return errors;
  } finally {
    await browser.close();
    server.stop(true);
  }
}

async function follow(page, testId, shown) {
  await page.getByTestId(testId).click();
  await page.getByTestId(shown).waitFor({timeout: 5000});
}

for (const engine of Object.keys(engines)) {
  test(engine + ' walks a first navigation, a second route and a revisit under the strict policy', async () => {
    await walk(engine, undefined, async ({page, counted}) => {
      await page.getByTestId('increment').click();
      await follow(page, 'open', 'item');
      assert.equal(counted(), 1 + 3, 'the press loader, then continuation, destination and source template');
      await follow(page, 'about-link', 'about');
      assert.equal(counted(), 1 + 4, 'one template for a new route');
      await follow(page, 'item-link', 'item');
      assert.equal(counted(), 1 + 4, 'a revisit requests nothing');
      assert.equal(await page.getByTestId('count').textContent(), '1');
      assert.equal(new URL(page.url()).pathname, '/items/one');
    });
  }, 60000);

  test(engine + ' refuses a tampered chunk', async () => {
    const item = site.regions.templates.item;
    const tampered = readFileSync(join(site.out, item), 'utf8') + ';self.tampered=1;';
    await walk(engine, path => path === item
      ? new Response(tampered, {headers: {'content-type': 'text/javascript'}}) : undefined,
    async ({page}) => {
      await page.getByTestId('open').click({noWaitAfter: true});
      await page.waitForTimeout(500);
      assert.equal(await page.evaluate(() => self.tampered), undefined, 'tampered bytes never run');
      assert.equal(await page.getByTestId('item').count(), 0, 'the tampered route is not shown');
    });
  }, 60000);

  test(engine + ' recovers from a failed chunk on the next navigation', async () => {
    // The press warm fails and so does the one retry the click makes; the module map
    // keeps no failure, so the next navigation fetches the chunk again and arrives.
    const item = site.regions.templates.item;
    let failed = 0;
    await walk(engine, path => path === item && failed++ < 2 ? new Response('no', {status: 500}) : undefined,
    async ({page, requests}) => {
      await page.getByTestId('open').click({noWaitAfter: true});
      await page.waitForTimeout(500);
      assert.equal(await page.getByTestId('item').count(), 0, 'the failed load does not arrive');
      assert.equal(new URL(page.url()).pathname, '/');
      assert.equal(await page.evaluate(() => navigation.transition), null, 'the failed navigation has ended');
      // WebKit's driver keeps waiting on the failed intercepted navigation before any locator
      // action, though the page has ended it; raw input presses the link as a person does.
      const box = await page.evaluate(() => document.querySelector('[data-testid=open]').getBoundingClientRect().toJSON());
      await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
      await page.getByTestId('item').waitFor({timeout: 5000});
      assert.equal(requests.filter(p => p === item).length, 3, 'the failed chunk is fetched again');
    });
  }, 60000);
}

// A chunk's specifier resolves only through the import map that follows the boot. A press
// made before the document is parsed (here, while the map is held) imports nothing: the door
// leaves it to the browser, which loads the destination document. With no map, nothing loads.
function streamed(served, held) {
  const html = readFileSync(join(served.out, 'index.html'), 'utf8');
  const at = html.indexOf('<script type="importmap">');
  assert.ok(at > 0 && html.indexOf('<script type="importmap">', at + 1) < 0, 'one import map');
  const bytes = new TextEncoder();
  return new Response(new ReadableStream({async start(controller) {
    controller.enqueue(bytes.encode(html.slice(0, at)));
    await held.promise;
    controller.enqueue(bytes.encode(html.slice(at)));
    controller.close();
  }}), {headers: {'content-type': 'text/html', 'content-security-policy': served.regions.policies['index.html']}});
}
for (const engine of Object.keys(engines)) {
  test(engine + ' imports nothing for a press made while the import map is held', async () => {
    const held = Promise.withResolvers();
    const destination = '<!doctype html><title>Item</title><link rel="icon" href="data:,"><p data-testid="item">Item document</p>';
    try {
      await walk(engine, path => path === '/' ? streamed(site, held)
        : path === '/items/one' ? new Response(destination, {headers: {'content-type': 'text/html'}}) : undefined,
      async ({page, counted, requests}) => {
        const box = await page.evaluate(() => document.querySelector('[data-testid=open]').getBoundingClientRect().toJSON());
        await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
        for (let tries = 0; !requests.includes('/items/one'); tries++) {
          assert.ok(tries < 50, 'the browser loads the destination document');
          await new Promise(resolve => setTimeout(resolve, 100));
        }
        held.resolve();
        await page.waitForURL(url => new URL(url).pathname === '/items/one', {timeout: 5000});
        assert.equal(counted(), 0, 'no chunk is imported before the map');
      }, {waitUntil: 'commit', violations: false});
    } finally { held.resolve(); }
  }, 60000);

  // Without the map the press loader's import fails before any fetch, so the press is left to
  // the browser as a document load.
  test(engine + ' loads nothing without the import map', async () => {
    const destination = '<!doctype html><title>Item</title><link rel="icon" href="data:,"><p data-testid="item">Item document</p>';
    await walk(engine, path => path === '/items/one' ? new Response(destination, {headers: {'content-type': 'text/html'}}) : undefined,
    async ({page, counted}) => {
      await page.getByTestId('open').click();
      await page.waitForURL(url => new URL(url).pathname === '/items/one', {timeout: 5000});
      assert.equal(counted(), 0, 'no chunk is requested');
      assert.equal(await page.getByTestId('item').textContent(), 'Item document', 'the press loads a document');
    }, {seed: html => html.replace(/<script type="importmap">[^<]*<\/script>/, ''), ready: false});
  }, 60000);

  // A warm that fails after its navigation was aborted starts no second load.
  test(engine + ' starts no retry for an aborted navigation whose warm fails late', async () => {
    const item = site.regions.templates.item, held = Promise.withResolvers();
    try {
      await walk(engine, path => path === item ? held.promise.then(() => new Response('no', {status: 500})) : undefined,
      async ({page, requests}) => {
        await page.evaluate(() => {
          self.aborted = 0;
          navigation.addEventListener('navigate', e => e.signal.addEventListener('abort', () => aborted++));
        });
        await page.getByTestId('open').click({noWaitAfter: true});
        await page.waitForTimeout(200);
        assert.equal(requests.filter(p => p === item).length, 1, 'the click joins the press warm');
        await page.evaluate(() => navigation.navigate('#elsewhere'));
        await page.waitForFunction(() => self.aborted === 1);
        held.resolve();
        await page.waitForTimeout(500);
        assert.equal(requests.filter(p => p === item).length, 1, 'no retry starts for the aborted navigation');
        assert.equal(await page.getByTestId('item').count(), 0);
      });
    } finally { held.resolve(); }
  }, 60000);
}

const once = (html, anchor, value) => {
  assert.equal(html.split(anchor).length, 2, 'the seed has exactly one anchor');
  return html.replace(anchor, value);
};
test('the map check refuses a loader that imports chunks by address', () =>
  assert.rejects(() => walk('chromium', undefined, async ({page, counted}) => {
    await page.waitForFunction(() => self.doors > 0);
    const before = counted();
    await page.getByTestId('open').click({noWaitAfter: true});
    await page.waitForTimeout(500);
    assert.equal(counted() - before, 0, 'no chunk is requested');
  }, {seed: html => once(html.replace(/<script type="importmap">[^<]*<\/script>/, ''), 'import("regions/', 'import("/regions/'),
    press: text => once(text, '))):import(path);', "))):import('/'+path);"), ready: false}),
  /no chunk is requested/), 60000);
test('the cold-load check refuses a document that fetches its press loader twice', () =>
  assert.rejects(() => walk('chromium', undefined, async () => {}, {seed: html => {
    const [whole, path] = html.match(/import\("(regions\/[^"]+)"\)/);
    return once(html, whole, `import("/${path}?again").then(()=>${whole})`);
  }}), /a cold load requests its press loader once/), 60000);
test('the late-failure check refuses a retry that ignores the abort', () =>
  assert.rejects(async () => {
    const item = site.regions.templates.item, held = Promise.withResolvers();
    try {
      await walk('chromium', path => path === item ? held.promise.then(() => new Response('no', {status: 500})) : undefined,
      async ({page, requests}) => {
        await page.getByTestId('open').click({noWaitAfter: true});
        await page.waitForTimeout(200);
        await page.evaluate(() => navigation.navigate('#elsewhere'));
        held.resolve();
        await page.waitForTimeout(500);
        assert.equal(requests.filter(p => p === item).length, 1, 'no retry starts for the aborted navigation');
      }, {press: text => once(text, 'warmed.catch(()=>(s.throwIfAborted(),import(path)))', 'warmed.catch(()=>import(path))')});
    } finally { held.resolve(); }
  }, /no retry starts for the aborted navigation/), 60000);

// A split document with a tab list carries the tab-key helper after its boot; its policy,
// read from the finished document, lets the helper run.
const tabsContract = contract.replace('    column\n', `    column
      row role="tablist"
        button role="tab" testId="first-tab"
          text "First"
        button role="tab" testId="second-tab"
          text "Second"
`);
let tabs;
for (const engine of Object.keys(engines)) {
  test(engine + ' runs the tab-key helper under the policy of a split document', async () => {
    tabs ??= publishSite('tabs', tabsContract);
    assert.ok(tabs.regions, 'the tab list app is split');
    const html = readFileSync(join(tabs.out, 'index.html'), 'utf8');
    assert.equal(policyOf(html).match(/'sha256-/g).length, 3, 'boot, map and the tab-key helper');
    await walk(engine, undefined, async ({page}) => {
      await page.getByTestId('first-tab').focus();
      await page.keyboard.press('ArrowRight');
      assert.equal(await page.evaluate(() => document.activeElement?.dataset.testid), 'second-tab');
      await follow(page, 'open', 'item');
    }, {served: tabs});
  }, 60000);
}
test('the tab-list check refuses a policy read before the helper was added', () =>
  assert.rejects(async () => {
    const tabs = publishSite('tabs-seed', tabsContract), policies = tabs.regions.policies;
    policies['index.html'] = policies['index.html'].replace(/ 'sha256-[^']+';/, ';');
    await walk('chromium', undefined, async () => {}, {served: tabs});
  }, /the recorded policy names exactly the inline scripts/), 120000);

// The loader's law (LLP 1177.022 §4.3): whatever the number of routes N, a cold load requests no
// chunk, the first navigation three (continuation, destination and source template), a new route
// one and a revisit none; and each press does the same bookkeeping (lookups and writes of maps
// and sets, route-table searches, template registrations) at every N and through a template that
// carries 256 members. Each extra route has its own view. Counted at N = 8 and 64 and through the
// 256-member template, with the publication and step times beside each count. N = 512 and a page
// that links to 256 routes are not counted here: the cold entry's publication of 512 routes with
// distinct views does not finish in 1,200 s, because it evaluates each route's guard and builds
// each arm's route model against the whole route table. The router's reads of its stack search
// the tab list once per route on each press; they are logged, not bounded here.
const sized = (count, {members = 1} = {}) => contract
  .replace('  about "/about" render=build\n', '  about "/about" render=build\n' +
    Array.from({length: count - 3}, (_, i) => `  extra${i} "/extra/${i}" render=build\n`).join(''))
  .replace('          text "Item"\n', `          text "Item"
        link href=path("extra0") testId="extra-link"
          text "Extra"
      if top(nav).name == "extra0"
${Array.from({length: members}, (_, i) => `        text "Extra 0 member ${i}"${i ? '' : ' testId="extra"'}\n`).join('')}        link href=path("item", "one") testId="extra-item"
          text "Item"
${Array.from({length: count - 4}, (_, i) => `      if top(nav).name == "extra${i + 1}"
        text "Extra ${i + 1}"
`).join('')}`);
// Counts each kind of bookkeeping call from a press's pointer-down until its navigation ends.
function countBookkeeping() {
  const kinds = {'Map.get': Map.prototype.get, 'Map.set': Map.prototype.set, 'Map.has': Map.prototype.has,
    'Map.delete': Map.prototype.delete, 'Set.add': Set.prototype.add, 'Set.has': Set.prototype.has,
    'Set.delete': Set.prototype.delete, 'Array.find': Array.prototype.find};
  self.bookkeeping = null;
  for (const [kind, original] of Object.entries(kinds)) {
    const [type, method] = kind.split('.');
    self[type].prototype[method] = function (...args) {
      if (self.bookkeeping) {
        // The router reads its stack through a tab search, and the view patch keys the children it
        // reconciles: work of the router and of the view, kept apart from the loader's.
        const stack = new Error().stack;
        const counted = kind === 'Array.find' && / \[as stack\]/.test(stack) ? 'router stack'
          : /^\s+at (new Map \(<anonymous>\)\n\s+at )?patch /m.test(stack.split('\n').slice(2, 4).join('\n')) ? 'view patch' : kind;
        self.bookkeeping[counted] = (self.bookkeeping[counted] ?? 0) + 1;
      }
      return original.apply(this, args);
    };
  }
  addEventListener('pointerdown', () => { self.bookkeeping = {}; }, {capture: true});
  const end = () => { self.counted = self.bookkeeping; self.bookkeeping = null; };
  addEventListener('DOMContentLoaded', () => {
    navigation.addEventListener('navigatesuccess', end);
    navigation.addEventListener('navigateerror', end);
  });
}
const lawSites = new Map(), lawCounts = new Map();
async function requestLaw(count, {press, shape = {}, name = 'routes-' + count} = {}) {
  if (!lawSites.has(name)) {
    const start = performance.now();
    lawSites.set(name, {...publishSite(name, sized(count, shape)), ms: Math.round(performance.now() - start)});
  }
  const served = lawSites.get(name);
  assert.equal(Object.keys(served.regions.templates).length, count, 'every route publishes a template');
  const steps = [];
  await walk('chromium', undefined, async ({page, counted}) => {
    for (const [testId, shown, law, reason] of [
      ['open', 'item', 3, 'the first navigation requests three chunks'],
      ['about-link', 'about', 1, 'a new route requests one chunk'],
      ['extra-link', 'extra', 1, 'a further new route requests one chunk'],
      ['extra-item', 'item', 0, 'a revisit requests no chunk'],
      ['about-link', 'about', 0, 'a second revisit requests no chunk'],
    ]) {
      const before = counted(), start = performance.now();
      await page.evaluate(() => { self.counted = null; });
      await follow(page, testId, shown);
      await page.evaluate(() => new Promise(requestAnimationFrame));
      assert.equal(counted() - before, law, reason);
      steps.push({requests: counted() - before, work: await page.evaluate(() => self.counted),
        ms: Math.round(performance.now() - start)});
    }
  }, {served, press, init: countBookkeeping});
  console.info('LOADER_LAW', JSON.stringify({routes: count, ...shape, publishMs: served.ms, steps}));
  const work = steps.map(({work: {'router stack': router, 'view patch': patch, ...loader}}) => loader);
  const patched = steps.map(({work}) => work['view patch'] ?? 0);
  if (!lawCounts.has('base')) lawCounts.set('base', {work, patched});
  const base = lawCounts.get('base');
  assert.deepEqual(work, base.work, 'each press does the same bookkeeping at every size');
  // Patching keys each child it mounts or removes once or twice: the 255 members beyond the base
  // template's one cost at most 2 each, and nothing else grows.
  const members = (shape.members ?? 1) - 1;
  patched.forEach((n, i) => assert.ok(n <= base.patched[i] + 2 * members,
    `the view patch of step ${i + 1} grows only with the members it mounts (${n} > ${base.patched[i]} + 2 × ${members})`));
}
test('the loader does the same work at 8 and 64 routes and through a 256-member template', async () => {
  for (const count of [8, 64]) await requestLaw(count);
  await requestLaw(64, {shape: {members: 256}, name: 'group-64'});
}, 120000);
test('the request law refuses a loader that loads each chunk twice', () =>
  assert.rejects(() => requestLaw(8, {press: html => {
    const anchor = '))):import(path);';
    assert.equal(html.split(anchor).length, 2, 'the seed has exactly one anchor');
    return html.replace(anchor, "))):import(path).then(m=>import('/'+path+'?again').then(()=>m));");
  }}), /the first navigation requests three chunks/), 120000);
test('the work law refuses a loader that looks up every route on each press', async () => {
  await requestLaw(8);
  await assert.rejects(() => requestLaw(64, {press: html => {
    const anchor = 'if(!name||need.some(([,p])=>held.has(p)))return;';
    assert.equal(html.split(anchor).length, 2, 'the seed has exactly one anchor');
    return html.replace(anchor, 'if(!name||rows.filter(([,p])=>held.has(p)).length||need.some(([,p])=>held.has(p)))return;');
  }}), /each press does the same bookkeeping at every size/);
}, 300000);

// Each loader selection runs under its own document's policy: the literal door (built by the
// CLI, as literal publications are), a navigate handler that redirects the first link, and a
// press whose routes share one template address.
const redirectContract = `routes nav
  home "/" render=build
  item "/items/:id" render=request
  other "/other" render=request

component App
  state count = 0
  action increment
    count = count + 1
  action redirect(url: string)
    nav = go(nav, "/other")
  view
    main navigationKey=\`\${top(nav).id}\` navigate=redirect
      if top(nav).name == "home"
        link href=path("item", "one") testId="open"
          text "Open item"
      if top(nav).name == "other"
        text "Other" testId="other"
      button press=increment testId="increment"
        text count.toString() testId="count"
`;
const singleContract = `routes nav
  home "/" render=build
  item "/items/:id" render=request
  other "/other/:id" render=request

component App
  state count = 0
  action increment
    count = count + 1
  view
    column
      link href=path("item", "one") testId="open"
        text "Open item"
      link href=path("other", "one") testId="other-link"
        text "Other"
      button press=increment testId="increment"
        text count.toString() testId="count"
      text "End" height=1800
`;
async function publishLiteral(name, text) {
  const cli = await publicationCLI(), app = join(work, name), out = join(work, name + '-site');
  mkdirSync(app);
  writeFileSync(join(app, 'app.contract'), text);
  writeFileSync(join(app, 'app.json'), readFileSync(join(fixture, 'app.json')));
  const run = Bun.spawnSync([cli, '--static-web', 'build', app, '--out', out, '--json'], {cwd: root});
  const result = JSON.parse(run.stdout.toString());
  assert.equal(result.exit_code, 0, JSON.stringify(result.findings));
  return {out, regions: result.result.regions};
}
// Each selection names the loader text its document must carry.
const selections = {
  literal: [() => publishLiteral('literal', literalSource({nested: true})),
    [['open', 'item', '/b', 3], ['home', 'count', '/', 0], ['open', 'item', '/b', 0], ['home', 'count', '/', 0]],
    html => html.includes('function regionFallback(')],
  redirect: [() => publishSite('redirect', redirectContract), [['open', 'other', '/other', 4]],
    html => html.includes('fetchCode') && html.includes('regionFallback') && !html.includes('precommitHandler')],
  single: [() => publishSite('single', singleContract),
    [['open', 'count', '/items/one', 2], ['other-link', 'count', '/other/one', 0]],
    html => html.includes("press('addEventListener')") && html.includes('],name];')],
};
for (const [name, [publish, steps, selected]] of Object.entries(selections)) {
  let served;
  for (const engine of Object.keys(engines)) {
    test(`${engine} walks the ${name} selection under the strict policy`, async () => {
      served ??= await publish();
      assert.ok(served.regions, 'the selection publishes deferred chunks');
      const loader = readFileSync(join(served.out, pressModule(served.out)), 'utf8');
      assert.ok(selected(loader), `the document's press loader is the ${name} loader`);
      await walk(engine, undefined, async ({page, counted}) => {
        await page.getByTestId('increment').click();
        for (const [testId, shown, path, law] of steps) {
          const before = counted();
          await page.getByTestId(testId).click();
          await page.waitForURL(url => new URL(url).pathname === path, {timeout: 5000});
          await page.getByTestId(shown).waitFor({timeout: 5000});
          assert.equal(counted() - before, law, `${testId} requests ${law} chunks`);
        }
        assert.deepEqual(await page.evaluate(() => [navigation.entries().length, document.querySelector('[data-testid=count]')?.textContent]),
          [steps.length + 1, '1'], 'the walk stays in one document and keeps its state');
      }, {served});
    }, 120000);
  }
}
