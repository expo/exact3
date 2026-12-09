import { test, expect, mock, spyOn } from 'bun:test';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync, statSync } from "node:fs";

import { tmpdir } from 'node:os';

import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { bakedRustSource, buildModule, moduleGrants, webCompiler } from './module.mjs';
import { captureSavedBake, privatePlanInput } from './saved-bake.mjs';
import { takeLock } from '../web/build-lock.mjs';
import { buildTreeFile, listBuildFiles, listPublicFiles, serveBuildTree } from '../web/serve.mjs';


import { suiteBrowser } from '../../tools/browser/launch.mjs';

import { pinned } from '../../tools/browser/test-workspace.mjs';
import { encodePng } from '../../tools/browser/png.mjs';
import { tool } from '../../tools/browser/paths.mjs';

let contractTool;
/** The `contract` compiler this row declared, or the one Cargo reports building. */
const contractCli = () => (contractTool ??= tool(resolve(import.meta.dir, '../..'), 'contract'));

test('a media-only page applies its audio policy while activation waits and preserves a claim when the agent loads', async () => {
  if (webCompiler().cmd === 'cargo') throw new Error('build the compiler first: cargo build -p exact-web-js');
  const root = resolve(import.meta.dir, '../..'), dir = mkdtempSync(resolve(root, 'target/audio-session-'));
  const dist = resolve(dir, 'dist');
  let browser, server;
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Media', app: { id: 'test.media', name: 'Media' }, audio_session: 'ambient', host: { web: {} } }));
    writeFileSync(resolve(dir, 'app.contract'), 'routes nav\n  home "/" render=build activate=interaction\n\ncomponent App\n  view\n    column\n      audio controls=true\n');
    const built = spawnSync(process.execPath, ['host/web-js/build.mjs', 'media', '--out', dist, '--render', 'js'], {
      cwd: root, env: { ...process.env, EXACT_APP_DIR: dir }, encoding: 'utf8',
    });
    expect(built.status, built.stdout + built.stderr).toBe(0);
    server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      return new Response(Bun.file(resolve(dist, path === '/' ? 'index.html' : path.slice(1))));
    } });
    browser = await suiteBrowser();
    const p = await browser.newPage(), errors = [], scripts = [];
    p.on('pageerror', e => errors.push(e.message));
    p.on('request', r => { if (r.url().endsWith('.js')) scripts.push(new URL(r.url()).pathname); });
    await p.addInitScript(() => {
      let type = 'auto';
      window.sessionWrites = [];
      Object.defineProperty(navigator, 'audioSession', { value: { get type() { return type; }, set type(value) { sessionWrites.push(value); type = value; } } });
      window.contexts = 0;
      window.AudioContext = class { constructor() { contexts++; throw new Error('unexpected sound output'); } };
    });
    await p.goto(server.url.href);
    await p.locator('audio').click();
    expect(await p.evaluate(() => ({ type: navigator.audioSession.type, ready: !!globalThis.exact?.ready, contexts }))).toEqual({ type: 'ambient', ready: false, contexts: 0 });
    expect(scripts).toEqual(['/audio-session.js']);
    await p.goto(new URL('shell.html', server.url).href);
    await p.waitForFunction(() => globalThis.exact?.ready);
    const agent = readdirSync(dist).find(name => /^agent-.*\.js$/.test(name));
    expect(agent).toBeDefined();
    expect(await p.evaluate(async agent => {
      navigator.audioSession.type = 'play-and-record';
      await import('./' + agent);
      return { type: navigator.audioSession.type, writes: sessionWrites, contexts };
    }, agent)).toEqual({ type: 'play-and-record', writes: ['ambient', 'play-and-record'], contexts: 0 });
    expect(errors).toEqual([]);
  } finally { await browser?.close(); server?.stop(true); rmSync(dir, { recursive: true, force: true }); }
}, 60000);

test.each([[false, false], [true, false], [true, true]])('a list first opened offline uses prepared chunks without evaluating them at boot (production: %s, interaction: %s)', async (production, interaction) => {
  if (webCompiler().cmd === 'cargo') throw new Error('build the compiler first: cargo build -p exact-web-js');
  const root = resolve(import.meta.dir, '../..'), dir = mkdtempSync(resolve(root, 'target/offline-list-')), dist = resolve(dir, 'dist');
  let browser, server;
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Offline List', app: { id: 'test.offline-list', name: 'Offline List' }, host: { web: {} } }));
    writeFileSync(resolve(dir, 'app.contract'), (interaction ? 'routes nav\n  home "/" render=build activate=interaction\n\n' : '') + `component OfflineList
  state wakes = 0
  state shown = false
  state items = [${Array.from({ length: 100 }, (_, i) => i).join(', ')}]
  action boot
    wakes = wakes + 1
  action reveal
    shown = true
  view
    column
      button \`Wake \${wakes}\` press=boot testId="boot"
      button "Show list" press=reveal testId="reveal"
      if shown
        list virtualized=true estimated-item-height=40 height=120 width=320 testId="rows"
          for item in items key=item
            text \`Row \${item}\` height=40 testId=\`row-\${item}\`\n`);
    const built = spawnSync(process.execPath, ['host/web-js/build.mjs', 'offline-list', '--out', dist, '--render', interaction ? 'js' : 'none',
      ...(production ? ['--production'] : [])], { cwd: root, env: { ...process.env, EXACT_APP_DIR: dir }, encoding: 'utf8' });
    expect(built.status, built.stdout + built.stderr).toBe(0);
    expect(built.stdout).toMatch(/own plan code by component \(shared bodies counted per use\)[\s\S]*OfflineList: \d+ B \(1 instance\)/);
    expect(built.stdout).toContain(`${dist}: app.js ${statSync(resolve(dist, 'app.js')).size} B, built`);
    const collection = readdirSync(dist).find(name => /^collection-glue-.*\.js$/.test(name));
    expect(collection).toBeDefined();
    // A probe in the deferred chunk distinguishes preparation from evaluation.
    writeFileSync(resolve(dist, collection), 'globalThis.collectionEvaluated = true;\n' + readFileSync(resolve(dist, collection), 'utf8'));
    server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      return new Response(Bun.file(resolve(dist, path === '/' ? 'index.html' : path.slice(1))), { headers: { 'cache-control': 'no-store' } });
    } });
    browser = await suiteBrowser();
    const page = await browser.newPage(), errors = [], failed = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
    page.on('requestfailed', request => failed.push(request.url()));
    await page.addInitScript(() => {
      globalThis.preparedModules = [];
      document.addEventListener('load', event => {
        if (event.target instanceof HTMLLinkElement && event.target.rel === 'modulepreload') preparedModules.push(event.target.href);
      }, true);
    });
    await page.goto(server.url.href);
    await page.getByTestId('reveal').waitFor();
    if (interaction) {
      await page.getByTestId('boot').dispatchEvent('click');
      await page.waitForFunction(() => document.querySelector('[data-testid=boot]')?.textContent === 'Wake 1');
    }
    await page.waitForFunction(() => [...document.querySelectorAll('link[rel=modulepreload]')].every(link => preparedModules.includes(link.href)));
    expect(await page.evaluate(() => globalThis.collectionEvaluated)).toBeUndefined();
    expect(await page.getByTestId('rows').count()).toBe(0);
    await page.context().setOffline(true);
    await page.getByTestId('reveal').dispatchEvent('click');
    await page.evaluate(() => exact.lists.pending());
    expect(errors).toEqual([]);
    expect(failed).toEqual([]);
    expect(await page.evaluate(() => globalThis.collectionEvaluated)).toBe(true);
    await page.getByTestId('rows').evaluate(el => { el.scrollTop = 3600; });
    await page.getByTestId('row-90').waitFor();
    expect(await page.getByTestId('row-0').count()).toBe(0);
  } finally {
    await browser?.close(); server?.stop(true); rmSync(dir, { recursive: true, force: true });
  }
}, 60000);

test.each([false, true])('named focus, blur, scheme, clipboard and haptic commands work (production: %s)', async production => {
  if (webCompiler().cmd === 'cargo') throw new Error('build the compiler first: cargo build -p exact-web-js');
  const root = resolve(import.meta.dir, '../..'), dir = mkdtempSync(resolve(root, 'target/linked-commands-'));
  const dist = resolve(dir, 'dist');
  let browser, server;
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Commands', app: { id: 'test.linked-commands', name: 'Commands' } }));
    writeFileSync(resolve(dir, 'app.contract'), `component Commands
  action apply
    focus("field")
    blur("other")
    setScheme("dark")
    copyText("copied")
    haptic("selection")
  action clear
    blur("field")
    setScheme("system")
  action windowFocus
    focus()
    blur()
    haptic("success")
  view
    column
      input id="field" aria-label="Field" testId="field"
      input id="other" aria-label="Other field"
      button "Apply" press=apply testId="apply"
      button "Clear" press=clear testId="clear"
      button "Window" press=windowFocus testId="window"
`);
    const built = spawnSync(process.execPath, ['host/web-js/build.mjs', 'commands', '--out', dist, '--render', 'none',
      ...(production ? ['--production'] : [])], { cwd: root, env: { ...process.env, EXACT_APP_DIR: dir }, encoding: 'utf8' });
    expect(built.status, built.stdout + built.stderr).toBe(0);
    server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      return new Response(Bun.file(resolve(dist, path === '/' ? 'index.html' : path.slice(1))));
    } });
    browser = await suiteBrowser();
    const page = await browser.newPage(), errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.addInitScript(() => {
      globalThis.calls = [];
      window.focus = () => calls.push('window');
      Object.defineProperty(navigator, 'clipboard', { value: { writeText: text => calls.push(text) } });
      Object.defineProperty(navigator, 'vibrate', { value: ms => calls.push(ms) });
    });
    // Production refuses agent mode even when the URL asks for it.
    await page.goto(server.url.href + '?agent');
    await page.getByTestId('apply').waitFor();
    await page.getByTestId('apply').dispatchEvent('click');
    expect(await page.evaluate(() => [document.activeElement.id, document.documentElement.style.colorScheme, calls]))
      .toEqual(['field', 'dark', production ? ['copied', 5] : [5]]);
    await page.getByTestId('clear').dispatchEvent('click');
    expect(await page.evaluate(() => [document.activeElement === document.body, document.documentElement.style.colorScheme]))
      .toEqual([true, '']);
    await page.getByTestId('field').focus();
    await page.getByTestId('window').dispatchEvent('click');
    expect(await page.evaluate(() => [document.activeElement === document.body, calls]))
      .toEqual([true, production ? ['copied', 5, 'window', 12] : [5, 12]]);
    if (!production) expect(await page.evaluate(() => exact.journal.some(line => line.endsWith(' focus window')))).toBe(true);
    await page.evaluate(() => { exact.held = { scheme: true }; });
    await page.getByTestId('apply').dispatchEvent('click');
    expect(await page.evaluate(() => [document.documentElement.style.colorScheme, exact.asked.scheme.value])).toEqual(['', 'dark']);
    await page.evaluate(() => exact.asked.scheme.apply());
    expect(await page.evaluate(() => document.documentElement.style.colorScheme)).toBe('dark');
    expect(errors).toEqual([]);
  } finally {
    await browser?.close(); server?.stop(true); rmSync(dir, { recursive: true, force: true });
  }
}, 60000);

test.each([
  ['empty', ''],
  ['network', 'net.fetch https://api.example'],
  ['storage', 'fs.read app:/data\nsqlite.open app:/data/notes.db'],
])('module metadata preserves grants: %s', async (_label, grants) => {
  const root = resolve(import.meta.dir, '../..');
  mkdirSync(resolve(root, 'target'), { recursive: true });
  const dir = mkdtempSync(resolve(root, 'target/module-grants-')), path = resolve(dir, 'app.module.wasm');
  writeFileSync(path, new Uint8Array());
  const memory = new WebAssembly.Memory({ initial: 1 }), out = 1024, bytes = [];
  const u32 = n => bytes.push(n & 255, n >>> 8 & 255, n >>> 16 & 255, n >>> 24 & 255);
  const string = s => { const b = new TextEncoder().encode(s); u32(b.length); bytes.push(...b); };
  u32(12); bytes.push(0); string('test.grants'); string(grants);
  new Uint8Array(memory.buffer, out, bytes.length).set(bytes);
  const output = mock(() => out);
  let abi = 12;
  const instantiate = spyOn(WebAssembly, 'instantiate').mockResolvedValue({ instance: { exports: {
    memory, exact_logic_abi: () => abi, exact_logic_create: () => 1, exact_logic_alloc: () => 0,
    exact_logic_call(_session, pointer, length) {
      const request = new DataView(memory.buffer, pointer, length);
      return length === 5 && request.getUint32(0, true) === 12 && request.getUint8(4) === 0 ? 0 : 1;
    },
    exact_logic_output: output, exact_logic_output_len: () => bytes.length,
  } } });
  try {
    const actual = await moduleGrants(path);
    expect(output).toHaveBeenCalledTimes(1);
    expect(actual).toBe(grants);
    abi = 9;
    await expect(moduleGrants(path)).rejects.toThrow('Rust module ABI 9 is not 12');
  } finally {
    instantiate.mockRestore();
    rmSync(dir, { recursive: true, force: true });
  }
});

test('production pages and lazy host modules ignore agent facts, storage and entropy parameters', async () => {
  if (webCompiler().cmd === 'cargo') throw new Error('build the compiler first: cargo build -p exact-web-js');
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
  mkdirSync(resolve(root, 'target'), { recursive: true });
  const dir = mkdtempSync(resolve(root, 'target/web-js-agent-'));
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Agent gate', id: 'test.agent-gate', app: { id: 'test.agent-gate', name: 'Agent gate' } }));
    writeFileSync(resolve(dir, 'app.contract'), `shape Time
  epochAtZero: number
  locale: string
component App
  resource time = exactTime() as shape Time
  view
    column
      input type="file" aria-label="Files"
      text time.epochAtZero.toString() testId="epoch"
      text time.locale testId="locale"
`);
    const build = (out, args = []) => {
      const result = spawnSync(process.execPath, ['host/web-js/build.mjs', 'agent-gate', '--out', out, '--render', 'none', ...args], {
        cwd: root, env: { ...process.env, EXACT_APP_DIR: dir }, encoding: 'utf8',
      });
      expect(result.status, result.stdout + result.stderr).toBe(0);
    };
    // A release over a bake's plan, and one with no bake (an app that names no native platform, LLP 1153 D3.6).
    const dev = resolve(dir, 'dev'), prod = resolve(dir, 'prod'), webOnly = resolve(dir, 'web-only');
    build(dev);
    build(prod, ['--production', '--plan', resolve(dev, 'app.plan')]);
    build(webOnly, ['--production']);
    const browser = await suiteBrowser();
    try {
      for (const dist of [dev, prod, webOnly]) {
        const server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
          const path = new URL(request.url).pathname;
          return new Response(Bun.file(resolve(dist, path === '/' ? 'index.html' : path.slice(1))));
        } });
        const page = await browser.newPage();
        try {
          await page.goto(server.url.href + '?agent&epoch=1&seed=3&locale=zz');
          await page.waitForFunction(() => globalThis.exact?.ready);
          const epoch = Number(await page.getByTestId('epoch').textContent());
          const locale = await page.getByTestId('locale').textContent();
          if (dist === dev) {
            expect([epoch, locale]).toEqual([1, 'zz']);
          } else {
            expect(epoch).toBeGreaterThan(1e12);
            expect(locale).toBe(await page.evaluate(() => navigator.language));
          }
        } finally {
          await page.close();
          server.stop(true);
        }
      }
    } finally {
      await browser.close();
    }
    const development = await import(pathToFileURL(resolve(dev, 'storage-environment.js')).href);
    const appId = 'test.agent-gate', own = development.storageKey(appId, 'https://example.test/');
    expect(own).toMatch(/^test\.agent-gate@[a-f0-9]{12}$/);
    expect(development.storageKey(appId, 'https://example.test/?agent&storage=x')).toBe(`${own}/agent/x`);
    expect(development.storageKey(appId, 'https://example.test/?agent')).toBeNull();
    expect(development.agentSeed('http://localhost/?agent&seed=7')).toBe(7);
    for (const release of [prod, webOnly]) {
      const production = await import(pathToFileURL(resolve(release, 'storage-environment.js')).href);
      for (const origin of ['https://example.test', 'http://localhost']) {
        for (const query of ['', '?agent', '?agent&storage=x', '?agent&storage=../invalid']) {
          expect(production.storageKey(appId, origin + '/' + query)).toBe(appId);
        }
        expect(production.agentSeed(origin + '/?agent&seed=7')).toBeNull();
      }
      const shipped = readdirSync(release, { recursive: true }).filter(name => /\.m?js$/.test(name));
      expect(shipped).toContain('picker-glue.js');
      expect(shipped).toContain('storage-environment.js');
      expect(shipped).toContain('.gen/navigation.js');
      for (const name of shipped) {
        expect(readFileSync(resolve(release, name), 'utf8'), name).not.toContain('const AGENT_ADMITTED = true;');
      }
    }
    // With no bake, the page links its web manifest and no envelope, and the install pages name a release.
    const page = readFileSync(resolve(webOnly, 'index.html'), 'utf8');
    expect(page).toContain('<link rel="manifest" href="./manifest.json">');
    expect(page).not.toContain('application/vnd.exact.envelope+json');
    expect(readdirSync(webOnly)).not.toContain('exact.json');
    expect(existsSync(resolve(webOnly, '.exact/install.json'))).toBe(false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 30000);


// `web-build --out` replaces the directory it names whole, so it refuses, before building, one that is or holds the
// app or this checkout (through a link too), one inside the app where a source scan would read it, and one already
// holding what is not a web build; each leaves the app as it was.
test('web-build --out refuses a directory it would destroy', () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
  const dir = realpathSync(mkdtempSync(resolve(tmpdir(), 'exact-site-out-'))), app = resolve(dir, 'site');
  try {
    mkdirSync(app);
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({ name: 'Site', app: { id: 'test.site', name: 'Site' } }));
    writeFileSync(resolve(app, 'app.contract'), 'component App\n  view\n    text "Site"\n');
    symlinkSync(app, resolve(dir, 'link'));
    mkdirSync(resolve(dir, 'notes'));
    writeFileSync(resolve(dir, 'notes/todo.txt'), 'keep');
    writeFileSync(resolve(dir, 'file'), 'keep');
    // What a build keeps beside its directory (host/web/beside.mjs), each there and someone else's.
    const foreign = { 'export.previous': 'notes/todo.txt', 'export.gen': 'notes/todo.txt', 'export.leases': 'notes/todo.txt', 'export.gen.reaped': null, 'export.lock': null };
    for (const [name, inside] of Object.entries(foreign)) {
      if (inside) { mkdirSync(resolve(dir, name, 'notes'), { recursive: true }); writeFileSync(resolve(dir, name, inside), 'keep'); } else writeFileSync(resolve(dir, name), 'keep');
    }
    for (const [out, why] of [[app, /it is or holds the app/], [dir, /it is or holds the app/], [resolve(dir, 'link'), /it is or holds the app/],
      [root, /it is or holds this checkout/], [resolve(root, '..'), /it is or holds this checkout/], [resolve(app, 'site'), /inside the app, the build goes in dist/], [resolve(app, '.site'), /inside the app/],
      [resolve(dir, 'notes'), /holds files that are not a web build/], [resolve(dir, 'file'), /is not a directory/], [resolve(dir, 'export'), /export\.gen is there and is not builds kept by generation/]]) {
      const r = spawnSync(process.execPath, ['host/web/build.mjs', app, '--out', out], { cwd: root, env: { ...process.env, EXACT_APP_DIR: app }, encoding: 'utf8' });
      expect([out, r.status, why.test(r.stderr)], r.stderr).toEqual([out, 2, true]);
    }
    // Each such name refused alone, and left as it was.
    for (const name of Object.keys(foreign)) {
      const out = resolve(dir, `alone-${name.split('.')[0]}`), moved = resolve(dir, name.replace(/^export/, `alone-${name.split('.')[0]}`));
      renameSync(resolve(dir, name), moved);
      const r = spawnSync(process.execPath, ['host/web/build.mjs', app, '--out', out], { cwd: root, env: { ...process.env, EXACT_APP_DIR: app }, encoding: 'utf8' });
      expect([name, r.status, r.stderr.includes(`${moved} is there and is not`)], r.stderr).toEqual([name, 2, true]);
      expect(existsSync(out)).toBe(false);
      renameSync(moved, resolve(dir, name));
    }
    expect(readdirSync(app).sort()).toEqual(['app.contract', 'app.json']);
    for (const path of ['notes/todo.txt', 'export.previous/notes/todo.txt', 'export.gen/notes/todo.txt', 'export.leases/notes/todo.txt', 'export.lock', 'export.gen.reaped']) {
      expect(readFileSync(resolve(dir, path), 'utf8'), path).toBe('keep');
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 30000);

// A canvas whose surface no GPU module registers is a Canvas 2D surface, which a data source draws; with none that can,
// the build refuses, naming the surface, rather than ship a canvas that stays blank.
test('the web build refuses, by name, a canvas surface that nothing draws', () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
  const dir = pinned(realpathSync(mkdtempSync(resolve(tmpdir(), 'exact-undrawn-'))));
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Spark', app: { id: 'test.exact.spark', name: 'Spark' }, rust: false }));
    writeFileSync(resolve(dir, 'app.contract'), 'component App\n  view\n    canvas surface=spark(1) width=10 height=10\n');
    const build = () => spawnSync(process.execPath, ['host/web/build.mjs', 'spark', '--render', 'none'], { cwd: root, env: { ...process.env, EXACT_APP_DIR: dir, EXACT_WEB_DIST: resolve(dir, 'dist') }, encoding: 'utf8' });
    let r = build();
    expect([r.status, r.stderr.includes('spark: nothing draws the canvas surface spark: the app has no GPU module, and it has no data source to draw on Canvas 2D')], r.stderr).toEqual([1, true]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 60000);

// `web-build --json` names the build it made. The JS target is a release under `--out` alone, so the trust
// it reports is that, never an inherited EXACT_UPDATE_TRUST the page did not build under.
test('web-build --json reports the trust the JS target built under, not the environment\'s', () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
  const dir = realpathSync(mkdtempSync(resolve(tmpdir(), 'exact-json-trust-')));
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Trust', app: { id: 'test.exact.trust', name: 'Trust' }, rust: false }));
    writeFileSync(resolve(dir, 'app.contract'), 'component App\n  view\n    text "hello"\n');
    const build = (...args) => {
      const r = spawnSync(process.execPath, ['host/web/build.mjs', 'trust', '--render', 'none', '--json', ...args], { cwd: root, env: { ...process.env, EXACT_APP_DIR: dir, EXACT_WEB_DIST: resolve(dir, 'target/web-dist'), EXACT_UPDATE_TRUST: 'production' }, encoding: 'utf8' });
      expect(r.status, r.stderr).toBe(0);
      // Run alone, the object is stdout's last line, after the build's own.
      return JSON.parse(r.stdout.trim().split('\n').at(-1));
    };
    const development = build();
    expect(development).toEqual({ path: resolve(dir, 'target/web-dist'), target: 'web', trust: 'development' });
    expect(readdirSync(development.path).some((name) => name.startsWith('agent-')), 'a development page carries agent support').toBe(true);
    expect(build('--out', resolve(dir, 'dist'))).toEqual({ path: resolve(dir, 'dist'), target: 'web', trust: 'production' });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 120000);

// LLP 1153 D3: `web-build --out` writes a site any static host serves (its pages, the shell, the route table and
// 404.html, none of the build's intermediates but the server bundle), ends saying how a host serves it, and serve.mjs
// serves it so; `serve` (serve.mjs as the verb runs it) renders a `render=request` route's page for each request and
// keeps a `cached` one's.


// LLP 1153 D3.4: a home route rendered on a server is rendered by `serve`, though every build writes an index.html
// (the shell, which a static host serves), and so is a notfound route declared so, with 404.

/** The test app `site` in `app` with `source` as its app.contract and a data source `note`. */


// An `--inline` shell holds the bundle in its entry's place, after the root, and the bundle carries the app's text: a
// text and a head script that spell the root are both outside the shell's own places (render.mjs `blanked`).


// A title holds text, not tags: an app named "Learn <script> tags" is written `&lt;script>` in the shell's title, and a
// head entry's attribute value holding `<script>` is escaped too; the renderers find the shell's own root and entry.


// The build puts its compiled Markdown before the shell's own entry: not before a head entry that is a module script,
// nor inside a head script's text that spells one (render.mjs `markdownAt`).
test("compiled Markdown goes before the shell's own entry, whatever the head's scripts are or spell", async () => {
  const { markdownAt } = await import('./render.mjs');
  const entry = '<script type="module" src="./app.js"></script>', inline = '<script type="module">const a = "<script type=\\"module\\">";</script>';
  const head = '<script type="module" src="https://cdn.example/x.js"></script>\n<script>const s = \'<script type="module" src="./app.js">\';</script>\n';
  for (const tail of [entry, inline]) {
    const shell = `<!doctype html>\n<html lang="en">\n<title>T</title>\n<meta name="viewport" content="x">\n<style>p{}</style>\n${head}<div id="exact-root"></div>\n${tail}\n`;
    expect(markdownAt(shell)).toBe(shell.lastIndexOf(tail));
  }
});

// The render realm runs no code from a string by any route: the module's `Function` and `eval` throw Hermes's
// error, and a function's own `constructor` throws the realm's EvalError, as under the render server's CSP.

const generationIn = (body) => /<base href="\/\.exact\/gen\/([0-9a-f]{32})\/">/.exec(body)?.[1];

/** serve.mjs on `out` as the `serve` verb runs it (`--loopback`), on a free port: `get(path)` a navigation's answer,
 * `renders(path)` how many pages of it serve said it rendered, `heard(done)` once what it said satisfies `done`. */

test('a web build.rs bake copies its source as written: across lines, with rustfmt\'s comma, with literal arguments', () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-module-copies-'));
  const script = (text) => writeFileSync(resolve(dir, 'web/build.rs'), `fn main() {\n${text}\n}\n`);
  try {
    mkdirSync(resolve(dir, 'web'));
    for (const [text, ty, expr] of [
      ['    let baked = contract::bake(plan, mail_data::Mail).unwrap();', 'mail_data::Mail', 'mail_data::Mail'],
      ['    let baked = contract::bake(plan, mail_data::Mail::new()).unwrap();', 'mail_data::Mail', 'mail_data::Mail::new()'],
      ['    let baked = contract::bake(plan, mail_data::Mail::new(true)).unwrap();', 'mail_data::Mail', 'mail_data::Mail::new(true)'],
      ['    let baked = contract::bake(plan, mail_data::Mail::new(3, "a, b")).unwrap();', 'mail_data::Mail', 'mail_data::Mail::new(3, "a, b")'],
      ['    let baked = contract::bake(compiled, mail_data::Mail(7)).unwrap();', 'mail_data::Mail', 'mail_data::Mail(7)'],
      // Literals whose characters would split or end a call, and numbers as Rust writes them.
      ["    let baked = contract::bake(plan, mail_data::Mail::new(',', ')')).unwrap();", 'mail_data::Mail', "mail_data::Mail::new(',', ')')"],
      // A character's quote opens no string, so a comment-like string after it is kept.
      ['    let baked = contract::bake(plan, mail_data::Mail::new(\'"\', "/*keep*/")).unwrap(); // a ) here', 'mail_data::Mail', 'mail_data::Mail::new(\'"\', "/*keep*/")'],
      ['    let baked = contract::bake(plan, mail_data::Mail::new(1e-3, 2_000u32, -4.5f64)).unwrap();', 'mail_data::Mail', 'mail_data::Mail::new(1e-3, 2_000u32, -4.5f64)'],
      // rustfmt's form: the call across lines, a comma after the source.
      ['    let baked = contract::bake(\n        plan,\n        mail_data::Mail::default(),\n    )\n    .unwrap();', 'mail_data::Mail', 'mail_data::Mail::default()'],
      ['    let baked = contract::bake(\n        plan, // the plan\n        mail_data::Mail::new(\n            false,\n        ),\n    );', 'mail_data::Mail', 'mail_data::Mail::new(false)'],
      // A path too long for its line: rustfmt breaks the empty call itself.
      ['    let baked = match contract::bake(\n        plan,\n        mail_data::Mail::default(\n        ),\n    ) {', 'mail_data::Mail', 'mail_data::Mail::default()'],
    ]) {
      script(text);
      expect(bakedRustSource(dir)).toEqual({ call: 'contract::bake', ty, expr });
    }
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('a web build.rs whose data source the module cannot copy is named, with the forms it copies and the way for any other', () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-module-source-'));
  const script = (text) => writeFileSync(resolve(dir, 'web/build.rs'), `fn main() {\n${text}\n}\n`);
  const fails = () => { try { buildModule('mail', resolve(dir, 'out'), false, dir); } catch (e) { return e.message; } return null; };
  try {
    mkdirSync(resolve(dir, 'web'));
    writeFileSync(resolve(dir, 'app.json'), '{}');
    // A local, a reference and a nested call: the generated module has none of build.rs's names.
    for (const source of [
      'mail_data::Mail::new(path)', 'source', 'mail_data::Mail::from(&config)', 'mail_data::Mail::new(mail_data::Mode::Fast)',
      // A range over a local, a builder chain (the module would copy only its first call), a free function and a
      // constant, which name no type for export!.
      'mail_data::Mail::new(0..end)', 'mail_data::Mail::new(false).with_auth(true)', 'mail_data::Mail::new(1)(2)',
      'mail_data::make(true)', 'mail_data::DEFAULT',
      // A bake's own constructor, which may answer nothing at run time.
      'mail_data::Mail::for_bake()',
    ]) {
      const text = `    let baked = contract::bake(plan, ${source}).unwrap();`;
      script(text);
      const said = fails();
      expect(said).toContain(`${resolve(dir, 'web/build.rs')} passes contract::bake a source the web build does not copy`);
      expect(said).toContain("or its `::default()` or `::new(…)` whose arguments are literals");
      expect(said).toContain("name it in app.json's rust.module.package");
    }
    // A call only in a comment is no call: the build has no Rust source to copy and says that.
    for (const text of ['    // let baked = contract::bake(plan, mail_data::Mail::new(true));', '    /* contract::bake(plan, mail_data::Mail::new(true)) */', '']) {
      script(text);
      expect(fails()).toContain('its web build bakes with no Rust data source');
    }
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('a mixed bake selects its Rust source without copying the TypeScript composer', () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-mixed-module-source-'));
  try {
    mkdirSync(resolve(dir, 'web'));
    writeFileSync(resolve(dir, 'app.json'), '{}');
    for (const expr of ['notes_data::Backup', 'notes_data::Backup::default()', 'notes_data::Backup::new()']) {
      writeFileSync(resolve(dir, 'web/build.rs'), `fn main() {
        // exact_js_bake::build_mixed_with(app, "web", &wrong::Source, names, compose);
        exact_js_bake::build_mixed_with(
          std::path::Path::new("../a,b"), "web", &${expr}, notes_data::RUST_SOURCES,
          |javascript| Box::new(notes_data::mixed(javascript, notes_data::Placement::Main)),
        ).unwrap();
      }`);
      expect(bakedRustSource(dir)).toEqual({ call: 'exact_js_bake::build_mixed_with', ty: 'notes_data::Backup', expr });
    }
    writeFileSync(resolve(dir, 'web/build.rs'), 'fn main() { exact_js_bake::build_mixed_with(app, "web", &notes_data::Backup::new(true), names, compose); }');
    expect(bakedRustSource(dir)).toEqual({ call: 'exact_js_bake::build_mixed_with', ty: 'notes_data::Backup', expr: 'notes_data::Backup::new(true)' });
    writeFileSync(resolve(dir, 'web/build.rs'), 'fn main() { exact_js_bake::build_mixed_with(app, "web", &notes_data::Backup::new(dir), names, compose); }');
    expect(() => buildModule('notes', resolve(dir, 'out'), false, dir)).toThrow('passes exact_js_bake::build_mixed_with a Rust source the web build cannot copy');
    writeFileSync(resolve(dir, 'web/build.rs'), 'fn main() { let example = "exact_js_bake::build_mixed_with("; }');
    expect(bakedRustSource(dir)).toBeNull();
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('web --check and --out --check leave published builds intact and remove their stages', () => {
  const root = resolve(import.meta.dir, '../..'), dir = realpathSync(mkdtempSync(resolve(tmpdir(), 'exact-web-check-')));
  const dist = resolve(dir, 'target/web-dist'), release = resolve(dir, 'dist');
  const snapshot = path => readdirSync(path, { recursive: true }).filter(name => statSync(resolve(path, name)).isFile())
    .sort().map(name => [name, readFileSync(resolve(path, name)).toString('base64')]);
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Check', app: { id: 'test.exact.check', name: 'Check' }, rust: false }));
    writeFileSync(resolve(dir, 'app.contract'), 'component App\n  view\n    text "hello"\n');
    const build = (...args) => spawnSync(process.execPath, ['host/web/build.mjs', 'check', '--render', 'none', ...args], {
      cwd: root, env: { ...process.env, EXACT_APP_DIR: dir, EXACT_WEB_DIST: dist }, encoding: 'utf8',
    });
    for (const flags of [[], ['--out', release]]) {
      const path = flags.length ? release : dist;
      let result = build(...flags, '--check');
      expect(result.status, result.stdout + result.stderr).toBe(0);
      expect(existsSync(path)).toBe(false);
      result = build(...flags);
      expect(result.status, result.stdout + result.stderr).toBe(0);
      const before = snapshot(path);
      writeFileSync(resolve(dir, 'app.contract'), 'component App\n  view\n    text "checked change"\n');
      result = build(...flags, '--check');
      expect(result.status, result.stdout + result.stderr).toBe(0);
      expect(result.stdout).toContain('web build prerequisites ready');
      expect(snapshot(path)).toEqual(before);
      expect(readdirSync(dirname(path)).filter(name => name.startsWith('web-dist.stage-') || name.startsWith('dist.stage-'))).toEqual([]);
    }
  } finally { rmSync(dir, { recursive: true, force: true }); }
}, 120000);

test('saved-plan refusal preserves the published tree and releases omit package binding paths', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-web-clipboard-'));
  const out = resolve(app, 'dist'), plan = resolve(out, 'app.plan');
  try {
    const clipboard = JSON.parse(readFileSync(resolve(root, 'modules/registry/declarations/clipboard.json'), 'utf8'));
    const configVariable = 'EXACT_FIXTURE_WEB_STATUS';
    const buildEnv = { ...process.env, [configVariable]: 'published-status-config' };
    const manifest = { app: { id: 'test.clipboard', name: 'Clipboard' },
      packages: { [clipboard.name]: {}, '@fixture/status': { web: { label: { env: configVariable } } } },
      grants: ['clipboard.read'] };
    const writeManifest = () => writeFileSync(resolve(app, 'app.json'), JSON.stringify(manifest));
    const library = resolve(app, 'library'), web = resolve(library, 'web');
    mkdirSync(web, { recursive: true });
    mkdirSync(resolve(app, 'node_modules/@fixture'), { recursive: true });
    symlinkSync(library, resolve(app, 'node_modules/@fixture/status'));
    writeFileSync(resolve(app, 'package.json'), JSON.stringify({ dependencies: { '@fixture/status': 'workspace:*' } }));
    writeFileSync(resolve(library, 'package.json'), JSON.stringify({ name: '@fixture/status', version: '1.0.0',
      exports: { '.': './exact.json', './web': { contract: './web/exact.json', default: './unused/exact.json' } } }));
    writeFileSync(resolve(web, 'exact.json'), JSON.stringify({ kind: 'implementation', implements: '@fixture/status@1.x',
      targets: ['web'], sources: { javascript: ['status.js'] } }));
    writeFileSync(resolve(web, 'status.js'), 'export const implementation = { status: "fixture-status" };\n');
    writeFileSync(resolve(library, 'exact.json'), JSON.stringify({ kind: 'interface', name: '@fixture/status',
      names: [], views: { 'status-indicator': {} },
      config: { web: { label: { type: 'env', required: true } } } }));
    writeManifest();
    const sourceFile = resolve(app, 'app.contract');
    const source = readFileSync(resolve(root, 'contract/cli/tests/fixtures/standard_modules/clipboard.contract'), 'utf8')
        .replace('component App\n', 'routes nav\n  home "/" render=build\ncomponent App\n')
        .replace('    text "Pinned"\n', '    column\n      status-indicator\n      text "Pinned"\n');
    writeFileSync(sourceFile, source);
    const pageModules = resolve(app, 'modules/web');
    mkdirSync(pageModules, { recursive: true });
    writeFileSync(resolve(pageModules, 'index.js'), 'export {};\n');
    const build = (flags = [], production = true, dest = out, env = buildEnv) => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--out', dest, ...production ? ['--production'] : [], ...flags],
      { cwd: root, encoding: 'utf8', env });
    const first = build();
    expect(first.status, first.stdout + first.stderr).toBe(0);
    expect(readFileSync(resolve(out, 'index.html'), 'utf8')).toContain('Pinned');
    const snapshot = () => {
      const directory = lstatSync(out);
      expect(directory.isDirectory()).toBe(true);
      expect(directory.mode & 0o777).toBe(0o755);
      return readdirSync(out, { recursive: true }).sort().flatMap(name => {
        const path = resolve(out, name), entry = lstatSync(path);
        expect(entry.isSymbolicLink(), name).toBe(false);
        expect(entry.isFile() || entry.isDirectory(), name).toBe(true);
        return entry.isFile() ? [[name, readFileSync(path)]] : [];
      });
    };
    const before = snapshot();
    expect(before.some(([name, bytes]) => !name.startsWith('.gen/') && name.endsWith('.js') &&
      bytes.includes(Buffer.from('fixture-status')) && bytes.includes(Buffer.from('published-status-config')))).toBe(true);
    expect(before.some(([name]) => name.endsWith('modules.flag'))).toBe(false);
    for (const [name, bytes] of before) {
      expect(bytes.includes(Buffer.from(app)), name).toBe(false);
      expect(bytes.includes(Buffer.from(realpathSync(root))), name).toBe(false);
    }
    expect(readFileSync(resolve(out, 'modules/index.js'), 'utf8')).toBe('export {};\n');
    expect(readFileSync(plan).includes(Buffer.from('exact.package-admission.v1'))).toBe(false);
    const planBytes = readFileSync(plan);
    const replacement = resolve(app, 'replacement');
    writeFileSync(sourceFile, source.replace('text "Pinned"', 'text "Replacement"'));
    const second = build([], true, replacement);
    expect(second.status, second.stdout + second.stderr).toBe(0);
    expect(readFileSync(resolve(replacement, 'app.plan'))).not.toEqual(planBytes);
    writeFileSync(sourceFile, source);
    const bake = resolve(app, 'bake'), prior = resolve(app, 'prior');
    const bakePlan = resolve(bake, 'app.plan');
    renameSync(out, bake);
    const card = (url, bytes) => ({ url, bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') });
    for (const [generation, label] of [[bake, 'Original'], [replacement, 'Replacement']]) {
      mkdirSync(resolve(generation, 'plans'));
      writeFileSync(resolve(generation, 'plans/status'), label);
      writeFileSync(resolve(generation, 'data.js'), label);
      writeFileSync(resolve(generation, 'exact.json'), JSON.stringify({
        plan: card('./app.plan', readFileSync(resolve(generation, 'app.plan'))),
        module: { js: card('./data.js', Buffer.from(label)) },
      }));
    }
    const compiler = webCompiler();
    expect(compiler.cmd).not.toBe('cargo');
    const wrapper = resolve(app, 'swap-compiler'), receipt = resolve(app, 'swap.json');
    writeFileSync(wrapper, `#!${process.execPath}
import { lstatSync, renameSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
const args = process.argv.slice(2);
const result = Bun.spawnSync([...${JSON.stringify([compiler.cmd, ...compiler.pre])}, ...args], { stdout: 'inherit', stderr: 'inherit' });
if (result.exitCode === 0 && args[0] === 'js') {
  renameSync(${JSON.stringify(bake)}, ${JSON.stringify(prior)});
  renameSync(${JSON.stringify(replacement)}, ${JSON.stringify(bake)});
  writeFileSync(${JSON.stringify(receipt)}, JSON.stringify(lstatSync(dirname(args[3])).mode & 0o777));
}
process.exit(result.exitCode);
`);
    writeFileSync(wrapper + '.d', `swap-compiler: ${resolve(root, 'Cargo.lock')}`);
    chmodSync(wrapper, 0o755);
    const env = { ...buildEnv, EXACT_WEB_COMPILER: wrapper };
    delete env.EXACT_TEST_TOOLS;
    const saved = build(['--plan', bakePlan], true, out, env);
    expect(saved.status, saved.stdout + saved.stderr).toBe(0);
    expect(JSON.parse(readFileSync(receipt, 'utf8'))).toBe(0o700);
    expect(readFileSync(plan)).toEqual(planBytes);
    const envelope = JSON.parse(readFileSync(resolve(out, 'exact.json'), 'utf8'));
    expect(envelope.plan).toEqual(card('./app.plan', planBytes));
    expect(envelope.module.js).toEqual(card('./module/data.js', Buffer.from('Original')));
    expect(readFileSync(resolve(out, 'module/data.js'), 'utf8')).toBe('Original');
    expect(readFileSync(resolve(out, 'plans/status'), 'utf8')).toBe('Original');
    expect(readFileSync(resolve(out, 'index.html'), 'utf8')).toContain('Pinned');
    expect(readFileSync(resolve(out, 'index.html'), 'utf8')).not.toContain('Replacement');
    const published = snapshot();
    const priorPlan = resolve(prior, 'app.plan');
    const nested = resolve(prior, 'plans/outside.plan');
    symlinkSync(sourceFile, nested);
    const linkedBake = build(['--plan', priorPlan]);
    expect(linkedBake.status, linkedBake.stderr).toBe(1);
    expect(linkedBake.stderr).toContain('static app files cannot be symlinks');
    expect(snapshot()).toEqual(published);
    rmSync(nested);
    const priorEnvelope = resolve(prior, 'exact.json');
    const originalEnvelope = readFileSync(priorEnvelope);
    writeFileSync(priorEnvelope, readFileSync(resolve(bake, 'exact.json')));
    const mismatched = build(['--plan', priorPlan]);
    expect(mismatched.status, mismatched.stderr).toBe(1);
    expect(mismatched.stderr).toContain('plan digest');
    expect(snapshot()).toEqual(published);
    writeFileSync(priorEnvelope, originalEnvelope);
    const link = resolve(pageModules, 'outside.js');
    symlinkSync(resolve(root, 'host/web-js/rt.js'), link);
    const linked = build();
    expect(linked.status, linked.stdout + linked.stderr).toBe(1);
    expect(linked.stderr).toContain('static app files cannot be symlinks');
    expect(snapshot()).toEqual(published);
    rmSync(link);
    const aborted = build(['--plan', plan, '--render', 'unsupported']);
    expect(aborted.status, aborted.stdout + aborted.stderr).toBe(2);
    expect(aborted.stderr).toContain('This target renders under Bun');
    expect(snapshot()).toEqual(published);

    const webDeclaration = resolve(web, 'exact.json');
    const originalDeclaration = readFileSync(webDeclaration, 'utf8');
    const changedDeclaration = JSON.parse(originalDeclaration);
    changedDeclaration.sources.javascript = ['changed.js'];
    writeFileSync(webDeclaration, JSON.stringify(changedDeclaration));
    writeFileSync(resolve(web, 'changed.js'), 'export const implementation = { status: "changed" };');
    for (const production of [true, false]) {
      const changed = build(['--plan', plan], production);
      expect(changed.status, changed.stdout + changed.stderr).toBe(1);
      expect(changed.stderr).toContain('compiled implementation declaration digest');
      expect(snapshot()).toEqual(published);
    }
    writeFileSync(webDeclaration, originalDeclaration);

    const withoutValue = { ...buildEnv };
    delete withoutValue[configVariable];
    const missingValue = build(['--plan', plan], true, out, withoutValue);
    expect(missingValue.status, missingValue.stdout + missingValue.stderr).toBe(1);
    expect(missingValue.stderr).toContain('bake-config-missing');
    expect(snapshot()).toEqual(published);

    manifest.grants = [];
    writeManifest();
    for (const production of [true, false]) {
      const refused = build(['--plan', plan], production);
      expect(refused.status, refused.stdout + refused.stderr).toBe(1);
      expect(refused.stderr).toContain('manifest-grant-missing');
      expect(refused.stderr).toContain('clipboard.read');
      expect(snapshot()).toEqual(published);
    }
    expect(readdirSync(app).filter(name => name.startsWith('dist.stage-'))).toEqual([]);
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 120000);

test('saved widget plans publish through the web wrapper after source removal', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-web-saved-widget-'));
  try {
    const source = resolve(app, 'app.contract'), compiled = resolve(app, 'compiled'), dist = resolve(app, 'dist');
    writeFileSync(source, 'routes nav\n  home "/" render=build\nshape Props\n  label: string\ncomponent App\n  view\n    text "Saved widget"\ncomponent Card\n  props\n    label: string\n  view\n    text label\n');
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({
      app: { id: 'test.saved-widget', name: 'Widget' },
      widgets: [{ kind: 'status', title: 'Status', description: 'Status',
        component: 'Card', props: 'Props', families: ['systemSmall'], refresh: 'refreshStatus', preview: { label: 'Ready' } }],
    }));
    const run = args => spawnSync(process.execPath, args, { cwd: root, encoding: 'utf8' });
    const original = run(['host/web-js/build.mjs', app, '--out', compiled]);
    expect(original.status, original.stdout + original.stderr).toBe(0);
    const declarations = readFileSync(resolve(compiled, '.gen/app.contract.d.ts'));
    expect(declarations.toString()).toContain('refreshStatus');
    rmSync(source);
    const saved = run(['host/web/build.mjs', app, '--plan', resolve(compiled, 'app.plan'), '--out', dist]);
    expect(saved.status, saved.stdout + saved.stderr).toBe(0);
    expect(readFileSync(resolve(dist, 'index.html'), 'utf8')).toContain('Saved widget');
    expect(readFileSync(resolve(dist, 'app.plan'))).toEqual(readFileSync(resolve(compiled, 'app.plan')));
    const development = run(['host/web-js/build.mjs', app, '--plan', resolve(compiled, 'app.plan'), '--out', resolve(app, 'replayed')]);
    expect(development.status, development.stdout + development.stderr).toBe(0);
    expect(readFileSync(resolve(app, 'replayed/.gen/app.contract.d.ts'))).toEqual(declarations);
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 120000);

test('saved bake waits for in-place publication of its app inputs and association file', async () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-bake-lock-'));
  const bake = resolve(dir, 'bake'), stage = resolve(dir, 'input');
  const plan = resolve(bake, 'app.plan'), started = resolve(dir, 'started');
  const association = '.well-known/apple-app-site-association';
  const authored = resolve(dir, 'app.json');
  writeFileSync(authored, '{"app":{"id":"example.capture","name":"Previous"}}');
  mkdirSync(resolve(bake, '.well-known'), { recursive: true });
  mkdirSync(stage);
  writeFileSync(plan, 'plan');
  writeFileSync(resolve(bake, 'exact.json'), JSON.stringify({
    plan: { url: './app.plan', bytes: 4, sha256: createHash('sha256').update('plan').digest('hex') },
  }));
  writeFileSync(resolve(bake, association), 'previous association');
  const release = takeLock(`${bake}.lock`);
  let child;
  try {
    child = Bun.spawn([process.execPath, '-e', `
      import { writeFileSync } from 'node:fs';
      import { captureSavedBake } from ${JSON.stringify(import.meta.resolve('./saved-bake.mjs'))};
      import { captureManifest } from ${JSON.stringify(import.meta.resolve('../../tools/browser/app.mjs'))};
      writeFileSync(${JSON.stringify(started)}, 'ready');
      captureSavedBake(${JSON.stringify(plan)}, ${JSON.stringify(stage)}, {
        release: true,
        captureManifest: () => {
          const snapshot = captureManifest(${JSON.stringify(dir)});
          writeFileSync(${JSON.stringify(resolve(stage, 'captured-app.json'))}, snapshot.bytes);
        },
      });
    `], { stdout: 'pipe', stderr: 'pipe' });
    const deadline = Date.now() + 10000;
    while (!existsSync(started) && child.exitCode === null && Date.now() < deadline) await Bun.sleep(10);
    expect(existsSync(started)).toBe(true);
    const state = await Promise.race([child.exited, Bun.sleep(300).then(() => 'waiting')]);
    expect(state).toBe('waiting');
    expect(readdirSync(stage)).toEqual([]);
    writeFileSync(resolve(bake, association), 'next association');
    writeFileSync(authored, '{"app":{"id":"example.capture","name":"Next"}}');
    release();
    expect(await child.exited, await new Response(child.stderr).text()).toBe(0);
    expect(readFileSync(`${bake}.lock`, 'utf8')).toBe(String(process.pid));
    expect(readFileSync(resolve(stage, 'bake', association), 'utf8')).toBe('next association');
    expect(JSON.parse(readFileSync(resolve(stage, 'captured-app.json'), 'utf8')).app.name).toBe('Next');
  } finally {
    release();
    if (child) await child.exited;
    rmSync(dir, { recursive: true, force: true });
  }
}, 30000);

test('saved external Contract keeps its provider and refuses a different manifest identity', () => {
  const root = resolve(import.meta.dir, '../..');
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-web-external-entry-'));
  const app = resolve(dir, 'app'), source = resolve(dir, 'source'), dist = resolve(dir, 'dist');
  try {
    mkdirSync(app);
    mkdirSync(source);
    const clipboard = JSON.parse(readFileSync(resolve(root, 'modules/registry/declarations/clipboard.json'), 'utf8'));
    const manifest = { app: { id: 'example.external-entry', name: 'External entry' },
      packages: [clipboard.name], grants: ['clipboard.read'] };
    writeFileSync(resolve(app, 'app.contract'), 'component App\n  view\n    text "App-owned entry"\n');
    writeFileSync(resolve(app, 'app.json'), JSON.stringify(manifest));
    const external = resolve(source, 'app.contract');
    writeFileSync(external, 'use App from "./providers.contract"\n');
    writeFileSync(resolve(source, 'providers.contract'), readFileSync(resolve(root, 'contract/cli/tests/fixtures/standard_modules/clipboard.contract')));
    const build = (flags, out) => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--out', out, '--production', ...flags], { cwd: root, encoding: 'utf8' });
    const first = build(['--contract', external], dist);
    expect(first.status, first.stdout + first.stderr).toBe(0);
    const plan = resolve(dist, 'app.plan');
    const sidecar = privatePlanInput(plan);
    const record = JSON.parse(readFileSync(sidecar, 'utf8')).primary;
    expect(record.source_root).toBe('../source');
    expect(record.importer).toBe('');
    expect(record.packages[0].path.map(step => step.specifier)).toEqual(['./providers.contract', clipboard.name]);
    const saved = build(['--plan', plan], resolve(dir, 'replayed'));
    expect(saved.status, saved.stdout + saved.stderr).toBe(0);
    expect(readFileSync(resolve(dir, 'replayed/app.plan'))).toEqual(readFileSync(plan));
    const prior = readFileSync(sidecar);
    manifest.app.id = 'example.other-app';
    writeFileSync(resolve(app, 'app.json'), JSON.stringify(manifest));
    const rejected = build(['--plan', plan], dist);
    expect(rejected.status, rejected.stdout + rejected.stderr).toBe(1);
    expect(rejected.stderr).toContain('manifest-app-id-mismatch');
    expect(readFileSync(sidecar)).toEqual(prior);
  } finally { rmSync(dir, { recursive: true, force: true }); }
}, 120000);

test('Hello public release has zero admission sidecar bytes and its build can be replayed', () => {
  const root = resolve(import.meta.dir, '../..');
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-web-hello-admission-'));
  try {
    const run = (out, args = []) => spawnSync(process.execPath,
      ['host/web/build.mjs', 'hello', '--out', out, ...args], { cwd: root, encoding: 'utf8' });
    const out = resolve(dir, 'site'), replay = resolve(dir, 'replay');
    const built = run(out);
    expect(built.status, built.stdout + built.stderr).toBe(0);
    const plan = resolve(out, 'app.plan'), name = 'app.plan.admission.json';
    const recordPath = privatePlanInput(plan);
    const bytes = readFileSync(recordPath);
    expect(dirname(recordPath)).toBe(dir);
    expect(JSON.parse(bytes).primary.packages).toEqual([]);
    expect(JSON.parse(bytes).primary.digest).toBe(createHash('sha256').update(readFileSync(plan)).digest('hex'));
    const walk = directory => readdirSync(directory, { withFileTypes: true })
      .flatMap(entry => {
        const path = resolve(directory, entry.name);
        return entry.isDirectory() ? [path, ...walk(path)] : [path];
      });
    const files = walk(out);
    expect(files.filter(path => /admission|exact-build-inputs/.test(path.slice(out.length)))).toEqual([]);
    const primaryRecord = Buffer.from(JSON.stringify(JSON.parse(bytes).primary));
    for (const file of files.filter(path => lstatSync(path).isFile())) {
      const contents = readFileSync(file);
      expect(contents.includes(bytes) || contents.includes(primaryRecord)).toBe(false);
    }
    const cards = JSON.parse(readFileSync(resolve(out, '.exact-build.json'), 'utf8')).files;
    expect(cards.filter(card => card.name.endsWith(name) || card.name.startsWith('.exact-build-inputs/')).reduce((sum, card) => sum + card.bytes, 0)).toBe(0);
    for (const route of [`/${name}`, '/.exact-build-inputs/admission.json']) {
      expect(buildTreeFile(out, route)).toBeNull();
    }
    expect(existsSync(resolve(out, name))).toBe(false);
    const accepted = run(replay, ['--plan', plan]);
    expect(accepted.status, accepted.stdout + accepted.stderr).toBe(0);
    expect(readFileSync(resolve(replay, 'app.plan'))).toEqual(readFileSync(plan));
    expect(readFileSync(privatePlanInput(resolve(replay, 'app.plan')))).toEqual(bytes);
    rmSync(recordPath);
    const refused = run(replay, ['--plan', plan]);
    expect(refused.status, refused.stdout + refused.stderr).toBe(1);
    expect(refused.stderr).toContain('sidecar is missing');
    const legacy = resolve(dir, 'old');
    mkdirSync(resolve(legacy, '.exact-build-inputs'), { recursive: true });
    writeFileSync(resolve(legacy, 'app.plan'), readFileSync(plan));
    writeFileSync(resolve(legacy, '.exact-build-inputs/admission.json'), primaryRecord);
    const captured = resolve(dir, 'legacy-input');
    mkdirSync(captured);
    captureSavedBake(resolve(legacy, 'app.plan'), captured, { release: false });
    expect(readFileSync(resolve(captured, 'app.plan.admission.json'))).toEqual(primaryRecord);
  } finally { rmSync(dir, { recursive: true, force: true }); }
}, 120000);

test('checking a standalone saved plan preserves the project build.lock', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-standalone-plan-'));
  try {
    const plan = resolve(app, 'build/app.plan'), lock = resolve(app, 'build.lock');
    mkdirSync(dirname(plan));
    writeFileSync(resolve(app, 'app.json'), '{"app":{"id":"example.standalone","name":"Standalone"}}');
    const source = resolve(app, 'app.contract');
    writeFileSync(source, 'component App\n  view\n    text "Standalone"\n');
    const run = (binary, args) => spawnSync(binary, args, { cwd: root, encoding: 'utf8' });
    const built = run(contractCli(), ['build', source, '-o', plan]);
    expect(built.status, built.stderr).toBe(0);
    const sentinel = Buffer.from([0, 12, 42, 255]);
    writeFileSync(lock, sentinel);
    const checked = run(process.execPath, ['host/web-js/build.mjs', app, '--plan', plan, '--out', resolve(app, 'site'), '--check']);
    expect(checked.status, checked.stderr).toBe(0);
    expect(readFileSync(lock)).toEqual(sentinel);
    const producer = resolve(dirname(plan), '.app.plan.exact-publication.lock');
    const release = takeLock(producer);
    try {
      const refused = run(process.execPath, ['host/web-js/build.mjs', app, '--plan', plan, '--out', resolve(app, 'site'), '--check']);
      expect(refused.status, refused.stderr).toBe(1);
      expect(refused.stderr).toContain('waiting for the build to finish timed out');
    } finally { release(); }
    const manifest = JSON.parse(readFileSync(resolve(app, 'app.json')));
    manifest.theme_color = '#123456';
    writeFileSync(resolve(app, 'app.json'), JSON.stringify(manifest));
    const readOnly = resolve(app, 'readonly');
    mkdirSync(readOnly);
    for (const name of ['app.plan', 'app.plan.admission.json']) {
      writeFileSync(resolve(readOnly, name), readFileSync(resolve(dirname(plan), name)));
    }
    chmodSync(readOnly, 0o555);
    try {
      const published = run(process.execPath, ['host/web-js/build.mjs', app, '--plan', resolve(readOnly, 'app.plan'), '--out', resolve(app, 'site'), '--production']);
      expect(published.status, published.stderr).toBe(0);
      const html = readFileSync(resolve(app, 'site/index.html'), 'utf8');
      expect(html).toContain('<link rel="manifest" href="./manifest.json">');
      expect(html).toContain('<meta name="theme-color" content="#123456"');
      expect(readdirSync(readOnly).sort()).toEqual(['app.plan', 'app.plan.admission.json']);
    } finally { chmodSync(readOnly, 0o755); }
    expect(readFileSync(lock)).toEqual(sentinel);
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 60000);

test('saved release and check admit the carried watch plan after its source changes', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-watch-admission-'));
  try {
    const source = resolve(app, 'app.contract'), watch = resolve(app, 'watch.contract');
    const manifestFile = resolve(app, 'app.json'), bake = resolve(app, 'bake');
    const plan = resolve(bake, 'app.plan'), entry = resolve(bake, 'plans/watch.plan');
    const pkg = JSON.parse(readFileSync(resolve(root, 'modules/registry/declarations/clipboard.json'))).name;
    const manifest = { app: { id: 'example.saved-watch', name: 'Watch' },
      packages: [pkg], grants: ['clipboard.read'],
      watch: { source: 'watch.contract', component: 'App' } };
    const plain = 'component App\n  view\n    text "Ready"\n';
    const writeManifest = () => writeFileSync(manifestFile, JSON.stringify(manifest));
    mkdirSync(dirname(entry), { recursive: true });
    writeFileSync(source, plain);
    const clipboard = readFileSync(resolve(root, 'contract/cli/tests/fixtures/standard_modules/clipboard.contract'), 'utf8')
      .replace('text "Pinned"', 'button "Paste" press=paste');
    writeFileSync(watch, clipboard);
    writeManifest();
    const run = (binary, args) => spawnSync(binary, args, { cwd: root, encoding: 'utf8' });
    for (const [file, args] of [[plan, []], [entry, ['--entry', 'watch']]]) {
      const result = run(contractCli(), ['build', source, '-o', file, ...args]);
      expect(result.status, result.stderr).toBe(0);
    }
    const primary = readFileSync(plan), watchBytes = readFileSync(entry);
    writeFileSync(resolve(bake, 'exact.json'), JSON.stringify({
      plan: { url: './app.plan', bytes: primary.length, sha256: createHash('sha256').update(primary).digest('hex') },
    }));
    const out = resolve(app, 'dist');
    const runBuild = (path, output, ...options) => run(process.execPath,
      ['host/web-js/build.mjs', app, '--production', '--plan', path, '--out', output, ...options]);
    writeFileSync(watch, plain);
    const accepted = runBuild(plan, out);
    expect(accepted.status, accepted.stdout + accepted.stderr).toBe(0);
    expect(readFileSync(resolve(out, 'plans/watch.plan'))).toEqual(watchBytes);
    expect(existsSync(resolve(out, 'plans/watch.plan.admission.json'))).toBe(false);
    const entryRecord = JSON.parse(readFileSync(privatePlanInput(resolve(out, 'app.plan')))).entries['watch.plan'];
    expect(entryRecord.digest).toBe(createHash('sha256').update(watchBytes).digest('hex'));
    expect(entryRecord.packages.some(row => row.operations.includes('readText'))).toBe(true);
    writeFileSync(entry, primary);
    const mismatched = runBuild(plan, resolve(app, 'refused'));
    expect(mismatched.status, mismatched.stderr).toBe(1);
    expect(mismatched.stderr).toContain('sidecar belongs to different plan bytes');
    const watchAdmission = readFileSync(entry + '.admission.json');
    writeFileSync(entry + '.admission.json', readFileSync(plan + '.admission.json'));
    for (const options of [[], ['--check']]) {
      const swapped = runBuild(plan, resolve(app, 'refused'), ...options);
      expect(swapped.status, swapped.stderr).toBe(1);
      expect(swapped.stderr).toContain('entry role');
      expect(existsSync(resolve(app, 'refused'))).toBe(false);
    }
    writeFileSync(entry + '.admission.json', watchAdmission);
    writeFileSync(entry, watchBytes);
    manifest.grants = [];
    writeManifest();
    for (const [saved, options] of [[plan, []], [resolve(out, 'app.plan'), ['--check']]]) {
      const result = runBuild(saved, resolve(app, 'refused'), ...options);
      expect(result.status, result.stdout + result.stderr).toBe(1);
      expect(result.stderr).toContain('manifest-grant-missing');
      expect(result.stderr).toContain('clipboard.read');
      expect(existsSync(resolve(app, 'refused'))).toBe(false);
    }
    expect(readFileSync(resolve(out, 'plans/watch.plan'))).toEqual(watchBytes);
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 120000);

test('the shell and admission use the same manifest captured before compiler startup', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-manifest-capture-'));
  try {
    const manifest = resolve(app, 'app.json'), current = resolve(app, 'current');
    const pkg = JSON.parse(readFileSync(resolve(root, 'modules/registry/declarations/clipboard.json'))).name;
    const original = { app: { id: 'example.captured', name: 'Captured name' },
      packages: [pkg], grants: ['clipboard.read'],
      host: { web: { head: [{ meta: { name: 'fixture', content: 'captured' } }], csp: { 'img-src': ['https://captured.invalid'] } } } };
    const edited = { ...original, app: { ...original.app, name: 'Edited name' }, grants: [],
      host: { web: { head: [{ meta: { name: 'fixture', content: 'edited' } }], csp: false } } };
    const writeManifest = value => writeFileSync(manifest, JSON.stringify(value));
    writeManifest(original);
    writeFileSync(resolve(app, 'app.contract'), readFileSync(
      resolve(root, 'contract/cli/tests/fixtures/standard_modules/clipboard.contract')));
    const compiler = webCompiler();
    expect(compiler.cmd).not.toBe('cargo');
    const wrapper = resolve(app, 'edit-manifest');
    writeFileSync(wrapper, `#!${process.execPath}
import { writeFileSync } from 'node:fs';
const args = process.argv.slice(2);
if (args[0] === 'js') writeFileSync(${JSON.stringify(manifest)}, ${JSON.stringify(JSON.stringify(edited))});
process.exit(Bun.spawnSync([... ${JSON.stringify([compiler.cmd, ...compiler.pre])}, ...args], { stdout: 'inherit', stderr: 'inherit' }).exitCode);
`);
    writeFileSync(wrapper + '.d', `edit-manifest: ${resolve(root, 'Cargo.lock')}`);
    chmodSync(wrapper, 0o755);
    const env = { ...process.env, EXACT_WEB_COMPILER: wrapper };
    delete env.EXACT_TEST_TOOLS;
    const run = (out, args = []) => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--out', out, '--production', ...args], { cwd: root, env, encoding: 'utf8' });
    const first = run(current);
    expect(first.status, first.stdout + first.stderr).toBe(0);
    const verifyShell = out => {
      const html = readFileSync(resolve(out, 'shell.html'), 'utf8');
      expect(html).toContain('<title>Captured name</title>');
      expect(html).toContain('<meta name="fixture" content="captured">');
      expect(JSON.parse(readFileSync(resolve(out, '.gen/csp.json'))).csp).toEqual({ 'img-src': ['https://captured.invalid'] });
    };
    verifyShell(current);
    expect(JSON.parse(readFileSync(manifest)).grants).toEqual([]);
    writeManifest(original);
    const replay = resolve(app, 'replay');
    const second = run(replay, ['--plan', resolve(current, 'app.plan')]);
    expect(second.status, second.stdout + second.stderr).toBe(0);
    verifyShell(replay);
    const refused = run(resolve(app, 'refused'), ['--plan', resolve(current, 'app.plan')]);
    expect(refused.status, refused.stdout + refused.stderr).toBe(1);
    expect(refused.stderr).toContain('manifest-grant-missing');
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 120000);

test('nested admission files are private in both inventories and over HTTP', async () => {
  const dist = mkdtempSync(resolve(tmpdir(), 'exact-web-private-entries-'));
  const server = createServer((req, res) => serveBuildTree(dist, req, res));
  try {
    mkdirSync(resolve(dist, 'plans'));
    mkdirSync(resolve(dist, 'assets'));
    writeFileSync(resolve(dist, 'assets/admission.json'), 'public admission asset');
    writeFileSync(resolve(dist, 'plans/status.plan'), 'public plan');
    writeFileSync(resolve(dist, 'plans/status.plan.admission.json'), 'private admission');
    const files = ['assets/admission.json', 'plans/status.plan'];
    expect(listBuildFiles(dist)).toEqual(files);
    expect(listPublicFiles(dist)).toEqual(files);
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    const url = `http://127.0.0.1:${server.address().port}/plans/status.plan`;
    const served = await fetch(url);
    expect(served.status).toBe(200);
    expect(await served.text()).toBe('public plan');
    const asset = await fetch(new URL('/assets/admission.json', url));
    expect(asset.status).toBe(200);
    expect(await asset.text()).toBe('public admission asset');
    for (const path of [url + '.admission.json', url + '%2eadmission.json']) {
      const refused = await fetch(path);
      expect(refused.status).toBe(404);
      expect(await refused.text()).not.toContain('private admission');
    }
  } finally {
    server.close();
    rmSync(dist, { recursive: true, force: true });
  }
});

test('saved bake refuses a malformed envelope digest in check and release modes', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-malformed-bake-'));
  try {
    const bake = resolve(app, 'bake'), out = resolve(app, 'site');
    mkdirSync(bake);
    const plan = resolve(bake, 'app.plan'), source = resolve(app, 'app.contract');
    writeFileSync(source, 'component App\n  view\n    text "Ready"\n');
    writeFileSync(resolve(app, 'app.json'), '{"app":{"id":"example.envelope","name":"Envelope"}}');
    const built = spawnSync(contractCli(), ['build', source, '-o', plan],
      { cwd: root, encoding: 'utf8' });
    expect(built.status, built.stderr).toBe(0);
    const envelope = resolve(bake, 'exact.json'), bytes = readFileSync(plan);
    const record = { exact: 1, plan: { url: './app.plan', bytes: bytes.length, sha256: 'malformed' } };
    const build = flags => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--plan', plan, '--out', out, '--production', ...flags], { cwd: root, encoding: 'utf8' });
    writeFileSync(envelope, JSON.stringify({ kind: 'interface', name: 'fixture-envelope', names: [] }));
    // An unrelated plan under plans/ is no carried entry of a standalone plan.
    mkdirSync(resolve(bake, 'plans'));
    writeFileSync(resolve(bake, 'plans/archive.plan'), bytes);
    for (const flags of [['--check'], []]) {
      const standalone = build(flags);
      expect(standalone.status, standalone.stdout + standalone.stderr).toBe(0);
    }
    expect(existsSync(resolve(out, 'exact.json'))).toBe(false);
    expect(existsSync(resolve(out, 'plans'))).toBe(false);
    rmSync(out, { recursive: true });
    rmSync(resolve(bake, 'plans'), { recursive: true });
    writeFileSync(envelope, JSON.stringify({ exact: 1 }));
    const missing = build(['--check']);
    expect(missing.status, missing.stderr).toBe(1);
    expect(missing.stderr).toContain('plan digest');
    expect(existsSync(out)).toBe(false);
    writeFileSync(envelope, JSON.stringify(record));
    for (const flags of [['--check'], []]) {
      const result = build(flags);
      expect(result.status, result.stdout + result.stderr).toBe(1);
      expect(result.stderr).toContain("plan digest's sha256 is not 64 lowercase hex digits");
      expect(existsSync(out)).toBe(false);
    }
    record.plan.sha256 = createHash('sha256').update(bytes).digest('hex');
    writeFileSync(envelope, JSON.stringify(record));
    const accepted = build([]);
    expect(accepted.status, accepted.stdout + accepted.stderr).toBe(0);
    expect(JSON.parse(readFileSync(resolve(out, 'exact.json')))).toEqual(record);
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 120000);

test('source and saved releases omit nested plan admission files and publish the current manifest', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-public-bake-'));
  try {
    const card = 'assets/cards/status.plan', sidecar = card + '.admission.json';
    const original = resolve(app, 'original'), replay = resolve(app, 'replay');
    const manifestFile = resolve(app, 'app.json');
    const manifest = { app: { id: 'example.public-bake', name: 'Original name' }, theme_color: '#123456' };
    const save = () => writeFileSync(manifestFile, JSON.stringify(manifest));
    save();
    const entry = resolve(app, 'app.contract');
    writeFileSync(entry, 'component App\n  view\n    text "Ready"\n');
    mkdirSync(dirname(resolve(app, card)), { recursive: true });
    const prepared = spawnSync(contractCli(), ['build', entry, '-o', resolve(app, card)],
      { cwd: root, encoding: 'utf8' });
    expect(prepared.status, prepared.stdout + prepared.stderr).toBe(0);
    // A page module's tree may hold a compiled plan too; its build record stays private.
    const moduleCard = resolve(app, 'modules/web/cards/status.plan');
    mkdirSync(dirname(moduleCard), { recursive: true });
    writeFileSync(resolve(app, 'modules/web/index.js'), 'export const ready = true;\n');
    const compiled = spawnSync(contractCli(), ['build', entry, '-o', moduleCard],
      { cwd: root, encoding: 'utf8' });
    expect(compiled.status, compiled.stdout + compiled.stderr).toBe(0);
    expect(existsSync(moduleCard + '.admission.json')).toBe(true);
    // An output of any name has a sidecar named for it, and it stays private too.
    const binary = resolve(app, 'assets/cards/status.bin');
    const named = spawnSync(contractCli(), ['build', entry, '-o', binary], { cwd: root, encoding: 'utf8' });
    expect(named.status, named.stdout + named.stderr).toBe(0);
    expect(existsSync(binary + '.admission.json')).toBe(true);
    const sidecars = dir => readdirSync(dir, { recursive: true }).filter(name => String(name).endsWith('.admission.json'));
    const cardBytes = readFileSync(resolve(app, card));
    const admission = readFileSync(resolve(app, sidecar));
    const build = (out, ...opts) => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--production', '--out', out, ...opts], { cwd: root, encoding: 'utf8' });
    const source = build(original);
    expect(source.status, source.stdout + source.stderr).toBe(0);
    expect(readdirSync(dirname(resolve(original, card))).sort()).toEqual(['status.bin', 'status.plan']);
    expect(readdirSync(resolve(original, 'modules/cards'))).toEqual(['status.plan']);
    expect(sidecars(original)).toEqual([]);
    const plan = resolve(original, 'app.plan'), bytes = readFileSync(plan);
    writeFileSync(resolve(original, 'exact.json'), JSON.stringify({
      plan: { url: './app.plan', bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') },
    }));
    writeFileSync(resolve(original, sidecar), admission);
    writeFileSync(resolve(original, 'assets/cards/status.bin.admission.json'), admission);
    rmSync(resolve(app, 'assets'), { recursive: true });
    manifest.app.name = 'Updated name';
    manifest.theme_color = '#654321';
    save();
    const saved = build(replay, '--plan', plan);
    expect(saved.status, saved.stdout + saved.stderr).toBe(0);
    expect(readdirSync(dirname(resolve(replay, card))).sort()).toEqual(['status.bin', 'status.plan']);
    expect(sidecars(replay)).toEqual([]);
    expect(readFileSync(resolve(replay, card))).toEqual(cardBytes);
    expect(JSON.parse(readFileSync(resolve(replay, 'manifest.json')))).toMatchObject({
      name: 'Updated name', theme_color: '#654321',
    });
    const html = readFileSync(resolve(replay, 'index.html'), 'utf8');
    expect(html).toContain('<title>Updated name</title>');
    expect(html).toContain('<meta name="theme-color" content="#654321">');
    expect(html).not.toContain('#123456');
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 120000);

test('saved web plans keep the independent provider declaration selected by their build', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-web-provider-'));
  try {
    const iface = resolve(app, 'node_modules/instrument');
    const provider = resolve(app, 'node_modules/instrument-web');
    for (const [dir, name] of [[iface, 'instrument'], [provider, 'instrument-web']]) {
      mkdirSync(dir, { recursive: true });
      writeFileSync(resolve(dir, 'package.json'), JSON.stringify({ name, version: '1.0.0', exports: './exact.json' }));
    }
    writeFileSync(resolve(app, 'package.json'), JSON.stringify({ dependencies: { instrument: '*', 'instrument-web': '*' } }));
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({ app: { id: 'example.provider', name: 'Provider' }, packages: ['instrument'] }));
    writeFileSync(resolve(app, 'app.contract'), 'use calibrate from "instrument"\ncomponent App\n  action adjust\n    calibrate()\n  view\n    button "Calibrate" press=adjust\n');
    writeFileSync(resolve(iface, 'exact.json'), JSON.stringify({ kind: 'interface', name: 'instrument',
      shapes: { Reading: { level: 'number' } }, names: [{ send: 'calibrate', answers: null }] }));
    const declaration = { kind: 'implementation', implements: 'instrument@1.x', targets: ['web'],
      sources: { javascript: ['original.js'] } };
    const save = () => writeFileSync(resolve(provider, 'exact.json'), JSON.stringify(declaration));
    save();
    writeFileSync(resolve(provider, 'original.js'), 'export const implementation = { calibrate() { return "ORIGINAL_PROVIDER"; } };');
    writeFileSync(resolve(provider, 'changed.js'), 'export const implementation = { calibrate() { return "CHANGED_PROVIDER"; } };');
    const out = resolve(app, 'built'), replay = resolve(app, 'replay');
    const build = (to, ...opts) => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--out', to, '--production', ...opts], { cwd: root, encoding: 'utf8' });
    const providerFiles = dir => listBuildFiles(dir).filter(name => name.endsWith('.js')).map(name => readFileSync(resolve(dir, name), 'utf8'));
    // The declaration changes at the admission boundary: after the compiler admitted and
    // recorded the provider, before this build bundles it.
    const admitted = readFileSync(resolve(provider, 'exact.json'));
    const compiler = webCompiler();
    expect(compiler.cmd).not.toBe('cargo');
    const wrapper = resolve(app, 'edit-provider');
    writeFileSync(wrapper, `#!${process.execPath}
import { writeFileSync } from 'node:fs';
const args = process.argv.slice(2);
const result = Bun.spawnSync([...${JSON.stringify([compiler.cmd, ...compiler.pre])}, ...args], { stdout: 'inherit', stderr: 'inherit' });
if (result.exitCode === 0 && args[0] === 'js') writeFileSync(${JSON.stringify(resolve(provider, 'exact.json'))}, ${JSON.stringify(JSON.stringify({ ...declaration, sources: { javascript: ['changed.js'] } }))});
process.exit(result.exitCode);
`);
    writeFileSync(wrapper + '.d', `edit-provider: ${resolve(root, 'Cargo.lock')}`);
    chmodSync(wrapper, 0o755);
    const env = { ...process.env, EXACT_WEB_COMPILER: wrapper };
    delete env.EXACT_TEST_TOOLS;
    const first = spawnSync(process.execPath, ['host/web-js/build.mjs', app, '--out', out, '--production'], { cwd: root, env, encoding: 'utf8' });
    expect(first.status, first.stdout + first.stderr).toBe(0);
    expect(JSON.parse(readFileSync(resolve(provider, 'exact.json'))).sources.javascript).toEqual(['changed.js']);
    const plan = resolve(out, 'app.plan');
    const record = JSON.parse(readFileSync(privatePlanInput(plan))).primary;
    expect(record.packages.find(row => row.name === 'instrument').web_provider).toEqual({
      name: 'instrument-web',
      digest: createHash('sha256').update(admitted).digest('hex'),
    });
    expect(providerFiles(out).filter(text => text.includes('ORIGINAL_PROVIDER')).length).toBeGreaterThan(0);
    expect(providerFiles(out).filter(text => text.includes('CHANGED_PROVIDER'))).toEqual([]);
    save();
    const accepted = build(replay, '--plan', plan);
    expect(accepted.status, accepted.stdout + accepted.stderr).toBe(0);
    const bound = listBuildFiles(replay).filter(name => name.endsWith('.js') && readFileSync(resolve(replay, name), 'utf8').includes('ORIGINAL_PROVIDER'));
    expect(bound.length).toBeGreaterThan(0);
    declaration.sources.javascript[0] = 'changed.js';
    save();
    for (const options of [[], ['--check']]) {
      const refused = build(replay, '--plan', plan, ...options);
      expect(refused.status, refused.stdout + refused.stderr).toBe(1);
      expect(refused.stderr).toContain('compiled web provider');
      expect(refused.stderr).toContain('instrument-web');
    }
    expect(listBuildFiles(replay).filter(name => name.endsWith('.js') && readFileSync(resolve(replay, name), 'utf8').includes('ORIGINAL_PROVIDER'))).toEqual(bound);
    // A named provider that is not installed is the check's verdict, as it is publication's.
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({ app: { id: 'example.provider', name: 'Provider' }, packages: ['instrument'],
      implementations: { instrument: { web: 'instrument-absent' } } }));
    for (const options of [['--check'], ['--check', '--prerequisites'], []]) {
      const refused = build(resolve(app, 'absent'), ...options);
      expect(refused.status, refused.stdout + refused.stderr).toBe(1);
      expect(refused.stderr).toContain('bake-implementation-missing');
    }
    expect(existsSync(resolve(app, 'absent'))).toBe(false);
    // A selected provider whose declared JavaScript is missing is refused by every check,
    // whether the plan reaches its extension or only a shape of its interface.
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({ app: { id: 'example.provider', name: 'Provider' }, packages: ['instrument'] }));
    declaration.sources.javascript[0] = 'missing.js';
    save();
    const shaped = 'use Reading from "instrument"\ncomponent App\n  view\n    text "Ready"\n';
    for (const source of [readFileSync(resolve(app, 'app.contract'), 'utf8'), shaped]) {
      writeFileSync(resolve(app, 'app.contract'), source);
      for (const options of [['--check'], ['--check', '--prerequisites'], []]) {
        const refused = build(resolve(app, 'missing'), ...options);
        expect(refused.status, `${source}${options}: ${refused.stdout}${refused.stderr}`).toBe(1);
        expect(refused.stderr).toContain('missing.js');
      }
    }
    expect(existsSync(resolve(app, 'missing'))).toBe(false);
    // The shape-only plan builds once the entry is restored: its bundle loads no provider.
    declaration.sources.javascript[0] = 'original.js';
    save();
    const restored = build(resolve(app, 'shaped'));
    expect(restored.status, restored.stdout + restored.stderr).toBe(0);
    expect(providerFiles(resolve(app, 'shaped')).filter(text => text.includes('ORIGINAL_PROVIDER'))).toEqual([]);
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 120000);

test('a replayed source release publishes its own assets, deck and icon metadata', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-replayed-assets-'));
  try {
    const square = side => encodePng({ width: side, height: side, data: new Uint8Array(side * side * 4).fill(255) });
    mkdirSync(resolve(app, 'assets'));
    mkdirSync(resolve(app, 'deck'));
    writeFileSync(resolve(app, 'assets/icon.png'), square(32));
    writeFileSync(resolve(app, 'assets/note.txt'), 'original asset');
    writeFileSync(resolve(app, 'deck/slides.txt'), 'original deck');
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({ app: { id: 'example.assets', name: 'Assets' },
      icons: [{ src: 'assets/icon.png' }] }));
    writeFileSync(resolve(app, 'app.contract'), 'component App\n  view\n    text "Ready"\n');
    const original = resolve(app, 'original'), replay = resolve(app, 'replay');
    const build = (to, ...opts) => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--production', '--out', to, ...opts], { cwd: root, encoding: 'utf8' });
    const first = build(original);
    expect(first.status, first.stdout + first.stderr).toBe(0);
    expect(existsSync(resolve(original, 'exact.json'))).toBe(false);
    const published = name => readFileSync(resolve(original, name));
    const icons = dir => JSON.parse(readFileSync(resolve(dir, 'manifest.json'))).icons;
    expect(icons(original)).toEqual([{ src: 'assets/icon.png', sizes: '32x32', type: 'image/png' }]);
    // The source's icon grows, then the source's assets go: the release keeps its own.
    writeFileSync(resolve(app, 'assets/icon.png'), square(192));
    writeFileSync(resolve(app, 'assets/note.txt'), 'changed asset');
    writeFileSync(resolve(app, 'deck/slides.txt'), 'changed deck');
    for (const step of ['swapped', 'deleted']) {
      if (step === 'deleted') for (const dir of ['assets', 'deck']) rmSync(resolve(app, dir), { recursive: true });
      for (const options of [['--check'], []]) {
        const saved = build(replay, '--plan', resolve(original, 'app.plan'), ...options);
        expect(saved.status, `${step}: ${saved.stdout}${saved.stderr}`).toBe(0);
      }
      for (const name of ['assets/icon.png', 'assets/note.txt', 'deck/slides.txt']) {
        expect(readFileSync(resolve(replay, name))).toEqual(published(name));
      }
      expect(icons(replay)).toEqual(icons(original));
      const html = readFileSync(resolve(replay, 'index.html'), 'utf8');
      expect(html).toContain('<link rel="icon" type="image/png" sizes="32x32" href="./assets/icon.png">');
      expect(html).not.toContain('192x192');
    }
    // The public wrapper replays the release with the source's icons gone.
    const site = resolve(app, 'dist/site');
    for (const options of [['--check'], []]) {
      const wrapped = spawnSync(process.execPath, ['host/web/build.mjs', app, '--out', site, '--plan', resolve(original, 'app.plan'), ...options],
        { cwd: root, encoding: 'utf8' });
      expect(wrapped.status, wrapped.stdout + wrapped.stderr).toBe(0);
    }
    expect(icons(site)).toEqual(icons(original));
    // A check reads the release's icons as its publication would: never through a link.
    const outside = resolve(app, 'outside.png');
    writeFileSync(outside, square(32));
    rmSync(resolve(original, 'assets/icon.png'));
    symlinkSync(outside, resolve(original, 'assets/icon.png'));
    const linked = build(replay, '--plan', resolve(original, 'app.plan'), '--check');
    expect(linked.status, linked.stdout + linked.stderr).toBe(1);
    expect(linked.stderr).toContain('symlink');
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 180000);

test('a saved release check reads icon paths with dot and repeated separators as the source does', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-dotted-icons-'));
  try {
    const square = side => encodePng({ width: side, height: side, data: new Uint8Array(side * side * 4).fill(255) });
    mkdirSync(resolve(app, 'assets'));
    writeFileSync(resolve(app, 'assets/icon.png'), square(32));
    writeFileSync(resolve(app, 'assets/wide.png'), square(48));
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({ app: { id: 'example.dotted', name: 'Dotted' },
      icons: [{ src: 'assets/./icon.png' }, { src: 'assets//wide.png' }] }));
    writeFileSync(resolve(app, 'app.contract'), 'component App\n  view\n    text "Ready"\n');
    const original = resolve(app, 'original'), replay = resolve(app, 'replay');
    const build = (to, ...opts) => spawnSync(process.execPath,
      ['host/web-js/build.mjs', app, '--production', '--out', to, ...opts], { cwd: root, encoding: 'utf8' });
    const first = build(original);
    expect(first.status, first.stdout + first.stderr).toBe(0);
    rmSync(resolve(app, 'assets'), { recursive: true });
    for (const options of [['--check'], []]) {
      const saved = build(replay, '--plan', resolve(original, 'app.plan'), ...options);
      expect(saved.status, saved.stdout + saved.stderr).toBe(0);
    }
    const icons = dir => JSON.parse(readFileSync(resolve(dir, 'manifest.json'))).icons;
    expect(icons(replay)).toEqual(icons(original));
    expect(icons(replay).map(icon => icon.sizes)).toEqual(['32x32', '48x48']);
    // The normalized name is read as any other: never through a link.
    rmSync(resolve(original, 'assets/icon.png'));
    symlinkSync(resolve(original, 'assets/wide.png'), resolve(original, 'assets/icon.png'));
    const linked = build(replay, '--plan', resolve(original, 'app.plan'), '--check');
    expect(linked.status, linked.stdout + linked.stderr).toBe(1);
    expect(linked.stderr).toContain('symlink');
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 180000);

test('a saved web bake replays its carried widget and live activity snapshots', () => {
  const root = resolve(import.meta.dir, '../..');
  const app = mkdtempSync(resolve(tmpdir(), 'exact-carried-snapshots-'));
  try {
    const source = resolve(app, 'app.contract'), bake = resolve(app, 'bake'), dist = resolve(app, 'site');
    mkdirSync(resolve(bake, 'plans'), { recursive: true });
    writeFileSync(source, `component App
  view
    text "Primary"
shape Status
  label: string
component Card
  props
    label: string
  view
    text label
component Activity
  props
    label: string
  view
    view slot="lockScreen"
      text label
    view slot="compactLeading"
      text label
    view slot="compactTrailing"
      text label
    view slot="minimal"
      text label
    view slot="expanded"
      view slot="leading"
        text label
      view slot="trailing"
        text label
      view slot="center"
        text label
      view slot="bottom"
        text label
`);
    writeFileSync(resolve(app, 'app.json'), JSON.stringify({
      app: { id: 'example.snapshots', name: 'Snapshots' },
      widgets: [{ kind: 'status', title: 'Status', description: 'Status',
        component: 'Card', props: 'Status', families: ['systemSmall'], refresh: 'refreshStatus', preview: { label: 'Ready' } }],
      live_activities: [{ kind: 'progress', component: 'Activity', state: 'Status', preview: { label: 'Ready' } }],
    }));
    for (const kind of [null, 'status', 'progress']) {
      const output = resolve(bake, kind ? `plans/${kind}.plan` : 'app.plan');
      const built = spawnSync(contractCli(),
        ['build', source, '-o', output, ...(kind ? ['--entry', kind] : [])], { cwd: root, encoding: 'utf8' });
      expect(built.status, built.stderr).toBe(0);
    }
    const plan = resolve(bake, 'app.plan'), bytes = readFileSync(plan);
    writeFileSync(resolve(bake, 'exact.json'), JSON.stringify({
      plan: { url: './app.plan', bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') },
    }));
    rmSync(source);
    for (const flags of [['--check'], []]) {
      const replay = spawnSync(process.execPath,
        ['host/web-js/build.mjs', app, '--plan', plan, '--out', dist, '--production', ...flags], { cwd: root, encoding: 'utf8' });
      expect(replay.status, replay.stdout + replay.stderr).toBe(0);
    }
    for (const name of ['status.plan', 'progress.plan']) {
      expect(readFileSync(resolve(dist, 'plans', name))).toEqual(readFileSync(resolve(bake, 'plans', name)));
    }
  } finally { rmSync(app, { recursive: true, force: true }); }
}, 60000);
