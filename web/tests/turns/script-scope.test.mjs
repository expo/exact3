import { expect, test } from 'bun:test';
import { mkdtemp, mkdir, readdir, readFile, rm } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { inspect } from './script-scope.mjs';

const engine = Bun.env.EXACT_SCRIPT_SCOPE_BROWSER ?? 'chromium';
const routeHref = Buffer.from((await Bun.file(new URL('../../src/route-href.js', import.meta.url)).text()).trimEnd());

test('a free reference in an emitted script fails the document scope check', () => {
  const first = '<script>const items = [1]; const key = "a";</script>';
  const second = '<script>(() => { const {a: local} = {a: 4}; return items.map(v => ({[key]: v + local})); })();</script>';
  const third = '<script>try { items.length } catch (local) { console.error(local); }</script>';
  expect(inspect(first + second + third)).toEqual({ scripts: 3, modules: new Map(), errors: [] });
  expect(inspect(first + second.replace('v + local', 'v + missing') + third).errors).toEqual(['missing']);
  expect(inspect(first + second.replace('v + local', 'v + local + sibling') +
    '<script>function other(sibling) { return sibling; }</script>').errors).toEqual(['sibling']);
  expect(inspect('<script>const JSON = ;</script>').errors[0]).toStartWith('script 1:');
});

test('optional names need their emitted guards', () => {
  const guards = [
    ["if(typeof kept==='function'){const old=kept;kept=old;}", [['if(typeof kept===\'function\')', 'if(true)']], 'kept'],
    ["const clean=typeof leafPaint==='undefined'||!leafPaint.size;", [["typeof leafPaint==='undefined'||", '']], 'leafPaint'],
    ["if(typeof deriveCache!=='undefined')deriveCache.clear();", [["if(typeof deriveCache!=='undefined')", '']], 'deriveCache'],
    ["function scopeUse(kind,id){}scopeUse('b','a');scopeUse('r','z');function retire(key){return key[0]==='b'?1:key[0]==='r'?2:deriveCache;}",
      [["key[0]==='r'", "key[0]==='d'"], ["scopeUse('r','z')", "scopeUse('d','z')"]], 'deriveCache'],
    ['function region(id,key,visible,version,compute,members){return members?scopeCovered():null}region(1,2,3,4,5);',
      [['members?scopeCovered()', 'true?scopeCovered()'], ['region(1,2,3,4,5)', 'region(1,2,3,4,5,()=>[])']], 'scopeCovered'],
    ['const writes=[-1];function applyWrite(i){if(writes[i]>=0)ended.add(i);}',
      [['writes[i]>=0', 'true'], ['writes=[-1]', 'writes=[0]']], 'ended'],
  ];
  for (const [source, seeds, name] of guards) {
    expect(inspect(`<script>${source}</script>`).errors).toEqual([]);
    for (const [from, to] of seeds) {
      expect(source.split(from)).toHaveLength(2);
      expect(inspect(`<script>${source.replace(from,to)}</script>`).errors).toEqual([name]);
    }
  }
});

test('classic scripts read declarations available in document order', () => {
  for (const declaration of ['const late=()=>{}', 'let late=()=>{}', 'function late(){}']) {
    expect(inspect(`<script>late()</script><script>${declaration}</script>`).errors).toEqual(['late']);
    expect(inspect(`<script>${declaration}</script><script>late()</script>`).errors).toEqual([]);
  }
});

test('region modules named by the import map are read each in its own module scope', () => {
  const template = '/regions/' + 'a'.repeat(43) + '.js';
  const continuation = '/regions/' + 'b'.repeat(43) + '.js';
  const integrity = {[continuation]: 'sha256-' + 'b'.repeat(43), [template]: 'sha256-' + 'a'.repeat(43)};
  const html = imports => `<script>(()=>{const local=1;navigation.addEventListener('navigate',e=>import("${continuation.slice(1)}"));})()</script>` +
    `<script type="importmap">${JSON.stringify(imports ? {imports: {'regions/': '/regions/'}, integrity} : {integrity})}</script>` +
    '<script>const shared=1;</script>';
  const assets = new Map([
    [continuation, 'export default function({r,regionState}){const view=r;return ()=>view+regionState+shared;}'],
    [template, 'export default $c=>{const{each}=$c;return (()=>each+$c.nav)()}'],
  ]);
  const read = [];
  const check = (imports = true) => inspect(html(imports), path => { read.push(path); return assets.get(path); });
  for (const imports of [true, false]) {
    read.length = 0;
    const result = check(imports);
    expect(result.errors).toEqual([]);
    expect(result.scripts).toBe(2);
    expect([...result.modules]).toEqual([[continuation, 'continuation'], [template, 'template']]);
    expect(read).toEqual([template, continuation]);
  }
  // A module does not see the boot's own scope, nor another module's.
  assets.set(template, 'export default $c=>{const{each}=$c;return (()=>each+local)()}');
  expect(check().errors).toEqual([`${template}: local`]);
  assets.set(template, 'export default $c=>{const{each}=$c;return (()=>each+view)()}');
  expect(check().errors).toEqual([`${template}: view`]);
  assets.set(template, 'export default $c=>$c.nav');
  assets.set(continuation, 'export default function({r}){lost();return r}');
  expect(check().errors).toEqual([`${continuation}: lost`]);
  assets.delete(template);
  expect(check().errors).toContain(`${template}: missing region file`);
  expect(inspect('<script type="importmap">{"integrity":</script>').errors[0]).toStartWith('import map: ');
});

test('indirect region calls and mutated write tables still need their helpers', () => {
  const cases = [
    ['function region(a,b,c,d,e,members){return members?scopeCovered():null}const call=region;call(1,2,3,4,5,()=>[]);', 'scopeCovered'],
    ['const writes=[-1];writes[0]=0;if(writes[0]>=0)ended.add(0);', 'ended'],
  ];
  for (const [source, missing] of cases)
    expect(inspect(`<script>${source}</script>`).errors).toEqual([missing]);
});

async function cargo(target, args, env) {
  const process = Bun.spawn(['cargo', 'test', '-q', '-p', 'exact-static-web', '--test', target, ...args], {
    env: { ...Bun.env, CARGO_INCREMENTAL: '0', ...env },
    stdout: 'inherit', stderr: 'inherit',
  });
  const code = await process.exited;
  if (code) throw Error(`${target} publication command exited ${code}`);
}

test('a duplicate declaration fails within a script and across classic scripts', () => {
  for (const html of [
    '<script>(()=>{const duplicate=1; const duplicate=2;})();</script>',
    '<script>let duplicate=1;</script><script>const duplicate=2;</script>',
  ]) expect(inspect(html).errors).toEqual(['duplicate declaration duplicate']);
  expect(inspect('<script type="module">const own=1;</script><script type="module">const own=2;</script>').errors).toEqual([]);
});

const matrices = {
  turn: async dir => {
    await cargo('turn', ['turn_fixture_publications'], {EXACT_TURN_OUTPUT: dir});
    await cargo('turn-correctness', [], {EXACT_TURN_CASES: dir});
  },
  mode: dir => cargo('mode_pins', ['--', '--include-ignored'], {
    EXACT_MODE_PINS_OUT: dir, EXACT_STATIC_PINS_OUT: dir,
  }),
  control: async dir => {
    for (const target of ['native_controls', 'control_slice'])
      await cargo(target, [], {EXACT_NATIVE_CONTROLS: dir});
  },
  viewport: dir => cargo('viewport', ['viewport_publication'], {EXACT_VIEWPORT_OUTPUT: dir}),
  route: async dir => {
    const { runner } = await import('../routed-turn-differential/run.mjs');
    const { contract, fixtures } = await import('../routed-turn-differential/generate.mjs');
    await runner(dir, (await fixtures()).map(f => ({...f, source: contract(f, 'https://turns.example')})));
  },
  app: dir => cargo('scope_publications', ['app_publications', '--', '--ignored'], {EXACT_SCRIPT_SCOPE_APPS: dir}),
  witness: dir => cargo('scope_publications', ['helper_publications', '--', '--ignored'], {EXACT_SCRIPT_SCOPE_APPS: dir}),
};

async function readPublication(directory) {
  const paths = (await readdir(directory, {recursive: true})).sort()
    .filter(path => path.endsWith('.html') || /(^|\/)regions\/[^/]+\.js$/.test(path));
  return new Map(await Promise.all(paths.map(async path => [path, await readFile(join(directory, path))])));
}

// Reads a module a document's import map names; `assets` maps each URL to the file read.
function regionReader(files, document) {
  const assets = new Map();
  const read = path => {
    const name = path.replace(/^\//, '');
    // The turn cases keep a stand-alone copy beside the complete site.
    const candidates = [join(document.slice(0, -'.html'.length), name)];
    for (let dir = dirname(document);; dir = dirname(dir)) {
      candidates.push(join(dir, name));
      if (dir === '.') break;
    }
    const asset = candidates.find(candidate => files.has(candidate));
    if (asset) {
      assets.set(path, asset);
      return files.get(asset).toString();
    }
  };
  read.assets = assets;
  return read;
}

function diagnostics(document, html) {
  return inspect(html).errors.map(error => document + ': ' + error);
}

function scan(files, label, failures) {
  const loaded = new Map();
  let documents = 0, scripts = 0;
  for (const [path, bytes] of files) {
    if (!path.endsWith('.html')) continue;
    documents++;
    const read = regionReader(files, path);
    const result = inspect(bytes.toString(), read);
    for (const [url, kind] of result.modules) if (read.assets.has(url)) loaded.set(read.assets.get(url), kind);
    scripts += result.scripts;
    for (const error of result.errors) failures.push(label + '/' + path + ': ' + error);
  }
  for (const path of files.keys())
    if (path.endsWith('.js') && !loaded.has(path)) failures.push(label + '/' + path + ': region file not examined');
  if (!documents || !scripts) failures.push(label + ': no publication scripts examined');
  const continuations = [...loaded.values()].filter(kind => kind === 'continuation').length;
  return { documents, scripts, templates: loaded.size - continuations, continuations };
}

function onlyHelperAdded(before, after, missing) {
  const helpers = {
    '$num': ['const $num=', [168, 183]],
    '$fixed': ['const $fixed=', [48]],
    routeHref: ['function routeHref(', [routeHref.length]],
    finite: ['function finite(', [160]],
  };
  const growth = after.length - before.length;
  return missing.some(name => {
    const helper = helpers[name];
    if (!helper) return false;
    const [anchor, widths] = helper;
    if (!widths.includes(growth)) return false;
    const at = after.indexOf(anchor);
    return at !== -1 && after.indexOf(anchor, at + anchor.length) === -1 &&
      (name !== 'routeHref' || after.subarray(at, at + growth).equals(routeHref)) &&
      after.subarray(0, at).equals(before.subarray(0, at)) &&
      after.subarray(at + growth).equals(before.subarray(at));
  });
}

test('byte comparison refuses an extra byte beside a required helper', () => {
  const before = Buffer.from('<script>routeHref("/")</script>');
  const after = suffix => Buffer.from('<script>' + routeHref + suffix + 'routeHref("/")</script>');
  const missing = inspect(before.toString()).errors;
  expect(onlyHelperAdded(before, after(''), missing)).toBe(true);
  expect(onlyHelperAdded(before, after(' '), missing)).toBe(false);
  expect(onlyHelperAdded(before, after(''), [])).toBe(false);
});

async function compareBaseline(root, baseline, failures) {
  const { measureBytes } = await import('../bar-driver.mjs');
  const changes = [];
  let identicalDocuments = 0, identicalRegionFiles = 0;
  for (const label of Object.keys(matrices)) {
    const before = await readPublication(join(baseline, label));
    const after = await readPublication(join(root, label));
    const scopeFailures = [];
    const counts = scan(before, label, scopeFailures);
    console.log('SCRIPT_SCOPE_BASELINE', label, JSON.stringify(counts), JSON.stringify(scopeFailures));
    for (const path of new Set([...before.keys(), ...after.keys()])) {
      const name = label + '/' + path, old = before.get(path), current = after.get(path);
      if (!old || !current) {
        failures.push(name + ': publication file set changed');
        continue;
      }
      if (path.endsWith('.js')) {
        if (old.equals(current)) identicalRegionFiles++;
        else failures.push(name + ': hashed region file changed in place');
        continue;
      }
      if (old.equals(current)) {
        identicalDocuments++;
        continue;
      }
      const missing = inspect(old.toString()).errors;
      if (current.length >= old.length && !onlyHelperAdded(old, current, missing))
        failures.push(name + ': byte difference beyond the required helper');
      changes.push({document: name, before: measureBytes(before, [path]), after: measureBytes(after, [path])});
    }
  }
  console.log('SCRIPT_SCOPE_BYTES', JSON.stringify({identicalDocuments, identicalRegionFiles, changes}));
}

// A read the closing pass left unbound, seeded in a real published template: a live
// session name read without its context argument.
function seededTemplate(files) {
  for (const [path, bytes] of files) {
    const text = bytes.toString(), read = text.match(/\$c\.([A-Za-z_$][\w$]*)/);
    if (path.endsWith('.js') && text.startsWith('export default $c=>') && read)
      return {path, name: read[1], bytes: Buffer.from(text.replace(read[0], read[1]))};
  }
}

function seedRefusals(publications, reports, failures) {
  const label = Object.keys(reports).find(label => reports[label].templates && reports[label].continuations);
  const seed = label && seededTemplate(publications[label]);
  if (!seed) return failures.push('no publication examined a region template and continuation');
  const before = [], after = [];
  scan(publications[label], label, before);
  scan(new Map(publications[label]).set(seed.path, seed.bytes), label, after);
  const added = after.filter(failure => !before.includes(failure));
  const expected = `: /${seed.path.slice(seed.path.indexOf('regions/'))}: ${seed.name}`;
  console.log('SCRIPT_SCOPE_SEED', label, seed.path, seed.name, JSON.stringify(added));
  if (!added.length || !added.every(failure => failure.endsWith(expected)))
    failures.push(`${label}: the seeded unbound read ${seed.name} in ${seed.path} was not named alone`);
}

test('publication matrices resolve every emitted identifier', async () => {
  const root = Bun.env.EXACT_SCRIPT_SCOPE_OUT ? resolve(Bun.env.EXACT_SCRIPT_SCOPE_OUT)
    : await mkdtemp(join(tmpdir(), 'exact-script-scope-'));
  const reports = {}, publications = {}, failures = [];
  try {
    for (const [label, publish] of Object.entries(matrices)) {
      const dir = join(root, label);
      await mkdir(dir, {recursive: true});
      try { await publish(dir); }
      catch (error) { failures.push(`${label}: ${error.message}`); }
      publications[label] = await readPublication(dir);
      reports[label] = scan(publications[label], label, failures);
    }
    seedRefusals(publications, reports, failures);
    if (Bun.env.EXACT_SCRIPT_SCOPE_BASELINE)
      await compareBaseline(root, resolve(Bun.env.EXACT_SCRIPT_SCOPE_BASELINE), failures);
    console.log('SCRIPT_SCOPE', JSON.stringify(reports));
    if (failures.length) console.error(failures.join('\n'));
    expect(failures).toEqual([]);
  } finally {
    if (!Bun.env.EXACT_SCRIPT_SCOPE_OUT) await rm(root, {recursive: true, force: true});
  }
}, 600000);

test('covered request direct entries agree with live navigation', async () => {
  const root = Bun.env.EXACT_SCRIPT_SCOPE_OUT
    ? join(resolve(Bun.env.EXACT_SCRIPT_SCOPE_OUT), 'cold-router')
    : await mkdtemp(join(tmpdir(), 'exact-cold-router-'));
  let browser;
  try {
    await cargo('turn-correctness', ['covered_request_direct_entries_publish', '--', '--ignored', '--exact'],
      {EXACT_TURN_CASES: root});
    const { suiteBrowser } = await import('../../../tools/browser/launch.mjs');
    const { documentFor } = await import('../routes-publication.mjs');
    browser = await suiteBrowser(engine);
    const failures = [];
    for (const mode of ['release', 'dev']) {
      const site = join(root, 'member-request-direct-' + mode);
      const routes = await Bun.file(join(site, 'routes.json')).json();
      let seededAway;
      const server = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch(request) {
        const path = new URL(request.url).pathname;
        const asset = Bun.file(join(site, path));
        if (path !== '/' && await asset.exists()) return new Response(asset);
        const row = documentFor(routes, path);
        const body = path === '/away' && seededAway !== undefined
          ? seededAway : Bun.file(join(site, row.document));
        return new Response(body, {
          status: row.status ?? 200, headers: {'content-type': 'text/html; charset=utf-8'},
        });
      }});
      try {
        expect(await Bun.file(join(site, '404.html')).exists()).toBe(true);
        const entries = [...new Set([
          '/missing',
          ...routes.filter(row => !row.redirect && !row.notfound).map(row => row.url ?? row.pattern),
        ])].sort();
        expect(entries).toEqual(['/', '/away', '/detail', '/home', '/missing']);
        const frame = (page, html) => page.evaluate(async html => {
          if (html === undefined)
            await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          const doc = html === undefined ? document : new DOMParser().parseFromString(html, 'text/html');
          return [...doc.querySelectorAll('[data-testid]')]
            .filter(node => !node.closest('[hidden],[inert]'))
            .map(node => [node.dataset.testid, node.value ?? node.textContent.trim()]);
        }, html);
        for (const path of entries) {
          const page = await browser.newPage();
          page.setDefaultTimeout(3000);
          const errors = [];
          page.on('pageerror', error => errors.push(error));
          const checkErrors = () => {
            if (errors.length) throw errors[0];
          };
          const open = address => page.goto(new URL(address, server.url).href);
          const directFrame = async () => {
            await open(path);
            const direct = await frame(page);
            checkErrors();
            return direct;
          };
          try {
            const direct = await directFrame();
            const baked = await (await page.request.get(new URL(path, server.url).href)).text();
            const split = mode === 'release' && ['/', '/home', '/detail'].includes(path);
            expect(await frame(page, baked)).toEqual(split ? direct : expect.arrayContaining(direct));
            expect(direct).toContainEqual(['route', path === '/' ? 'start' : path === '/missing' ? 'notfound' : path.slice(1)]);
            await open(path === '/away' ? '/' : path === '/detail' ? '/home' : '/away');
            const from = path === '/away' ? 'away' : path === '/detail' ? 'detail' : 'home';
            const link = page.getByTestId(from);
            if (path === '/' || path === '/missing')
              await link.evaluate((node, href) => node.setAttribute('href', href), path);
            const document = await page.evaluateHandle(() => window.document);
            await link.click();
            await page.waitForURL(new URL(path, server.url).href);
            const live = await frame(page);
            checkErrors();
            expect(await document.evaluate(before => before === window.document)).toBe(true);
            expect(direct).toEqual(live);
            if (path === '/away') {
              for (const directLoad of [false, true]) {
                if (directLoad) await open(path);
                await page.getByTestId('draft').fill('a draft');
                expect(await page.getByTestId('edited').textContent()).toBe('a draft');
                checkErrors();
              }
              if (mode === 'release') {
                const doc = documentFor(routes, path).document;
                const parts = (await Bun.file(join(site, doc)).text()).split('each(nav[1],');
                expect(parts).toHaveLength(2);
                seededAway = parts.join('each((void 0)[1],');
                try {
                  await expect(directFrame()).rejects.toThrow(/Cannot read properties of undefined \(reading '1'\)|can't access property ["']?1["']?.*undefined|undefined is not an object \(evaluating '\(void 0\)\[1\]'\)/);
                  expect(errors[0].stack).toMatch(/\bat view\b|^view@/m);
                } finally {
                  seededAway = undefined;
                }
              }
            }
          } catch (error) { failures.push(`${mode} ${path}: ${error.message}`); }
          finally { await page.close(); }
        }
      } finally {
        server.stop(true);
      }
    }
    expect(failures).toEqual([]);
  } finally {
    await browser?.close();
    if (!Bun.env.EXACT_SCRIPT_SCOPE_OUT) await rm(root, {recursive: true, force: true});
  }
}, 180000);

test(`both helpers activate their published documents in ${engine}`, async () => {
  const root = await mkdtemp(join(tmpdir(), 'exact-helper-witnesses-'));
  let browser;
  const failures = [];
  try {
    await mkdir(join(root, 'app'));
    await cargo('native_controls', ['range_activation_changes_its_bounds', '--', '--exact'],
      {EXACT_NATIVE_CONTROLS: root});
    await matrices.app(join(root, 'app'));
    const { suiteBrowser } = await import('../../../tools/browser/launch.mjs');
    const { documentFor } = await import('../routes-publication.mjs');
    browser = await suiteBrowser(engine);
    for (const mode of ['release', 'development']) {
      const site = join(root, 'app', 'fixture', mode);
      const routes = await Bun.file(join(site, 'routes.json')).json();
      const slider = `range-changing-bounds-${mode}.html`;
      const document = url => url === '/slider' ? slider : documentFor(routes, url).document;
      const server = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch(request) {
        const url = new URL(request.url), address = url.pathname + url.search;
        const asset = Bun.file(join(site, url.pathname));
        if (url.pathname !== '/' && await asset.exists()) return new Response(asset);
        const row = documentFor(routes, address);
        const file = url.pathname === '/slider' ? join(root, slider) : join(site, row.document);
        return new Response(Bun.file(file), {
          status: url.pathname === '/slider' ? 200 : row.status ?? 200,
          headers: {'content-type': 'text/html; charset=utf-8'},
        });
      }});
      try {
        for (const url of ['/slider', '/products?category=unlisted', '/products/unlisted', '/products/unlisted?category=storage', '/products/unlisted?category=%23purpose', '/form', '/live']) {
          const page = await browser.newPage();
          page.setDefaultTimeout(5000);
          const name = `${mode} ${url} (${document(url)})`;
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          try {
            await page.goto(new URL(url, server.url).href);
            if (url === '/slider') {
              const slider = page.getByRole('slider');
              expect(await slider.getAttribute('min')).toBe('0');
              await slider.press('ArrowRight');
              expect(await slider.getAttribute('min')).toBe('9');
            } else if (url === '/form') {
              const address = page.getByTestId('reply-address');
              await address.fill('reader@example.test');
              await page.getByTestId('form-submit').click();
              expect(await page.getByTestId('form-success').textContent()).toBe('Address accepted for this local check.');
              expect(await page.getByTestId('shop-page').count()).toBe(0);
              await page.getByTestId('nav-products').click();
              await page.getByRole('heading', {name: 'Objects for an invented room'}).waitFor();
            } else if (url === '/live') {
              const state = page.getByTestId('live-mark-state');
              expect(await state.textContent()).toBe('Unmarked');
              await page.getByTestId('live-mark').click();
              expect(await state.textContent()).toBe('Marked');
              expect(await page.getByTestId('shop-page').count()).toBe(0);
            } else if (url.startsWith('/products/unlisted')) {
              expect(await page.getByTestId('product-missing').textContent()).toBe('That object is not in this shop.');
              const category = new URL(url, server.url).searchParams.get('category');
              expect(await page.getByTestId('product-return').getAttribute('href'))
                .toBe(category === null ? '/products' : '/products?category=' + category);
            } else {
              expect(await page.getByRole('heading', {name: 'Objects for an invented room'}).count()).toBe(1);
              expect(await page.getByTestId('product-list').getByRole('link').count()).toBe(0);
            }
            await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
            expect(errors).toEqual([]);

            const file = url === '/slider' ? join(root, slider) : join(site, document(url));
            const html = await readFile(file, 'utf8');
            expect(diagnostics(name, html)).toEqual([]);
            if (url === '/slider' || mode === 'release' && url.startsWith('/products')) {
              const [helper, anchor] = url === '/slider'
                ? ['$num', 'const $num='] : ['routeHref', 'function routeHref('];
              const pieces = html.split(anchor);
              expect(pieces).toHaveLength(2);
              const seeded = pieces.join(anchor.replace(helper, 'omittedHelper'));
              const refused = diagnostics(name, seeded);
              expect(refused).toContain(`${name}: ${helper}`);
              console.log('SCRIPT_SCOPE_SEED', refused.join('\n'));
            }
          } catch (error) {
            failures.push(`${name}: ${errors.join(', ')} ${error.message}`);
          } finally { await page.close(); }
        }
      } finally { server.stop(true); }
    }
    expect(failures).toEqual([]);
  } finally {
    await browser?.close();
    await rm(root, {recursive: true, force: true});
  }
}, 180000);

test(`derived links, scalar text and pattern keys settle in ${engine} in both publications`, async () => {
  const root = await mkdtemp(join(tmpdir(), 'exact-scope-helpers-'));
  const failures = [];
  let browser;
  try {
    await matrices.witness(root);
    const { suiteBrowser } = await import('../../../tools/browser/launch.mjs');
    const { documentFor } = await import('../routes-publication.mjs');
    browser = await suiteBrowser(engine);
    const cases = [
      { name: 'literal-href', helper: 'routeHref', anchor: 'function routeHref(' },
      { name: 'scalar-fixed', helper: '$fixed', anchor: 'const $fixed=' },
      { name: 'route-guards' },
      { name: 'stateless-key', helper: 'finite', anchor: 'function finite(', pathname: '/items/example' },
    ];
    for (const mode of ['release', 'development']) for (const fixture of cases) {
      const site = join(root, fixture.name, mode);
      const table = await Bun.file(join(site, 'routes.json')).json();
      const pathname = fixture.pathname ?? '/';
      const source = await Bun.file(join(site, documentFor(table, pathname).document)).text();
      let seed;
      const server = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch(request) {
        const url = new URL(request.url);
        if (url.pathname === pathname && seed) return new Response(seed, {headers: {'content-type': 'text/html'}});
        const asset = Bun.file(join(site, url.pathname));
        if (url.pathname.startsWith('/regions/') && await asset.exists()) return new Response(asset);
        const row = documentFor(table, url.pathname + url.search);
        return new Response(Bun.file(join(site, row.document)), {headers: {'content-type': 'text/html'}});
      }});
      const name = mode + '/' + fixture.name, errors = [];
      const page = await browser.newPage();
      page.setDefaultTimeout(4000);
      page.on('pageerror', error => errors.push(error.message));
      try {
        await page.goto(new URL(pathname, server.url).href);
        if (fixture.name === 'literal-href') {
          const link = page.getByTestId('derived-link');
          expect(await link.getAttribute('href')).toBe('/about');
          await link.click();
          await page.getByTestId('route-name').filter({hasText: 'about'}).waitFor();
        } else if (fixture.name === 'stateless-key') {
          expect(await page.getByTestId('pattern-row').count()).toBe(1);
          await page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve)));
        } else {
          expect(await page.getByTestId('amount').textContent()).toBe('0.0');
          expect(await page.getByTestId('and-dead').count()).toBe(0);
          expect(await page.getByTestId('authored-marker').textContent()).toBe('function routeHref(');
          await page.getByTestId('add').click();
          expect(await page.getByTestId('amount').textContent()).toBe('1.0');
          if (fixture.name === 'route-guards') {
            await page.getByTestId('and-live').waitFor();
          } else {
            await page.getByTestId('about').click();
            await page.getByTestId('route-name').filter({hasText: 'About'}).waitFor();
          }
        }
        expect(errors).toEqual([]);
        if (fixture.helper) {
          const pieces = source.split(fixture.anchor);
          expect(pieces).toHaveLength(2);
          seed = pieces.join(fixture.anchor.replace(fixture.helper, 'omittedHelper'));
          const refusal = diagnostics(name, seed);
          expect(refusal).toContain(name + ': ' + fixture.helper);
          await page.goto(new URL(pathname, server.url).href);
          if (fixture.helper === '$fixed') {
            await page.getByTestId('add').click();
            expect(await page.getByTestId('amount').textContent()).toBe('0.0');
          } else {
            await page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve)));
            expect(errors.some(error => error.includes(fixture.helper))).toBe(true);
          }
          console.log('SCRIPT_SCOPE_SEED', refusal.join('\n'));
        }
      } catch (error) {
        failures.push(name + ': ' + errors.join(', ') + ' ' + error.message);
      } finally {
        await page.close();
        server.stop(true);
      }
    }
    expect(failures).toEqual([]);
  } finally {
    await browser?.close();
    await rm(root, {recursive: true, force: true});
  }
}, 180000);

async function pruningWitness(target, pathname, drive) {
  const root = await mkdtemp(join(tmpdir(), 'exact-pruning-witness-'));
  let browser;
  try {
    await cargo('scope_publications', [target, '--', '--ignored'], {EXACT_SCRIPT_SCOPE_APPS: root});
    const { suiteBrowser } = await import('../../../tools/browser/launch.mjs');
    const { documentFor } = await import('../routes-publication.mjs');
    browser = await suiteBrowser(engine);
    for (const mode of ['release', 'development']) {
      const site = join(root, mode);
      const table = await Bun.file(join(site, 'routes.json')).json();
      const server = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch(request) {
        const url = new URL(request.url);
        if (url.pathname.startsWith('/regions/')) return new Response(Bun.file(join(site, url.pathname)));
        const row = documentFor(table, url.pathname + url.search);
        return new Response(Bun.file(join(site, row.document)), {headers: {'content-type': 'text/html'}});
      }});
      const page = await browser.newPage();
      page.setDefaultTimeout(4000);
      const errors = [];
      page.on('pageerror', error => errors.push(error.message.trim()));
      try {
        await page.goto(new URL(pathname, server.url).href);
        expect(errors, mode).toEqual([]);
        const expectedErrors = await drive(page, mode);
        expect(errors, mode).toEqual(expectedErrors ?? []);
      } finally {
        await page.close();
        server.stop(true);
      }
    }
  } finally {
    await browser?.close();
    await rm(root, {recursive: true, force: true});
  }
}

async function seedPublishedDocument(page, path, anchor, replacement) {
  const url = new URL(path, page.url()).href;
  await page.route(url, async route => {
    const response = await route.fetch();
    const parts = (await response.text()).split(anchor);
    expect(parts).toHaveLength(2);
    await route.fulfill({response, body: parts.join(replacement)});
  });
  await page.goto(url);
}

test('cold slot handoff preserves the committed count on first navigation', async () => {
  await pruningWitness('slot_handoff_publication', '/', async (page, mode) => {
    expect(await page.getByTestId('one').count(), mode).toBe(0);
    await page.getByTestId('add').click();
    expect(await page.getByTestId('one').textContent(), mode).toBe('One');
    let refusal;
    if (mode === 'release') {
      const refuse = route => route.fulfill({status: 503});
      await page.route('**/regions/*.js', refuse);
      refusal = await page.evaluate(async () => {
        try { await navigation.navigate('/shop').finished; }
        catch (error) { return error.message; }
      });
      // A refused chunk fails its module load, and the refusal names the chunk's address.
      expect(refusal).toMatch(/\/regions\/[\w-]+\.js/);
      await page.unroute('**/regions/*.js', refuse);
      expect(new URL(page.url()).pathname).toBe('/');
      expect(await page.getByTestId('one').textContent()).toBe('One');
      let received, release;
      const requested = new Promise(resolve => { received = resolve; });
      const held = new Promise(resolve => { release = resolve; });
      const hold = async route => {
        received();
        await held;
        await route.abort().catch(() => {});
      };
      await page.route('**/regions/*.js', hold);
      try {
        await page.evaluate(() => {
          self.interrupted = navigation.navigate('/shop').finished.then(
            () => 'committed', error => error.name);
        });
        await requested;
        await page.evaluate(async () => { await navigation.navigate('#stay').finished; });
        expect(await page.evaluate(() => self.interrupted)).toBe('AbortError');
        expect(new URL(page.url()).pathname).toBe('/');
        expect(await page.getByTestId('one').textContent()).toBe('One');
      } finally {
        release();
        await page.unroute('**/regions/*.js', hold);
      }
    } else {
      await page.evaluate(async () => { await navigation.navigate('#stay').finished; });
    }
    expect(new URL(page.url()).hash, mode).toBe('#stay');
    await page.getByTestId('shop').click();
    expect(await page.getByTestId('shop-count').textContent(), mode).toBe('Shop 7');
    expect(await page.getByTestId('one').count(), mode).toBe(1);
    if (mode === 'release') {
      await seedPublishedDocument(page, '/',
        'Object.defineProperty(regionState.slots,1,{get:()=>s0});',
        'Object.defineProperty(regionState.slots,1,{get:()=>0});');
      await page.getByTestId('add').click();
      expect(await page.getByTestId('one').textContent()).toBe('One');
      await page.getByTestId('shop').click();
      expect(await page.getByTestId('shop-count').textContent()).toBe('Shop 7');
      expect(await page.getByTestId('one').count()).toBe(0);
      return [refusal, engine === 'firefox' ? 'The operation was aborted.' : 'Navigation was aborted'];
    }
  });
}, 120000);

test('a component-owned route guard settles in its owner frame', async () => {
  await pruningWitness('scoped_guard_publication', '/live', async (page, mode) => {
    expect(await page.getByTestId('shown').textContent(), mode).toBe('Visible');
    expect(await page.getByTestId('hidden').count(), mode).toBe(0);
    await page.getByTestId('mark').click();
    expect(await page.getByTestId('marked').textContent(), mode).toBe('Marked');
  });
}, 120000);

test('the cold form encodes a segment after the shop href is pruned', async () => {
  await pruningWitness('route_encoder_publication', '/', async (page, mode) => {
    expect(await page.getByTestId('encoded').textContent(), mode).toBe('x');
    await page.getByTestId('email').fill("a b!");
    expect(await page.getByTestId('encoded').textContent(), mode).toBe('xa%20b%21');
    await page.getByTestId('visit-shop').click();
    expect(await page.getByTestId('shop-link').getAttribute('href'), mode).toBe('/shop');
    if (mode === 'release') {
      await seedPublishedDocument(page, '/', 'const urlEncode=', 'const omittedEncoder=');
      await page.getByTestId('email').fill('b');
      expect(await page.getByTestId('encoded').textContent()).toBe('x');
      return ['urlEncode is not defined'];
    }
  });
}, 120000);

test('a press publishes the fragment written to a link slot', async () => {
  await pruningWitness('action_fragment_publication', '/', async (page, mode) => {
    const href = () => page.getByTestId('destination').getAttribute('href');
    expect(await href(), mode).toBe('/docs');
    await page.getByTestId('set-purpose').click();
    expect(await href(), mode).toBe('/docs#purpose');
    await page.getByTestId('refuse').click();
    expect(await href(), mode).toBe('/docs#purpose');
    if (mode === 'release') {
      await seedPublishedDocument(page, '/', "i=r.indexOf('#')", "i=-1");
      await page.getByTestId('set-purpose').click();
      expect(await href()).toBe('/docs');
    }
  });
}, 120000);

test('an array length is outside the write-index guard', () => {
  const source = "const writes=[-1];function applyWrite(i){if(writes[i]>=0)ended.add(i);}applyWrite(0);";
  expect(inspect(`<script>${source}</script>`).errors).toEqual([]);
  for (const [from, to] of [['writes[i]', "writes['length']"], ['applyWrite(0)', "applyWrite('length')"]]) {
    const seed = source.replace(from, to);
    expect(() => new Function(seed)()).toThrow(/ended/);
    expect(inspect(`<script>${seed}</script>`).errors).toEqual(['ended']);
  }
});

test('only numeric entries in the emitted edit queue can prove a write guard', () => {
  const source = "let edits=[];const writes=[-1];function write(i,v){edits.push([i,v]);}" +
    "function applyWrite(i,v){if(writes[i]>=0)ended.add(i);}write(0,0);for(const[i,v]of edits)applyWrite(i,v);";
  expect(inspect(`<script>${source}</script>`).errors).toEqual([]);
  for (const [from, to] of [
    ['edits=[]', "edits=[['length',0]]"],
    ['write(0,0)', "edits.push(['length',0])"],
    ['edits.push([i,v])', "i='length';edits.push([i,v])"],
  ]) {
    const seed = source.replace(from, to);
    expect(() => new Function(seed)()).toThrow(/ended/);
    expect(inspect(`<script>${seed}</script>`).errors).toEqual(['ended']);
  }
});

test('a reassigned members parameter needs its helper', () => {
  const source = 'function region(a,b,c,d,e,members){return members?scopeCovered():null}region(1,2,3,4,5);';
  const seed = source.replace('return members?', 'members=true;return members?');
  expect(inspect(`<script>${source}</script>`).errors).toEqual([]);
  expect(() => new Function(seed)()).toThrow(/scopeCovered/);
  expect(inspect(`<script>${seed}</script>`).errors).toEqual(['scopeCovered']);
});
