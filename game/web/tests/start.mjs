import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname } from 'node:path';
import { startEarly } from '../build.mjs';
import { heldDraw } from './page.mjs';

// A page's start as its HTML and its host make it (`startEarly` in build.mjs, `open` in host.mjs), on a delivery's
// host and worker under other HTML: where the early worker comes from and which one `open` takes, what a policy
// leaves of the early start, and what a start that fails, or is never asked for, leaves running.
export const POLICY = "script-src 'self'";
const canvas = '<canvas tabindex="0" style="width:64px;height:64px"></canvas>';
const opens = from => `import { open } from '${from}'; const reported = window.reported = [];
window.game = open(document.querySelector('canvas'), { held: true, onError: message => reported.push(message) }).then(() => 'started', error => String(error));`;
const page = (title, head, body) => `<!doctype html><html lang="en"><meta charset="utf-8">${head}<title>${title}</title>${canvas}${body}</html>`;
const inline = from => `<script type="module">${opens(from)}</script>`;
const pages = {
  // A base after the charset: the early worker and the host resolve against it.
  'based/index.html': page('based', '<base href="../">', inline('./host.mjs')),
  // No base, and a host from the directory above: the early worker is this directory's, which the host does not run.
  'elsewhere/index.html': page('elsewhere', '', inline('../host.mjs')),
  // A policy that forbids inline scripts, in the head or in the response (`startServed`): `open` starts.
  'policed-meta.html': page('policed', `<meta http-equiv="Content-Security-Policy" content="${POLICY}">`, '<script type="module" src="./policed.mjs"></script>'),
  'policed-header.html': page('policed', '', '<script type="module" src="./policed.mjs"></script>'),
  // A worker that throws as it is evaluated, and a module that is not there (`startServed`).
  'broken/index.html': page('broken', '', inline('./host.mjs')),
  'absent/index.html': page('absent', '', inline('./host.mjs')),
  // A page that never calls `open`.
  'idle.html': page('idle', '', ''),
  // An author's script in the head whose string holds a base.
  'authored.html': page('authored', `<script type="module">const previewHead = '<base href="/assets/">'; ${opens('./host.mjs')}</script>`, ''),
};
const files = {
  'elsewhere/worker.mjs': "onmessage = () => postMessage({ type: 'failure', error: 'the early worker of another URL was taken' });",
  'policed.mjs': opens('./host.mjs'),
};
/** What the pages need from the server: the policy as a response header, and the delivery's host and worker beside
 * pages of their own, one whose worker throws and one whose module is not there. */
export function startServed(dir, delivery = dir) {
  const script = text => new Response(text, { headers: { 'Content-Type': 'text/javascript' } });
  return async path => {
    if (path === '/policed-header.html') return new Response(await readFile(`${dir}/policed-header.html`), { headers: { 'Content-Type': 'text/html', 'Content-Security-Policy': POLICY } });
    if (path === '/broken/worker.mjs') return script("throw Error('a worker that does not run');");
    const copied = /^\/(broken|absent)\/(host|worker)\.mjs$/.exec(path);
    if (copied) return script(await readFile(`${delivery}/${copied[2]}.mjs`, 'utf8'));
  };
}
/** The seed `head-pattern`: the start placed by a pattern over the head's text, which reads no comment, string or quote. */
export const patternPlace = html => {
  const head = html.slice(0, (/<\/head>|<body[\s>]/i.exec(html) ?? { index: html.length }).index);
  return { at: Math.max(html.indexOf('<meta charset="utf-8">') + 22, ...[...head.matchAll(/<base\b[^>]*>|<meta\b[^>]*http-equiv=["']?content-security-policy\b[^>]*>/gi)].map(m => m.index + m[0].length)) };
};
/** The seeds of the head the build writes, which these checks must refuse: the head before a base, kept at `pagehide`, or placed by a pattern. */
export const startSeeds = ['early-before-base', 'early-unended', 'head-pattern'];
const headSeed = (html, seed) => {
  if (seed === 'head-pattern') return startEarly(html, undefined, patternPlace);
  if (seed === 'early-before-base' && html.includes('<base href="../">')) return startEarly(html.replace('<base href="../">', '')).replace('<title>', '<base href="../"><title>');
  const head = startEarly(html);
  const ended = ";const h=()=>{s.worker?.terminate();delete s.worker};s.end=()=>removeEventListener('pagehide',h);addEventListener('pagehide',h)";
  if (seed === 'early-unended') assert(head.includes(ended), 'seed source missing: early-unended');
  return seed === 'early-unended' ? head.replace(ended, '') : head;
};

/** The start's checks on the delivery in `dir`, served at `origin` with `startServed`: one result each. */
export async function startChecks(browser, origin, dir, seed = '') {
  for (const [name, html] of Object.entries(pages)) { await mkdir(dirname(`${dir}/${name}`), { recursive: true }); await writeFile(`${dir}/${name}`, headSeed(html, seed)); }
  for (const [name, text] of Object.entries(files)) { await mkdir(dirname(`${dir}/${name}`), { recursive: true }); await writeFile(`${dir}/${name}`, text); }
  const results = [];
  const check = async (name, run) => {
    const tab = await browser.newPage(), seen = { errors: [], scripts: [] };
    tab.on('pageerror', e => seen.errors.push(String(e))); tab.on('request', r => /worker\.mjs$/.test(r.url()) && seen.scripts.push(new URL(r.url()).pathname));
    try { results.push({ name, status: 'PASS', ...await run(tab, seen) }); }
    catch (error) { results.push({ name, status: 'FAIL', reason: `${name}: ${String(error).split('\n')[0]}` }); }
    finally { await tab.close(); }
  };
  const started = tab => tab.evaluate(() => window.game);
  const workers = tab => tab.workers().map(w => new URL(w.url()).pathname);
  // A watchdog of ten seconds for what the browser does after a step: a worker ending, or starting.
  const until = async (tab, want, what) => {
    for (let i = 0; i < 200 && JSON.stringify(workers(tab)) !== JSON.stringify(want); i++) await new Promise(r => setTimeout(r, 50));
    assert.deepEqual(workers(tab), want, what);
  };
  await check('base', async (tab, seen) => {
    await tab.goto(`${origin}/based/index.html`);
    assert.equal(await started(tab), 'started', 'a page whose base follows its charset starts');
    await until(tab, ['/worker.mjs'], 'its worker is the one its host runs, resolved against the base');
    assert.deepEqual(seen.scripts, ['/worker.mjs'], 'and the one its head started');
  });
  await check('elsewhere', async tab => {
    await tab.goto(`${origin}/elsewhere/index.html`);
    assert.equal(await started(tab), 'started', 'a page whose early worker is not the host\'s starts');
    await until(tab, ['/worker.mjs'], 'the early worker of another URL is ended and the host\'s started');
  });
  for (const delivered of ['meta', 'header']) await check(`policy-${delivered}`, async tab => {
    await tab.addInitScript(() => { window.refused = []; document.addEventListener('securitypolicyviolation', e => window.refused.push(e.effectiveDirective)); });
    await tab.goto(`${origin}/policed-${delivered}.html`);
    assert.equal(await started(tab), 'started', `a page whose policy (${delivered}) forbids inline scripts starts, at open`);
    assert.deepEqual(await tab.evaluate(() => window.refused), ['script-src-elem'], `the policy (${delivered}) refuses the head's script, and nothing else`);
    await until(tab, ['/worker.mjs'], 'one worker, started by open');
  });
  await check('broken', async (tab, seen) => {
    await tab.goto(`${origin}/broken/index.html`);
    assert.match(await started(tab), /a worker that does not run; fix: reload the game/, 'a worker that throws as it is evaluated refuses the start');
    assert.deepEqual([await tab.evaluate(() => window.reported.length), seen.errors], [1, []], 'and is reported once, by open');
    await until(tab, [], 'a start that failed leaves no worker');
  });
  await check('absent', async (tab, seen) => {
    await tab.goto(`${origin}/absent/index.html`);
    assert.match(await started(tab), /the game's module did not compile \(.*\); fix: serve the game's wasm beside its worker/, 'a module that does not compile refuses the start, with its fix');
    assert.deepEqual(seen.errors, [], 'reported once, by open');
    await until(tab, [], 'a start that failed after its device answered leaves no worker, nor the device it held');
  });
  await check('authored', async (tab, seen) => {
    await tab.goto(`${origin}/authored.html`);
    assert.equal(await started(tab), 'started', 'a page whose head holds a base in an author\'s string opens');
    await until(tab, ['/worker.mjs'], 'its one worker is the host\'s');
    assert.deepEqual(seen.scripts, ['/worker.mjs'], 'and the one its head started');
  });
  await check('idle', async tab => {
    await tab.goto(`${origin}/idle.html`);
    await until(tab, ['/worker.mjs'], 'the head starts the worker as the page is parsed');
    await tab.evaluate(() => dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true })));
    await until(tab, [], 'a worker no open took ends as the page is hidden');
  });
  for (const [name, draw, reason] of [
    ['no-frame', 'return undefined', /no frame digest/],
    ['reported-error', "onError('draw refused'); return { digest: '0'.repeat(64) }", /draw refused/],
  ]) await check(name, async tab => {
    await tab.route(`${origin}/host.mjs`, route => route.fulfill({
      contentType: 'text/javascript',
      body: `export function open(_, { onError }) { return { draw() { ${draw} }, close() {} }; }`,
    }));
    await assert.rejects(heldDraw(tab, origin), reason);
  });
  return results;
}
