import { test, expect, spyOn } from 'bun:test';
import { createServer } from 'node:net';
import { createServer as httpServer } from 'node:http';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { readManifest } from './app.mjs';
import { backendPreflight } from './agent-test.mjs';
import { failedTests } from '../../host/web-js/conform-steps.mjs';
import { serveBuildTree } from '../../host/web/serve.mjs';
import { suiteBrowser } from './launch.mjs';

const closedTarget = 'Target page, context or browser has been closed';

test('manifest schema accepts legacy scope and a complete PKCE selection', () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-auth-schema-'));
  const fixture = resolve(import.meta.dir, '../../contract/tests/fixtures/account');
  const { auth: pkce } = JSON.parse(readFileSync(resolve(fixture, 'app.json')));
  const cases = JSON.parse(readFileSync(resolve(fixture, 'pkce-cases.json')));
  const read = auth => {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Auth', app: { id: 'test.exact.auth', name: 'Auth' }, auth }));
    return readManifest(dir, 'auth').auth;
  };
  try {
    expect(read({ scope: 'atproto' })).toEqual({ scope: 'atproto' });
    expect(read(pkce)).toEqual(pkce);
    expect(() => read({ ...pkce, scope: 'atproto' })).toThrow('auth.scope');
    expect(() => read({ ...pkce, callback: undefined })).toThrow('auth:');
    for (const [field, valid, value] of cases) {
      const keys = field === 'endpoint' ? ['issuer', 'authorizationEndpoint', 'tokenEndpoint'] : [field];
      for (const key of keys) {
        const check = () => read({ ...pkce, [key]: value });
        if (valid) expect(check()[key]).toEqual(value);
        else expect(check).toThrow(`auth.${key}`);
      }
    }
    for (const value of ['https:/oauth', 'ftp:/oauth', 'wss:/oauth', 'mailto:/oauth', 'javascript:/oauth', 'app://oauth', 'app:/', 'app:/oauth#fragment', 'app:/oauth\n']) {
      expect(() => read({ ...pkce, callback: value })).toThrow('auth.callback');
    }
    for (const value of ['', '..', 'a/b', 'a\\b', 'Uppercase', 'exact.presence.token', 'a'.repeat(65)]) {
      expect(() => read({ ...pkce, secret: value })).toThrow('auth.secret');
    }
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('an unavailable optional backend is a note and a required Snapback backend refuses with a fix', async () => {
  const dist = mkdtempSync(resolve(tmpdir(), 'exact-backend-'));
  const server = createServer().listen(0, '127.0.0.1');
  await new Promise(ok => server.once('listening', ok));
  const origin = `http://127.0.0.1:${server.address().port}`;
  await new Promise(ok => server.close(ok));
  try {
    mkdirSync(resolve(dist, '.gen'));
    writeFileSync(resolve(dist, '.gen/admission-data.js'), `export const grants = ${JSON.stringify([`net.fetch ${origin}/api`])};`);
    const notes = [];
    await backendPreflight({ manifest: {} }, dist, line => notes.push(line));
    expect(notes).toEqual([`note: no backend at ${origin} (source: built net.fetch grant): nothing listens there (a built net.fetch grant); a test that loads from it fails`]);
    await expect(backendPreflight({ manifest: { typescript: { sources: { snapback4: './client' } } } }, dist))
      .rejects.toThrow('Start the local server declared by app.json commands.server');
  } finally { rmSync(dist, { recursive: true, force: true }); }
});

test('the browser test entry reports a failing app test by name, detail and final counts', async () => {
  const root = resolve(import.meta.dir, '../..'), dir = mkdtempSync(resolve(root, 'target/browser-results-')), dist = resolve(dir, 'dist');
  let server;
  try {
    writeFileSync(resolve(dir, 'app.json'), JSON.stringify({ name: 'Results', app: { id: 'test.exact.results', name: 'Results' }, rust: false }));
    writeFileSync(resolve(dir, 'app.contract'), 'component App\n  view\n    text "hello" testId="greeting"\n');
    const file = resolve(dir, 'app.test.contract');
    writeFileSync(file, 'test "reports the wrong greeting"\n  expect text "greeting" == "wrong"\n');
    const built = spawnSync(process.execPath, ['host/web/build.mjs', 'results'], { cwd: root, env: { ...process.env, EXACT_APP_DIR: dir, EXACT_WEB_DIST: dist }, encoding: 'utf8' });
    expect(built.status, built.stdout + built.stderr).toBe(0);
    server = httpServer((req, res) => serveBuildTree(dist, req, res));
    await new Promise(ok => server.listen(0, '127.0.0.1', ok));
    const child = Bun.spawn([process.execPath, 'tools/browser/test.mjs', 'web', '--app', 'results', '--url', `http://127.0.0.1:${server.address().port}`, '--test', file], {
      cwd: root, env: { ...process.env, EXACT_APP_DIR: dir }, stdout: 'pipe', stderr: 'pipe',
    });
    const [stdout, stderr, status] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
    expect(status, stdout + stderr).toBe(1);
    expect(stdout, stderr).toContain('test "reports the wrong greeting": FAIL');
    expect(stdout).toContain('0 passed, 1 failed, 0 skipped');
    const failures = failedTests(stdout);
    expect(failures).toHaveLength(1);
    expect(failures[0]).toContain('reports the wrong greeting');
    expect(failures[0]).toContain('wrong');
    expect(failures[0]).toContain('hello');
  } finally {
    if (server) await new Promise(ok => server.close(ok));
    rmSync(dir, { recursive: true, force: true });
  }
}, 60000);

for (const engine of ['chromium', ...(process.platform === 'darwin' ? ['webkit'] : [])]) {
  for (const method of ['newContext', 'newPage']) {
    test(`${engine} ${method} recovers after the shared browser exits`, async () => {
      const suite = await suiteBrowser(engine);
      const original = suite.browser;
      const stderr = spyOn(console, 'error').mockImplementation(() => {});
      try {
        const context = await suite.newContext();
        const page = await context.newPage();
        await page.setContent('<h1>First page</h1>');
        expect(await page.locator('h1').textContent()).toBe('First page');
        await page.close();
        await expect(page.evaluate(() => document.title)).rejects.toThrow(closedTarget);
        expect(original.isConnected()).toBe(true);
        expect(stderr).not.toHaveBeenCalled();

        let opened;
        if (method === 'newPage') {
          const pending = await original.newContext();
          spyOn(original, 'newContext').mockResolvedValueOnce(pending);
          const rejected = Promise.withResolvers();
          spyOn(pending, 'newPage').mockImplementationOnce(async () => {
            rejected.resolve();
            throw new Error(closedTarget);
          });
          const opening = suite.newPage();
          await rejected.promise;
          await Bun.sleep(0);
          const callsBeforeDisconnect = stderr.mock.calls.length;
          expect(original.isConnected()).toBe(true);
          await original.close();
          opened = await opening;
          expect(callsBeforeDisconnect).toBe(0);
        } else {
          await original.close();
          expect(original.isConnected()).toBe(false);
          opened = await suite.newContext();
        }
        const recovered = method === 'newPage' ? opened : await opened.newPage();
        await recovered.setContent('<h1>Replacement page</h1>');
        expect(await recovered.locator('h1').textContent()).toBe('Replacement page');
        expect(suite.browser).not.toBe(original);
        expect(suite.browser).toBe(recovered.context().browser());
        const other = await suiteBrowser(engine);
        expect(other.browser).toBe(suite.browser);
        expect(stderr.mock.calls).toEqual([[`Playwright ${engine}: the shared browser exited; retrying on a new browser`]]);
        await suite.close();
        expect(recovered.isClosed()).toBe(true);
        expect(other.browser.isConnected()).toBe(true);
      } finally {
        stderr.mockRestore();
        await suite.close();
        await suite.browser.close();
      }
    });
  }
}

test('a closed target on a connected browser keeps the shared browser', async () => {
  const suite = await suiteBrowser();
  const browser = suite.browser;
  const context = await browser.newContext();
  const failure = new Error(`browserContext.newPage: ${closedTarget}`);
  spyOn(browser, 'newContext').mockResolvedValueOnce(context);
  spyOn(context, 'newPage').mockRejectedValueOnce(failure);
  const stderr = spyOn(console, 'error').mockImplementation(() => {});
  try {
    const result = await suite.newPage().then(page => ({ page }), error => ({ error }));
    const later = await suiteBrowser();
    try {
      expect(result.error).toBe(failure);
      expect(stderr).not.toHaveBeenCalled();
      expect(later.browser).toBe(browser);
      expect((await later.newPage()).context().browser()).toBe(browser);
    } finally {
      await later.close();
    }
  } finally {
    stderr.mockRestore();
    await suite.close();
    await suite.browser.close();
    await browser.close();
  }
});

test('the style selection probe closes its replacement browser', () => {
  const root = resolve(import.meta.dir, '../..');
  const source = readFileSync(resolve(root, 'session/tests/style_selection.rs'), 'utf8');
  const probes = [...source.matchAll(/\.args\(\["-e", r#"([\s\S]*?)"#\]\)/g)];
  expect(probes).toHaveLength(1);
  const dir = mkdtempSync(resolve(tmpdir(), 'style-selection-probe-'));
  try {
    const pages = [4, 8].map(gap => {
      const path = resolve(dir, `${gap}.html`);
      writeFileSync(path, `<div data-testid="mode" style="row-gap:${gap}px"></div>
        <button data-testid="flip" onclick="const style = document.querySelector('div').style;
          style.rowGap = style.rowGap === '4px' ? '8px' : '4px'">Flip</button>`);
      return path;
    });
    const result = spawnSync(process.execPath, ['-e', `
      import { chromium } from 'playwright-core';
      const launched = [];
      const launch = chromium.launch.bind(chromium);
      chromium.launch = async options => {
        const browser = await launch(options);
        launched.push(browser);
        if (launched.length === 1) {
          const newContext = browser.newContext.bind(browser);
          browser.newContext = async options => {
            await browser.close();
            return newContext(options);
          };
        }
        return browser;
      };
      ${probes[0][1]}
      const replacementClosed = launched.length === 2 && !launched[1].isConnected();
      await Promise.all(launched.map(browser => browser.close()));
      if (!replacementClosed) throw new Error('the style probe must close its replacement browser');
    `, ...pages], { cwd: root, encoding: 'utf8', timeout: 15000 });
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toEqual(['4px', '4px', '8px', '8px', '4px']);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('chromium retries a closed target once and throws the second failure', async () => {
  const suite = await suiteBrowser();
  const original = suite.browser;
  const stderr = spyOn(console, 'error').mockImplementation(() => {});
  let replacement;
  try {
    await expect(suite.newContext({ viewport: { width: 'wide', height: 480 } })).rejects.toThrow('viewport.width: expected integer');
    expect(stderr).not.toHaveBeenCalled();
    expect(suite.browser).toBe(original);

    await original.close();
    replacement = await suiteBrowser();
    const secondFailure = new Error(`${closedTarget}\nReplacement failed`);
    const open = spyOn(replacement.browser, 'newContext').mockRejectedValueOnce(secondFailure);
    await expect(suite.newContext()).rejects.toBe(secondFailure);
    expect(open).toHaveBeenCalledTimes(1);
    expect(stderr).toHaveBeenCalledTimes(1);
    expect(suite.browser).toBe(original);
  } finally {
    stderr.mockRestore();
    await suite.close();
    await suite.browser.close();
    await replacement?.browser.close();
  }
});
