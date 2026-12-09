import { hostFixtureFile } from '../web/tests/glue-fixture.mjs';
import { test, expect } from 'bun:test';
import { copyFileSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { suiteBrowser } from '../../tools/browser/launch.mjs';

test('relaunch reloads the browser document and keeps committed storage', async () => {
  const server = Bun.serve({ port: 0, fetch(request) {
    const path = new URL(request.url).pathname;
    if (path === '/commands.js') return new Response(Bun.file(new URL('./commands.js', import.meta.url)));
    if (path === '/frame-messages.js') return new Response(Bun.file(new URL('../web/frame-messages.js', import.meta.url)));
    if (path === '/navigation.js') return new Response(hostFixtureFile(new URL('../web/navigation.js', import.meta.url)), { headers: { 'content-type': 'text/javascript' } });
    if (path === '/prompt-glue.js') return new Response(Bun.file(new URL('../web/prompt-glue.js', import.meta.url)));
    if (path === '/alert-message.js') return new Response(Bun.file(new URL('../web/alert-message.js', import.meta.url)));
    if (path === '/menu-rows.js') return new Response(Bun.file(new URL('../web/menu-rows.js', import.meta.url)));
    return new Response(`<button id="restart">Restart</button><output id="state"></output>
      <script type="module">
        import { relaunch } from '/commands.js';
        const boots = Number(sessionStorage.getItem('boots') ?? 0) + 1;
        sessionStorage.setItem('boots', boots);
        document.querySelector('#state').textContent = boots + ':' + (localStorage.getItem('saved') ?? '');
        document.querySelector('#restart').onclick = () => {
          localStorage.setItem('saved', 'written before relaunch');
          relaunch(console.error)();
        };
      </script>`, { headers: { 'content-type': 'text/html' } });
  } });
  let browser;
  try {
    browser = await suiteBrowser();
    const page = await browser.newPage();
    await page.goto(server.url.href);
    await page.waitForFunction(() => document.querySelector('#state').textContent === '1:');
    await Promise.all([page.waitForEvent('load'), page.locator('#restart').click()]);
    await page.waitForFunction(() => document.querySelector('#state').textContent === '2:written before relaunch');
    expect(await page.locator('#state').textContent()).toBe('2:written before relaunch');
  } finally {
    await browser?.close();
    server.stop(true);
  }
}, 30000);

// A prompt's Return commits the field's `change` before it presses the first
// action that is not destructive, so the action reads the new value and an
// action the change enables counts; while that action is disabled Return
// presses nothing, never the next one. A field with its own `submit` (the
// runtime marks its Enter `$submit`) keeps Return, and nothing is pressed.
// The page imports the glue as a plan with a dialog does (build.mjs `dialogs.flag`).
test("a prompt's Return commits its field, then presses its action", async () => {
  const server = Bun.serve({ port: 0, fetch(request) {
    const path = new URL(request.url).pathname;
    if (path === '/commands.js') return new Response(Bun.file(new URL('./commands.js', import.meta.url)));
    if (path === '/frame-messages.js') return new Response(Bun.file(new URL('../web/frame-messages.js', import.meta.url)));
    if (path === '/navigation.js') return new Response(hostFixtureFile(new URL('../web/navigation.js', import.meta.url)), { headers: { 'content-type': 'text/javascript' } });
    if (path === '/prompt-glue.js') return new Response(Bun.file(new URL('../web/prompt-glue.js', import.meta.url)));
    if (path === '/alert-message.js') return new Response(Bun.file(new URL('../web/alert-message.js', import.meta.url)));
    if (path === '/menu-rows.js') return new Response(Bun.file(new URL('../web/menu-rows.js', import.meta.url)));
    return new Response(`<dialog role="alertdialog" open><input id="name">
        <button id="delete" data-exact-on="press" data-destructive="true">Delete</button>
        <button id="save" data-exact-on="press" disabled>Save</button>
        <button id="suggest" data-exact-on="press">Use Suggestion</button></dialog><output id="log"></output>
      <script type="module">
        import '/prompt-glue.js';
        let draft = '';
        const save = document.querySelector('#save'), log = document.querySelector('#log');
        document.querySelector('#name').addEventListener('change', e => { draft = e.target.value; save.disabled = draft === ''; });
        document.querySelector('#delete').onclick = () => { log.textContent = 'deleted'; };
        save.onclick = () => { log.textContent = 'saved ' + draft; };
        document.querySelector('#suggest').onclick = () => { log.textContent = 'suggested'; };
      </script>`, { headers: { 'content-type': 'text/html' } });
  } });
  let browser;
  try {
    browser = await suiteBrowser();
    const page = await browser.newPage();
    await page.goto(server.url.href);
    // Return queues the action on a zero-delay timer. Read after a timer
    // queued behind it, including when checking that no action ran.
    const log = () => page.evaluate(() => new Promise(resolve =>
      setTimeout(() => resolve(document.querySelector('#log').textContent))));
    await page.locator('#name').press('Enter');
    expect(await log()).toBe('');
    await page.locator('#name').fill('Kick');
    await page.locator('#name').press('Enter');
    expect(await log()).toBe('saved Kick');
    await page.evaluate(() => {
      const log = document.querySelector('#log');
      log.textContent = '';
      document.querySelector('#name').addEventListener('keydown', e => { if (e.key === 'Enter') { e.$submit = true; log.textContent = 'submitted'; } });
    });
    await page.locator('#name').press('Enter');
    expect(await log()).toBe('submitted');
    // A `change` that closes the prompt: its Save, still mounted, is not pressed.
    await page.evaluate(() => {
      const dialog = document.querySelector('dialog'), name = document.querySelector('#name');
      name.replaceWith(name.cloneNode());
      document.querySelector('#log').textContent = '';
      document.querySelector('#name').addEventListener('change', () => dialog.close());
    });
    await page.locator('#name').fill('Snare');
    await page.locator('#name').press('Enter');
    expect(await log()).toBe('');
  } finally {
    await browser?.close();
    server.stop(true);
  }
}, 30000);

// `openURL` hands the browser a scheme app.json's `open_url` declares (`exact.openSchemes`), whatever the case it is
// written in; an undeclared scheme, and one that runs or reads content even if declared, is refused, its journal line
// naming only the scheme; under the agent
// a declared one is journaled, not opened. `change` at a named element hears which.
test('openURL opens a declared scheme, refuses the rest, and journals under the agent', async () => {
  const server = Bun.serve({ port: 0, fetch(request) {
    const path = new URL(request.url).pathname;
    for (const [name, file] of [['commands.js', './commands.js'], ['frame-messages.js', '../web/frame-messages.js'], ['navigation.js', '../web/navigation.js'], ['prompt-glue.js', '../web/prompt-glue.js'], ['alert-message.js', '../web/alert-message.js'], ['menu-rows.js', '../web/menu-rows.js']]) {
      if (path === `/${name}`) return new Response(hostFixtureFile(new URL(file, import.meta.url)), { headers: { 'content-type': 'text/javascript' } });
    }
    return new Response(`<script type="module">
        import { openURL } from '/commands.js';
        globalThis.exact = { openSchemes: ['vscode', 'javascript'] };
        const opened = [], said = [];
        window.open = (url) => { opened.push(url); };
        const page = openURL(line => said.push(line), () => false), agent = openURL(line => said.push(line), () => true);
        for (const url of ['vscode://vscode-remote/ssh-remote+devbox/p', 'VSCode://file/a', 'zed://ssh/devbox/p', 'javascript:alert(1)']) page(url);
        agent('vscode://file/b');
        const asked = document.body.appendChild(document.createElement('div')), heard = [];
        asked.id = 'asked';
        asked.addEventListener('change', e => heard.push(e.detail));
        page('https://example.com/', 'asked');
        page('zed://ssh/devbox/p', 'asked');
        page('https://example.com/', 'absent');
        for (const url of ['unknown:/route?token=private', '/route?token=private']) page(url);
        await new Promise(r => setTimeout(r));
        globalThis.result = { opened, said, heard };
      </script>`, { headers: { 'content-type': 'text/html' } });
  } });
  let browser;
  try {
    browser = await suiteBrowser();
    const page = await browser.newPage();
    await page.goto(server.url.href);
    await page.waitForFunction(() => globalThis.result);
    const { opened, said, heard } = await page.evaluate(() => globalThis.result);
    expect(opened).toEqual(['vscode://vscode-remote/ssh-remote+devbox/p', 'vscode://file/a', 'https://example.com/', 'https://example.com/']);
    expect(heard).toEqual(['opened', 'failed']);
    expect(said).toHaveLength(6);
    expect(said[0]).toStartWith('openURL refused: zed: is not');
    expect(said[1]).toStartWith('openURL refused: javascript: is not');
    expect(said[2]).toBe('openURL vscode: vscode://file/b (journaled, not opened under the agent)');
    // A refusal names the scheme alone: a query can carry a token.
    expect(said[4]).toStartWith('openURL refused: unknown: is not');
    expect(said[5]).toStartWith('openURL refused: a URL with no scheme is not');
    expect(said.filter(line => line.includes('private'))).toEqual([]);
  } finally {
    await browser?.close();
    server.stop(true);
  }
}, 30000);

// A page cannot open the browser's developer tools (LLP 1020.002 D11): `openDevTools(id)` is refused in the journal.
test('openDevTools is refused on the web', async () => {
  const server = Bun.serve({ port: 0, fetch(request) {
    const path = new URL(request.url).pathname;
    for (const [name, file] of [['commands.js', './commands.js'], ['frame-messages.js', '../web/frame-messages.js'], ['navigation.js', '../web/navigation.js'], ['prompt-glue.js', '../web/prompt-glue.js'], ['alert-message.js', '../web/alert-message.js'], ['menu-rows.js', '../web/menu-rows.js']]) {
      if (path === `/${name}`) return new Response(hostFixtureFile(new URL(file, import.meta.url)), { headers: { 'content-type': 'text/javascript' } });
    }
    return new Response(`<iframe id="tab"></iframe><script type="module">
        import { openDevTools } from '/commands.js';
        const said = [];
        openDevTools(line => said.push(line))('tab');
        globalThis.result = said;
      </script>`, { headers: { 'content-type': 'text/html' } });
  } });
  let browser;
  try {
    browser = await suiteBrowser();
    const page = await browser.newPage();
    await page.goto(server.url.href);
    await page.waitForFunction(() => globalThis.result);
    expect(await page.evaluate(() => globalThis.result)).toEqual([`openDevTools("tab") refused: a page cannot open the browser's developer tools; open them from the browser's menu`]);
  } finally {
    await browser?.close();
    server.stop(true);
  }
}, 30000);

// The trace commands are the Apple hosts': the JS target refuses both in the journal, as the wasm host does.
test('the trace commands are refused in the journal', async () => {
  const server = Bun.serve({ port: 0, fetch(request) {
    const path = new URL(request.url).pathname;
    for (const [name, file] of [['commands.js', './commands.js'], ['frame-messages.js', '../web/frame-messages.js'], ['navigation.js', '../web/navigation.js'], ['prompt-glue.js', '../web/prompt-glue.js'], ['alert-message.js', '../web/alert-message.js'], ['menu-rows.js', '../web/menu-rows.js']]) {
      if (path === `/${name}`) return new Response(hostFixtureFile(new URL(file, import.meta.url)), { headers: { 'content-type': 'text/javascript' } });
    }
    return new Response(`<script type="module">
        import { startTrace_EXPERIMENTAL, stopTrace_EXPERIMENTAL } from '/commands.js';
        const said = [], say = line => said.push(line);
        startTrace_EXPERIMENTAL(say)();
        stopTrace_EXPERIMENTAL(say)(7500);
        globalThis.result = said;
      </script>`, { headers: { 'content-type': 'text/html' } });
  } });
  let browser;
  try {
    browser = await suiteBrowser();
    const page = await browser.newPage();
    await page.goto(server.url.href);
    await page.waitForFunction(() => globalThis.result);
    expect(await page.evaluate(() => globalThis.result)).toEqual([
      "startTrace_EXPERIMENTAL refused: the web host does not record traces; use the browser's performance panel",
      "stopTrace_EXPERIMENTAL refused: the web host does not record traces; use the browser's performance panel",
    ]);
  } finally {
    await browser?.close();
    server.stop(true);
  }
}, 30000);

// A refused `openURL` journals the URL's scheme and none of its path or query, which can carry a token: the shipped
// commands.js, beside the web host's own `declaredScheme` with `javascript` declared (refused all the same), without a
// browser. `named` is each journal line's subject.
const refusedURLs = [
  ['unknown:/route?token=private', 'unknown:'],
  ['JavaScript:alert("private")', 'javascript:'],
  [' javascript:alert("private")', 'javascript:'],
  ['unknown:\0private', 'unknown:'],
  ['javascript:/a\u0007private', 'javascript:'],
  ['/route?token=private', 'a URL with no scheme'],
  ['not a url: private', 'a URL with no scheme'],
  ['1x:private', 'a URL with no scheme'],
  // Leading C0 controls and spaces go, as the URL parser strips them; a scheme is named in at most 64 characters.
  [' \t\n\u0001unknown:/private', 'unknown:'],
  [`${'a'.repeat(64)}:private`, `${'a'.repeat(64)}:`],
  [`${'a'.repeat(65)}:private`, 'a URL whose scheme is longer than 64 characters'],
  [`${'x'.repeat(4 << 20)}:private`, 'a URL whose scheme is longer than 64 characters'],
];
/** The journal lines `commands.js` (the file at `source`) writes for each refused URL. */
async function refusalLines(source) {
  const dir = mkdtempSync(join(tmpdir(), 'exact-commands-'));
  try {
    copyFileSync(source, join(dir, 'commands.js'));
    writeFileSync(join(dir, 'navigation.js'), ['popoverCommand', 'appRootFontSize', 'liveById', 'setFieldSelection', 'setFieldRangeText']
      .map(name => `export const ${name} = () => null;\n`).join('')
      + `export { declaredScheme } from ${JSON.stringify(new URL('../web/navigation/urls.js', import.meta.url).pathname)};\n`);
    const { openURL } = await import(join(dir, 'commands.js'));
    const said = [], opened = [], was = [globalThis.open, globalThis.exact];
    globalThis.open = url => opened.push(url);
    globalThis.exact = { openSchemes: ['javascript'] };
    try { for (const [url] of refusedURLs) openURL(line => said.push(line), () => false)(url); }
    finally { [globalThis.open, globalThis.exact] = was; }
    return { said, opened };
  } finally { rmSync(dir, { recursive: true, force: true }); }
}
/** Each refused URL whose journal line names it otherwise than by its scheme alone (each up to its first 80 characters). */
const misnamed = ({ said, opened }) => opened.length ? ['opened: ' + opened] : refusedURLs.filter(([, named], i) =>
  !said[i]?.startsWith(`openURL refused: ${named} is not`) || said[i].includes('private') || said[i].length > 300).map(([url]) => url.slice(0, 80));

test('a refused openURL journals its scheme and none of the URL', async () => {
  const lines = await refusalLines(new URL('./commands.js', import.meta.url).pathname);
  expect(lines.said).toHaveLength(refusedURLs.length);
  expect(misnamed(lines)).toEqual([]);
});

// The seed: the refusal as it was, the first 80 characters of the URL quoted, which the check above refuses.
test('seeded: a refusal quoting the URL is refused', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'exact-commands-seed-'));
  try {
    const source = await Bun.file(new URL('./commands.js', import.meta.url)).text();
    const line = /else say\(`openURL refused: \$\{.*\} is not an absolute/g;
    expect(source.match(line)).toHaveLength(1);
    const seeded = source.replace(line, 'else say(`openURL refused: ${JSON.stringify(String(u).slice(0, 80))} is not an absolute');
    writeFileSync(join(dir, 'commands.js'), seeded);
    expect(misnamed(await refusalLines(join(dir, 'commands.js')))).toHaveLength(refusedURLs.length);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

// The seed: the scheme named as it was, after `trim()` and unbounded, which the check above refuses for the leading
// control character and the schemes over 64 characters.
test('seeded: an unbounded scheme naming is refused', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'exact-commands-seed-'));
  try {
    const source = await Bun.file(new URL('./commands.js', import.meta.url)).text();
    const line = /else say\(`openURL refused: \$\{.*\} is not an absolute/g;
    expect(source.match(line)).toHaveLength(1);
    const seeded = source.replace(line, 'else say(`openURL refused: ${/^[a-z][a-z0-9+.-]*:/i.exec(String(u).trim())?.[0].toLowerCase() ?? "a URL with no scheme"} is not an absolute');
    writeFileSync(join(dir, 'commands.js'), seeded);
    expect(misnamed(await refusalLines(join(dir, 'commands.js')))).toEqual([' \t\n\u0001unknown:/private', 'a'.repeat(65) + ':private', 'x'.repeat(80)]);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
