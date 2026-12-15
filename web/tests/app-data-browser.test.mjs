import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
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
    const source = fixture.slice(fixture.indexOf('component App:'));
    writeFileSync(join(app, 'app.contract'), source
      .replace('  view:', `  state block = false
  action blockResult:
    block = true
    refresh answers
  action recover:
    block = false
    retry answers
  view:`)
      .replace('text answer testId=',
        'text answer width=(100 / (answer == "refuse" || (block && !pending(answers)) ? 0 : 1)) testId=')
      .replace('    column:', `    column:
      button "Block" press=blockResult testId="block"
      button "Retry" press=recover testId="retry"`));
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
    await page.getByTestId('refresh').click();
    await page.waitForFunction(() => window.calls.length === 7);
    await page.evaluate(() => { window.calls[5].resolve('refuse'); window.calls[6].resolve('next'); });
    await answers('new,next');
    expect(await page.getByTestId('pending').textContent()).toBe('false');
    expect(await page.getByTestId('failed').textContent()).toBe('true');
    await page.getByTestId('refresh').click();
    await page.waitForFunction(() => window.calls.length === 9);
    await page.evaluate(() => { window.calls[7].resolve('retried'); window.calls[8].resolve('done'); });
    await answers('retried,done');
    expect(await page.getByTestId('failed').textContent()).toBe('false');

    await page.getByTestId('block').click();
    await page.waitForFunction(() => window.calls.length === 11);
    await page.evaluate(async () => {
      window.calls[9].resolve('kept');
      window.calls[10].resolve('blocked');
      await new Promise(requestAnimationFrame);
    });
    await answers('kept,done');
    await page.getByTestId('retry').click();
    await page.evaluate(() => new Promise(requestAnimationFrame));
    expect(await page.evaluate(() => window.calls.slice(11).map(call => call.id))).toEqual(['a', 'b']);
  } finally {
    await page?.close();
    await browser?.close();
    server?.stop(true);
    rmSync(app, { recursive: true, force: true });
  }
}, 90000);

test('pure TypeScript mutation replies use Contract shapes, rollback and continuations', async () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-app-mutation-'));
  let browser, server, site;
  try {
    copyFileSync('apps/hello/app.json', join(app, 'app.json'));
    writeFileSync(join(app, 'app.ts'), `export function label(n: number) { return "hello " + n }
export async function store(item: { text: string }) {
  if (item.text === "invalid") return { text: 7 };
  if (item.text === "throw") throw Error("declined");
  return { text: item.text + " saved" };
}`);
    writeFileSync(join(app, 'app.contract'), `type Note = {
  text: string,
}
source publish(text: string) -> Note:
  url "https://feed.example/publish"
  method "POST"
  body json
component App:
  state choice = "café"
  state landed = 0
  resource greeting = label(landed) as shape string
  mutation saved as shape Note queue refreshes greeting then received
  action received:
    landed = landed + 1
  action edit(value: string):
    choice = value
  action save:
    send saved = store(Note(text=choice))
  action upload:
    send saved = publish(choice)
  action pair:
    send saved = store(Note(text="first"))
    send saved = store(Note(text="last"))
  action refuse:
    send saved = store(Note(text=choice))
    landed = 1 / 0
  view:
    column:
      input aria-label="Choice" value=choice input=edit
      button "Save" press=save
      button "Refuse" press=refuse
      button "Save pair" press=pair
      button "Publish" press=upload
      text greeting testId="greeting"
      text (match saved { case some(n) => n.text, case none => "empty" }) testId="reply"
      match failure(saved):
        some(f):
          text f.code testId="failure"
        none:
          text "ok" testId="failure"
`);
    browser = await suiteBrowser();
    server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      return new Response(Bun.file(join(site, path === '/' ? 'index.html' : path)));
    }});
    for (const development of [false, true]) {
      site = join(app, development ? 'dev' : 'release');
      const build = Bun.spawnSync([webPublisher(process.env.EXACT_BIN), '--static-web', 'build', app, '--out', site,
        ...(development ? ['--dev'] : [])]);
      expect(build.exitCode, build.stdout.toString() + build.stderr.toString()).toBe(0);
      const page = await browser.newPage();
      try {
        const posted = [];
        await page.route('https://feed.example/publish', async route => {
          posted.push(route.request().postDataJSON());
          await route.fulfill({json: {text: 'published'}});
        });
        await page.goto(server.url.href);
        const greeting = page.getByTestId('greeting');
        const choice = page.getByLabel('Choice');
        const save = page.getByRole('button', { name: 'Save', exact: true });
        await greeting.filter({ hasText: 'hello 0' }).waitFor();
        await page.getByRole('button', { name: 'Refuse' }).click();
        await save.click();
        await greeting.filter({ hasText: 'hello 1' }).waitFor();
        expect(await page.getByTestId('reply').textContent()).toBe('café saved');
        for (const [value, code] of [['invalid', 'shape'], ['throw', 'error']]) {
          await choice.fill(value);
          await save.click();
          await page.getByTestId('failure').filter({ hasText: code }).waitFor();
          expect(await greeting.textContent()).toBe('hello 1');
          expect(await page.getByTestId('reply').textContent()).toBe('café saved');
        }
        await page.getByRole('button', {name: 'Save pair'}).click();
        await greeting.filter({hasText: 'hello 3'}).waitFor();
        expect(await page.getByTestId('reply').textContent()).toBe('last saved');
        await page.getByRole('button', {name: 'Publish'}).click();
        await greeting.filter({hasText: 'hello 4'}).waitFor();
        expect(await page.getByTestId('reply').textContent()).toBe('published');
        expect(posted).toEqual([{text: 'throw'}]);
      } finally { await page.close(); }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(app, { recursive: true, force: true });
  }
}, 30000);

test('a mutation-only page drops superseded and retired TypeScript replies', async () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-app-mutation-lifetime-'));
  let browser, server, site;
  try {
    copyFileSync('apps/hello/app.json', join(app, 'app.json'));
    writeFileSync(join(app, 'app.ts'), 'export function resolveText(text: string) { return text }');
    writeFileSync(join(app, 'app.contract'), `component App:
  state sends = 0
  mutation saved as shape string
  action save:
    send saved = resolveText(sends.toString())
    sends = sends + 1
  action refuse:
    send saved = resolveText("refused")
    sends = 1 / 0
  view:
    column:
      button "Save" press=save
      button "Refuse" press=refuse
      text (match saved { case some(s) => s, case none => "empty" }) testId="reply"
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
        // Hold each reply at the ES module boundary so cancellation and retirement have a fixed order.
        await page.route('**/assets/*.mjs', route => route.fulfill({
          contentType: 'text/javascript',
          body: 'export function resolveText(value){ return new Promise(resolve => globalThis.calls.push({value,resolve})) }',
        }));
        await page.goto(server.url.href);
        await page.evaluate(() => { globalThis.calls = []; });
        const save = page.getByRole('button', {name: 'Save'});
        const reply = page.getByTestId('reply');
        await page.getByRole('button', {name: 'Refuse'}).click();
        for (const count of [1, 2]) {
          await save.click();
          await page.waitForFunction(n => calls.length === n, count);
        }
        expect(await page.evaluate(() => calls.map(call => call.value))).toEqual(['0', '1']);
        await page.evaluate(() => calls[1].resolve('newest'));
        await reply.filter({hasText: 'newest'}).waitFor();
        await page.evaluate(() => calls[0].resolve('superseded'));
        await save.click();
        await page.waitForFunction(() => calls.length === 3);
        expect(await reply.textContent()).toBe('newest');
        await page.evaluate(() => {
          dispatchEvent(new PageTransitionEvent('pagehide', {persisted: false}));
          calls[2].resolve('retired');
          return new Promise(resolve => requestAnimationFrame(resolve));
        });
        expect(await reply.textContent()).toBe('newest');
      } finally { await page.close(); }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(app, {recursive: true, force: true});
  }
}, 30000);

test('a typed package write continues only on a valid receipt and refreshes the saved value', async () => {
  const app = mkdtempSync(join(tmpdir(), 'exact-notes-'));
  const site = join(app, 'site');
  let browser, server;
  try {
    const name = '@fixture/notes';
    const pkg = join(app, 'node_modules', name);
    mkdirSync(join(pkg, 'web'), { recursive: true });
    writeFileSync(join(pkg, 'package.json'), JSON.stringify({
      name, version: '1.0.0', exports: { '.': './exact.json', './web': './web/exact.json' },
    }));
    writeFileSync(join(pkg, 'exact.json'), JSON.stringify({
      name, version: '1.0.0', kind: 'interface', names: [
        { source: 'readNote', answers: 'string', substitute: { default: '' } },
        { send: 'writeNote', options: { title: 'string' }, answers: 'bool', permission: 'none', substitute: { default: true } },
      ],
    }));
    writeFileSync(join(pkg, 'web/exact.json'), JSON.stringify({
      kind: 'implementation', implements: name + '@^1.0', platform: 'web',
      targets: ['web'], sources: { javascript: ['index.js'] },
    }));
    writeFileSync(join(pkg, 'web/index.js'), `export function implementation() {
  let note = 'original', attempts = 0;
  return {
    readNote: () => note,
    async writeNote({title}) {
      if (++attempts === 1) return {error: 'offline'};
      if (attempts === 2) return 'invalid';
      note = title;
      return true;
    },
  };
}`);
    writeFileSync(join(app, 'app.json'), JSON.stringify({ app: { id: 'dev.example.notes', name: 'Notes' }, packages: [name] }));
    writeFileSync(join(app, 'app.ts'), 'export function label() { return "local ready"; }');
    writeFileSync(join(app, 'app.contract'), `use readNote, writeNote from "@fixture/notes"
component App:
  resource note = readNote() as shape string
  resource local = label() as shape string
  mutation receipt as shape bool refreshes note then saved
  state saves = 0
  action saved:
    saves = saves + 1
  action edit:
    send receipt = writeNote(title="updated")
  view:
    column:
      text (failed(note) ? "package offline" : note) testId="package"
      text (failed(local) ? "local offline" : local) testId="local"
      text saves testId="saves"
      match failure(receipt):
        some(f):
          text f.code
        none:
          text "ok"
      button "Save" press=edit
`);
    const build = Bun.spawnSync([webPublisher(process.env.EXACT_BIN), '--static-web', 'build', app, '--out', site]);
    expect(build.exitCode, build.stdout.toString() + build.stderr.toString()).toBe(0);
    server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
      const path = new URL(request.url).pathname;
      return new Response(Bun.file(join(site, path === '/' ? 'index.html' : path)));
    }});
    browser = await suiteBrowser();
    const page = await browser.newPage();
    await page.goto(server.url.href);
    await page.getByText('original').waitFor();
    for (const answer of ['error', 'shape', 'updated']) {
      await page.getByRole('button', { name: 'Save' }).click();
      await page.getByText(answer, { exact: true }).waitFor();
      expect(await page.getByTestId('saves').textContent()).toBe(answer === 'updated' ? '1' : '0');
    }
    await page.context().close();
    for (const [blocked, independent, initial, dependent, failed] of [
      ['**/exact-modules.mjs', 'local', 'local ready', 'package', 'package offline'],
      ['**/exact-pkg/*.mjs', 'local', 'local ready', 'package', 'package offline'],
      ['**/assets/app.*.mjs', 'package', 'original', 'local', 'local offline'],
    ]) {
      const view = await browser.newPage();
      const pageErrors = [];
      view.on('pageerror', error => pageErrors.push(error.message));
      try {
        const intercepted = Promise.withResolvers(), release = Promise.withResolvers();
        await view.route(blocked, async route => {
          intercepted.resolve();
          await release.promise;
          await route.abort();
        });
        await view.goto(server.url.href, { waitUntil: 'commit' });
        try {
          await intercepted.promise;
          await view.getByTestId(independent).filter({hasText:initial}).waitFor({timeout:2000});
        } finally { release.resolve(); }
        await view.getByTestId(dependent).filter({hasText:failed}).waitFor({timeout:2000});
        await view.getByRole('button', {name:'Save'}).click();
        await view.getByText('error', {exact:true}).waitFor();
        if (independent === 'package') {
          for (const expected of ['shape', 'updated']) {
            await view.getByRole('button', {name:'Save'}).click();
            await view.getByText(expected, {exact:true}).waitFor();
          }
          expect(await view.getByTestId('saves').textContent()).toBe('1');
        } else {
          expect(await view.getByTestId('saves').textContent()).toBe('0');
          expect(await view.getByTestId('local').textContent()).toBe('local ready');
        }
        expect(pageErrors).toEqual([]);
      } finally { await view.context().close(); }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(app, { recursive: true, force: true });
  }
}, 30000);
