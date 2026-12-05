import assert from 'node:assert/strict';
import {afterAll, beforeAll, test} from 'bun:test';
import {mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {suiteBrowser} from '../../../tools/browser/launch.mjs';
import {documentFor} from '../routes-publication.mjs';
import {webPublisher} from '../support/browser.mjs';
import {flattenedSource, literalSource} from './admission-fixtures.mjs';
import {byteReport, compareCorpusBuild} from './publication-bytes.mjs';
import {wrapChunk, writeChunk} from './literal-browser.mjs';

const root = resolve(import.meta.dir, '../../..');
let executable;
const main = process.env.EXACT_ROUTE_LOADING_MAIN;
const requestSource = readFileSync(join(import.meta.dir, 'app.contract'), 'utf8');
let work, browser;

beforeAll(async () => {
  const configured = process.env.EXACT_ROUTE_LOADING_CLI;
  executable = webPublisher(configured ? resolve(configured) : undefined);
  work = realpathSync(mkdtempSync(join(root, 'target/literal-admission-')));
  browser = await suiteBrowser('chromium');
}, 120000);
afterAll(async () => {
  if (browser) await browser.close();
  if (work) rmSync(work, {recursive: true, force: true});
});

function fixture(code, exactPath = false) {
  const app = mkdtempSync(join(work, 'app-'));
  writeFileSync(join(app, 'app.contract'), code);
  const manifest = JSON.parse(readFileSync(join(import.meta.dir, 'app.json')));
  if (exactPath) manifest.web_host = 'exact-path';
  writeFileSync(join(app, 'app.json'), JSON.stringify(manifest));
  return app;
}

function publish(app, dev = false, refused = false, cli = executable) {
  const out = join(mkdtempSync(join(work, 'build-')), 'site');
  const run = Bun.spawnSync([cli, '--static-web', 'build', app, '--out', out, '--json',
    ...(dev ? ['--dev'] : [])], {cwd: root});
  const result = JSON.parse(run.stdout.toString());
  if (refused) {
    assert.equal(run.exitCode, 1, run.stdout.toString());
    return result.findings;
  }
  assert.equal(run.exitCode, 0, run.stdout.toString() + run.stderr.toString());
  assert.equal(result.exit_code, 0, run.stdout.toString());
  return {out, routes: JSON.parse(readFileSync(join(out, 'routes.json'))), regions: result.result.regions};
}

async function open(site, run, {exactPath = false, init} = {}) {
  const documents = [];
  const server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
    const {pathname, search} = new URL(request.url);
    if (pathname === '/favicon.ico') return new Response(null, {status: 204});
    if (pathname.startsWith('/regions/')) {
      return new Response(Bun.file(join(site.out, pathname)), {headers: {'content-type': 'text/javascript'}});
    }
    const row = exactPath ? {document: join(pathname, 'index.html')} : documentFor(site.routes, pathname + search);
    documents.push(pathname + search);
    return new Response(Bun.file(join(site.out, row.document)), {status: row.status ?? 200,
      headers: {'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store'}});
  }});
  const page = await browser.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  try {
    if (init) await page.addInitScript(init);
    await run(page, server.url, documents);
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
    server.stop(true);
  }
}

for (const dev of [false, true]) {
  const mode = dev ? 'development' : 'release';
  test(`A1 ${mode} exact-path entry reads its opening query`, async () => {
    const site = publish(fixture(literalSource({query: true, quiet: true}), true), dev);
    await open(site, async (page, origin) => {
      await page.goto(new URL('/?q=red', origin).href);
      assert.equal(await page.getByTestId('query').textContent(), 'red', 'pathname document reads q');
      await page.reload();
      assert.equal(await page.getByTestId('query').textContent(), 'red', 'pathname document reads q on reload');
    }, {exactPath: true});
  });
  test(`A2 ${mode} exact URL keeps its authored status`, async () => {
    const site = publish(fixture(literalSource({query: true, quiet: true, status: true})), dev);
    await open(site, async (page, origin) => {
      const response = await page.goto(origin.href);
      assert.equal(response.status(), 503, 'the matching root row carries 503');
      assert.equal(await page.title(), 'Retry');
    });
  });
  test(`A3 ${mode} a route can own the former query shell path`, () => {
    const invalid = fixture(literalSource({query: true, quiet: true, collision: '/routes/0.html'}));
    assert.match(publish(invalid, dev, true)[0].message, /^Table: item;/);
    const site = publish(fixture(literalSource({collision: '/routes/0', nested: true})), dev);
    assert.equal(documentFor(site.routes, '/').document, 'index.html');
    assert.equal(documentFor(site.routes, '/routes/0').document, 'routes/0/index.html');
    assert.ok(readFileSync(join(site.out, 'routes/0/index.html')).length);
    assert.throws(() => readFileSync(join(site.out, 'routes/0.html')), {code: 'ENOENT'});
  });
  test(`B1 ${mode} a counter and a query read coexist on cold entry`, async () => {
    const site = publish(fixture(literalSource({one: true, query: true})), dev);
    await open(site, async (page, origin) => {
      await page.goto(new URL('/?q=red', origin).href);
      await page.getByTestId('increment').click();
      assert.equal(await page.getByTestId('count').textContent(), '1');
      assert.equal(await page.getByTestId('query').textContent(), 'red', 'counter document reads q');
      await page.reload();
      assert.equal(await page.getByTestId('query').textContent(), 'red', 'counter document reads q on reload');
    });
  });
  test(`B2 ${mode} reload keeps the query visit id`, async () => {
    const site = publish(fixture(literalSource({one: true, query: true, visit: true})), dev);
    await open(site, async (page, origin) => {
      await page.goto(origin.href);
      const initial = await page.getByTestId('visit').textContent();
      await page.getByTestId('next').click();
      await page.waitForURL('**/?q=next', {timeout: 4000});
      await page.waitForFunction(id => document.querySelector('[data-testid=visit]').textContent !== id, initial,
        {timeout: 4000});
      const visit = await page.getByTestId('visit').textContent();
      await page.reload();
      assert.equal(await page.getByTestId('visit').textContent(), visit, 'reload restores the current visit id');
      assert.equal(await page.getByTestId('query').textContent(), 'next');
    });
  });
  test(`C1 ${mode} the ordinary navigation handler keeps a shared counter`, async () => {
    const site = publish(fixture(literalSource({shared: true})), dev);
    await open(site, async (page, origin, documents) => {
      await page.goto(origin.href);
      await page.getByTestId('increment').click();
      await page.getByTestId('open').click();
      await page.getByTestId('item').waitFor({timeout: 4000});
      assert.equal(await page.getByTestId('destination-count').textContent(), '1', 'the other route reads the same counter');
      assert.deepEqual(documents, ['/']);
    }, {init: () => {
      delete window.NavigationPrecommitController;
      const intercept = NavigateEvent.prototype.intercept;
      NavigateEvent.prototype.intercept = function(options) {
        if (Object.hasOwn(options, 'precommitHandler')) throw new Error('precommitHandler is forbidden');
        return intercept.call(this, options);
      };
    }});
  });
  test(`C2 ${mode} hiding the precommit constructor keeps the request route counter`, async () => {
    const site = publish(fixture(requestSource), dev);
    await open(site, async (page, origin, documents) => {
      await page.goto(origin.href);
      assert.equal(await page.evaluate(() => typeof NavigationPrecommitController), 'undefined');
      await page.getByTestId('increment').click();
      await page.getByTestId('open').click();
      await page.getByTestId('item').waitFor({timeout: 4000});
      assert.equal(await page.getByTestId('count').textContent(), '1', 'the request route reads the same counter');
      assert.deepEqual(documents, ['/']);
    }, {init: () => { delete window.navigation; }});
  });
}

test('an uncached literal Back restores window scroll and initializes the page-local draft', async () => {
  const site = publish(fixture(literalSource({draft: true, nested: true})));
  assert.ok(site.regions, 'this page uses the literal door');
  await open(site, async (page, origin, documents) => {
    await page.goto(origin.href);
    const draft = page.getByTestId('draft');
    await draft.fill('A local draft');
    assert.equal(await page.getByTestId('draft-text').textContent(), 'A local draft');
    await page.evaluate(() => scrollTo(0, 420));
    await page.waitForFunction(() => scrollY === 420);
    await page.getByTestId('open').evaluate(link => link.click());
    await page.getByTestId('item').waitFor({timeout: 4000});
    assert.deepEqual(documents, ['/', '/b'], 'the unsupported door follows the document link');
    await page.goBack();
    await draft.waitFor({timeout: 4000});
    assert.deepEqual(documents, ['/', '/b', '/'], 'Back loads an uncached document');
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.deepEqual(await page.evaluate(() => [scrollY, history.scrollRestoration]), [420, 'auto']);
    assert.equal(await draft.inputValue(), '', 'the input opts out of browser form restoration');
    assert.equal(await page.getByTestId('draft-text').textContent(), '', 'the page state starts from its declaration');
  }, {init: () => { delete window.navigation; }});
});

async function checkDestination(page, expected) {
  assert.equal(await page.getByTestId('item').count(), 1, 'the destination paints its item');
  assert.equal(await page.locator('body').innerText(), expected);
}

test('a flattened view and its destination shape group run cold and through the door', async () => {
  const app = fixture(flattenedSource());
  const site = publish(app);
  assert.ok(site.regions, 'the flattened fixture uses the literal door');
  const template = readFileSync(join(site.out, site.regions.templates.item), 'utf8');
  const continuation = readFileSync(join(site.out, site.regions.continuation), 'utf8');
  assert.match(template, /function j\d+\(/, 'the template carries its view functions');
  assert.match(template, /const shapeSites=/, 'the template carries its shape group');
  assert.doesNotMatch(readFileSync(join(site.out, 'b/index.html'), 'utf8'), /const shapeSites=/,
    'the cold destination uses the scalar path');
  assert.doesNotMatch(continuation, /function (?:j|shape)\d+\(/, 'the continuation shares the runtime');
  const cold = async publication => {
    const text = new Map();
    await open(publication, async (page, origin) => {
      for (const path of ['/', '/b']) {
        await page.goto(new URL(path, origin).href);
        assert.deepEqual(await page.getByTestId('template-row').allTextContents(), ['One', 'Two']);
        text.set(path, await page.locator('body').innerText());
      }
      await page.getByTestId('second').click();
      assert.equal(await page.getByTestId('first').textContent(), 'Changed');
    });
    return text;
  };
  const expected = await cold(main ? publish(app, false, false, main) : publish(app, true));
  if (main) assert.deepEqual(await cold(publish(app, true)), expected);
  assert.deepEqual(await cold(site), expected);
  await open(site, async (page, origin, documents) => {
    await page.goto(origin.href);
    await page.getByTestId('draft').fill('Retained');
    await page.getByTestId('open').click();
    await page.getByTestId('item').waitFor({timeout: 4000});
    await checkDestination(page, expected.get('/b'));
    assert.deepEqual(documents, ['/'], 'the browser continues in the source document');
    await page.getByTestId('first').click();
    assert.equal(await page.getByTestId('second').textContent(), 'Changed');
    await page.goBack();
    await page.getByTestId('draft').waitFor({timeout: 4000});
    assert.equal(await page.getByTestId('draft').inputValue(), 'Retained');
    await page.reload();
    assert.equal(await page.locator('body').innerText(), expected.get('/'));
  });
});

test('the literal door recovers by document when a generated view function is undefined', async () => {
  const site = publish(fixture(flattenedSource()));
  const path = join(site.out, site.regions.templates.item);
  const template = readFileSync(path, 'utf8');
  const called = template.match(/,(j\d+),j\d+,\[k/)?.[1];
  assert.ok(called, 'the keyed view calls its generated function');
  const declaration = `function ${called}(`;
  assert.equal(template.split(declaration).length, 2, 'the seed removes one definition');
  const seeded = template.replace(declaration, 'function missingDefinition(');
  writeChunk(site.out, site.regions.templates.item, wrapChunk(seeded, `return ()=>{
    try{return view()}catch(error){sessionStorage.setItem('templateFailure',error.name+': '+error.message);throw error;}
  };`));
  await open(site, async (page, origin, documents) => {
    await page.goto(new URL('/b', origin).href);
    const expected = await page.locator('body').innerText();
    await page.goto(origin.href);
    await page.getByTestId('open').click();
    await page.getByTestId('item').waitFor();
    await checkDestination(page, expected);
    assert.deepEqual(documents, ['/b', '/', '/b']);
    assert.equal(await page.evaluate(() => sessionStorage.getItem('templateFailure')),
      `ReferenceError: ${called} is not defined`);
    console.info(`Template seed refused with ReferenceError for ${called}`);
  });
}, 10000);

test('a template carries one shape record per selected site', () => {
  // One shared column has at most three row functions, one action, one read and one version.
  const check = (groups, sites, declarations) => {
    assert.equal(groups.length, 1, 'the selected destination has one shape group');
    assert.equal(groups[0].length, sites, 'the group has one record per selected site');
    assert.ok(declarations <= 6, 'the shared shape bodies have a fixed bound');
  };
  const readings = [8, 64].map(sites => {
    const start = performance.now();
    const site = publish(fixture(flattenedSource(sites)));
    const item = readFileSync(join(site.out, site.regions.templates.item), 'utf8');
    const home = readFileSync(join(site.out, site.regions.templates.home), 'utf8');
    assert.doesNotMatch(home, /const shapeSites=/, 'the form has no destination group');
    const payload = item.match(/const shapeSites=(\[\[.*?\]\]);function shapeSlot/)?.[1];
    const groups = JSON.parse(payload);
    const declarations = [...item.matchAll(/function shape\d+\(/g)].length;
    const ms = performance.now() - start;
    check(groups, sites, declarations);
    assert.throws(() => check([[...groups[0], groups[0][0]]], sites, declarations),
      /one record per selected site/);
    return {sites, declarations, ms};
  });
  assert.equal(readings[0].declarations, readings[1].declarations);
  console.info('Template shape work', JSON.stringify(readings));
}, 30000);

test.skipIf(!main)('D the byte comparison refuses missing and unexpected admission', () => {
  const app = fixture(literalSource({nested: true}));
  const scroller = fixture(literalSource({scroller: true, nested: true}));
  const missing = byteReport(), unexpected = byteReport();
  compareCorpusBuild(missing, 'missing/cohort-literal', app, false, join(work, 'missing'),
    {root, baseline: main, executable: main}, true);
  compareCorpusBuild(unexpected, 'unexpected/full-scroller', scroller, false, join(work, 'unexpected'),
    {root, baseline: main, executable}, false, app);
  assert.deepEqual([missing.failures[0]?.[1], unexpected.failures[0]?.[1]],
    ['required deferred regions', 'unexpected deferred regions']);
});

// The request kernel adopts the cold page, and the page's field is kept on
// every route. The cold scalar script gives an unread field no model.
const adoptedField = (field, actions, destination = '') => `routes nav
  home "/" render=build
  item "/items/:id" render=request

component App
  state count = 0
${actions}  action increment
    count = count + 1
  view
    column
      if top(nav).name == "home"
        link href=path("item", "one") testId="open"
          text "Open item"
      if top(nav).name == "item"
        text "Item" testId="item"
${destination}      ${field}
      button press=increment testId="increment"
        text count.toString() testId="count"
`;
const keptField = adoptedField('input value=kept readonly=false aria-label=label testId="kept"',
  '  state kept = ""\n  state label = "Kept"\n  action relabel(value: string)\n    label = value\n',
  '        input input=relabel aria-label="Second" testId="second"\n');
const countedField = adoptedField('input input=deliver aria-label="Counted" testId="counted"\n      text deliveries.toString() testId="deliveries"',
  '  state deliveries = 0\n  action deliver(value: string)\n    deliveries = deliveries + 1\n');
const leaveEarly = 'patch(r,source);for(const [n,v]of controlEarly)n.model=v;controlEarly=null;';

async function adopted(source, scalar, kernelSeed, run) {
  const site = publish(fixture(source));
  assert.ok(site.regions, 'the cold page loads the request kernel');
  const opening=readFileSync(join(site.out, 'index.html'), 'utf8');
  assert.equal(opening.includes('controlActivate()') || opening.includes('function controlAdopt('), !scalar,
    'the cold page activates its controls early unless it uses the scalar script');
  const path = join(site.out, site.regions.continuation);
  const kernel = readFileSync(path, 'utf8');
  assert.equal(kernel.split(leaveEarly).length, 2, 'the kernel leaves early mode once, after adopting');
  writeChunk(site.out, site.regions.continuation, kernelSeed(kernel));
  let read;
  await open(site, async (page, origin, documents) => {
    await page.goto(origin.href);
    read = await run(page);
    assert.deepEqual(documents, ['/'], 'the kernel continues in the cold document');
  });
  return read;
}

const follow = async page => {
  await page.getByTestId('open').click();
  await page.getByTestId('item').waitFor({timeout: 4000});
};

test('the request kernel records the models of the cold page it adopts', async () => {
  const typed = kernelSeed => adopted(keptField, true, kernelSeed, async page => {
    await page.getByTestId('kept').fill('abc');
    await follow(page);
    await page.getByTestId('second').fill('Relabelled');
    await page.waitForFunction(() =>
      document.querySelector('[data-testid=kept]').getAttribute('aria-label') === 'Relabelled');
    return page.getByTestId('kept').inputValue();
  });
  assert.equal(await typed(s => s), 'abc');
  // A kernel that drops its queue leaves the field without a model, and the
  // next visit of its row writes the published value over the typed text.
  assert.equal(await typed(s => s.replace(leaveEarly, 'patch(r,source);controlEarly=null;')), '');
  console.info('A kernel that drops its queued models is refused');
});

test('the request kernel delivers nothing the cold page delivered', async () => {
  const delivered = kernelSeed => adopted(countedField, false, kernelSeed, async page => {
    await page.getByTestId('counted').fill('abc');
    const before = await page.getByTestId('deliveries').textContent();
    await follow(page);
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    return [before, await page.getByTestId('deliveries').textContent(), await page.getByTestId('counted').inputValue()];
  });
  assert.deepEqual(await delivered(s => s), ['1', '1', 'abc']);
  // Replaying the adopted input runs the cold document’s reader a second time.
  const replay='patch(r,source);for(const [n]of controlEarly)if(n._input&&n.value!==n.defaultValue)n._input.call(n,{target:n,stopPropagation(){}});controlEarly=null;';
  assert.deepEqual(await delivered(s => s.replace(leaveEarly, replay)), ['1', '2', 'abc']);
  console.info('A kernel that delivers again is refused');
});
