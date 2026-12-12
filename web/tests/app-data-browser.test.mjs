import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { webPublisher } from './support/browser.mjs';
import { suiteBrowser } from '../../tools/browser/launch.mjs';

test('an image-only page renders one error for a missing image after a live mount', async () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-images-'));
  const site = join(app, 'site');
  let server, page, browser;
  try {
    copyFileSync('apps/hello/app.json', join(app, 'app.json'));
    writeFileSync(join(app, 'app.ts'), 'export function load() { return "Show" }');
    writeFileSync(join(app, 'app.contract'), `component App:
  resource label = load() as shape string
  state shown = false
  state errors = ""
  action show:
    shown = true
  action failed(message: string):
    errors = errors + message + ";"
  view:
    column:
      button press=show:
        text label
      if shown:
        image "/ok.svg" alt="Present" error=failed
        image "/missing.png" alt="Missing" error=failed
      text errors testId="errors"
`);
    const build = Bun.spawnSync([webPublisher(process.env.EXACT_BIN), '--static-web', 'build', app, '--out', site]);
    expect(build.exitCode, build.stdout.toString() + build.stderr.toString()).toBe(0);
    server = Bun.serve({
      hostname: '127.0.0.1', port: 0,
      fetch(request) {
        const path = new URL(request.url).pathname;
        if (path === '/ok.svg') return new Response('<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>',
          { headers: { 'content-type': 'image/svg+xml' } });
        if (path === '/') return new Response(Bun.file(join(site, 'index.html')));
        if (path.startsWith('/assets/')) return new Response(Bun.file(join(site, path)));
        return new Response(null, { status: 404 });
      },
    });
    browser = await suiteBrowser();
    page = await browser.newPage();
    await page.goto(server.url.href);
    await page.evaluate(() => {
      window.results = [];
      for (const type of ['load', 'error']) document.addEventListener(type, e => {
        if (e.target instanceof HTMLImageElement) window.results.push([e.target.alt, type]);
      }, true);
    });
    await page.getByRole('button', { name: 'Show' }).click();
    await page.waitForFunction(() => window.results.length >= 2);
    expect(await page.evaluate(() => window.results.sort())).toEqual([['Missing', 'error'], ['Present', 'load']]);
    expect(await page.getByTestId('errors').textContent()).toBe('error;');
    expect(readFileSync(join(site, 'index.html'), 'utf8')).not.toContain('mediaErrorCode');
  } finally {
    await page?.context().close();
    await browser?.close();
    server?.stop(true);
    rmSync(app, { recursive: true, force: true });
  }
}, 30000);

const publications = process.env.EXACT_APP_DATA_PRODUCT;
for (const mode of ['release', 'development']) {
  test.skipIf(!publications)(`${mode} shows the first answer with no app call`, async () => {
    const files = new Map([
      ['/', 'index.html'], ['/answer', 'answer/index.html'], ['/404', '404.html'],
    ]);
    const requests = [];
    const site = Bun.serve({
      hostname: '127.0.0.1', port: 0,
      fetch(request) {
        const path = new URL(request.url).pathname;
        requests.push(path);
        const file = files.get(path);
        return file ? new Response(Bun.file(join(publications, mode, file)))
          : new Response(null, { status: 404 });
      },
    });
    const browser = await suiteBrowser();
    try {
      for (const javaScriptEnabled of [false, true]) {
        const page = await browser.newPage({ javaScriptEnabled });
        const errors = [];
        page.on('pageerror', error => errors.push(String(error)));
        try {
          await page.goto(new URL('answer', site.url).href);
          expect(await page.getByTestId('data-answer').textContent()).toBe('6');
          if (mode === 'release') expect(await page.locator('script').count()).toBe(0);
          await page.getByRole('link', { name: 'Quiet page' }).click();
          expect(await page.getByRole('heading').textContent()).toBe('Quiet page');
          await page.getByRole('link', { name: 'Letter count' }).click();
          expect(await page.getByTestId('data-answer').textContent()).toBe('6');
          expect(errors).toEqual([]);
        } finally { await page.context().close(); }
      }
      const documents = ['/answer', '/', '/answer', '/answer'];
      if (mode === 'release') documents.push('/', '/answer');
      expect(requests).toEqual(documents);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15000);
}

test('the published page calls a local TypeScript helper through a Contract resource', async () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-local-import-'));
  let browser, server, site;
  try {
    copyFileSync('apps/hello/app.json', join(app, 'app.json'));
    writeFileSync(join(app, 'label.ts'), 'export function label(n: number) { return "Gain " + n; }');
    writeFileSync(join(app, 'app.ts'), "import { label } from './label'; export function load(n: number) { return label(n); }");
    writeFileSync(join(app, 'app.contract'), `component App:
  state gain = 1
  resource label = load(gain) as shape string
  action raise:
    gain = gain + 1
  view:
    column:
      text label testId="label"
      button press=raise:
        text "Raise"
`);
    server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      return new Response(Bun.file(join(site, path === '/' ? 'index.html' : path)));
    }});
    browser = await suiteBrowser();
    for (const development of [false, true]) {
      site = join(app, development ? 'dev' : 'release');
      const build = Bun.spawnSync([webPublisher(process.env.EXACT_BIN), '--static-web', 'build', app, '--out', site,
        ...(development ? ['--dev'] : [])]);
      expect(build.exitCode, build.stdout.toString() + build.stderr.toString()).toBe(0);
      const page = await browser.newPage();
      try {
        await page.goto(server.url.href);
        const label = page.getByTestId('label');
        await label.filter({hasText: 'Gain 1'}).waitFor();
        await page.getByRole('button', {name: 'Raise'}).click();
        await label.filter({hasText: 'Gain 2'}).waitFor();
      } finally {
        await page.context().close();
      }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(app, {recursive: true, force: true});
  }
}, 60000);

test('app source families settle in key order and discard retired answers', async () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-keyed-app-'));
  const site = join(app, 'site');
  let server, browser, page, held = false;
  try {
    copyFileSync('apps/hello/app.json', join(app, 'app.json'));
    const fixture = readFileSync('apps/web-fixture/src3-items/app.contract', 'utf8');
    writeFileSync(join(app, 'app.contract'), fixture.slice(fixture.indexOf('component App:')));
    writeFileSync(join(app, 'app.ts'), 'export async function read(id: string) { return id + "!" }');
    const build = Bun.spawnSync([webPublisher(process.env.EXACT_BIN), '--static-web', 'build', app, '--out', site]);
    expect(build.exitCode, build.stderr.toString() + build.stdout.toString()).toBe(0);
    server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      if (path === '/') return new Response(Bun.file(join(site, 'index.html')));
      if (path.startsWith('/assets/') && path.endsWith('.mjs')) {
        const body = held ? 'export function read(id){ return new Promise(resolve => window.calls.push({id,resolve})); }'
          : Bun.file(join(site, path));
        return new Response(body, { headers: { 'Content-Type': 'text/javascript', 'Cache-Control': 'no-store' } });
      }
      return new Response(null, { status: 404 });
    } });
    browser = await suiteBrowser();
    page = await browser.newPage();
    const answers = value => page.waitForFunction(value =>
      document.querySelector('[data-testid=answers]')?.textContent === value, value);
    await page.goto(server.url.href);
    await answers('a!,b!');
    held = true;
    await page.addInitScript(() => { window.calls = []; });
    await page.reload();
    await page.waitForFunction(() => window.calls.length === 2);
    await page.getByTestId('remove').click();
    await page.getByTestId('restore').click();
    await page.waitForFunction(() => window.calls.length === 3);
    expect(await page.evaluate(() => window.calls.map(call => call.id))).toEqual(['a', 'b', 'a']);
    await page.evaluate(() => { window.calls[2].resolve('new'); window.calls[1].resolve('kept'); });
    await answers('new,kept');
    await page.evaluate(async () => { window.calls[0].resolve('stale'); await new Promise(requestAnimationFrame); });
    expect(await page.getByTestId('answers').textContent()).toBe('new,kept');
    await page.getByTestId('refresh').click();
    await page.waitForFunction(() => window.calls.length === 5);
    await page.evaluate(() => { window.calls[3].resolve(17); window.calls[4].resolve('fresh'); });
    await page.waitForFunction(() => document.querySelector('[data-testid=failed]').textContent === 'true');
    expect(await page.getByTestId('pending').textContent()).toBe('false');
    expect(await page.getByTestId('answers').textContent()).toBe('new,fresh');
  } finally {
    await page?.close();
    await browser?.close();
    server?.stop(true);
    rmSync(app, { recursive: true, force: true });
  }
}, 90000);
