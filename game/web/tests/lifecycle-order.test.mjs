import assert from 'node:assert/strict';
import { beforeAll, afterAll, test } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { chromium } from '../../../tools/browser/launch.mjs';
import { Owner } from '../../scripts/check-owner.mjs';
import { connectedBrowser, ownedServer } from '../../scripts/check-resources.mjs';
import { cases } from './lifecycle-cases.mjs';

const owner = new Owner();
let server, browser;
const sources = Object.fromEntries(await Promise.all(['host', 'worker', 'sound', 'assets', 'refusal'].map(async name => [name, await readFile(`game/web/${name}.mjs`, 'utf8')])));
sources.shared = await readFile('gpu/web/shared/worker.mjs', 'utf8');
beforeAll(async () => {
  server = await ownedServer(owner, () => Bun.serve({ port: 0, fetch: request => {
    const path = new URL(request.url).pathname;
    if (path === '/favicon.ico') return new Response(null, { status: 204 });
    return path === '/' ? new Response('<!doctype html><title>Lifecycle</title>', { headers: { 'Content-Type': 'text/html' } })
      : new Response(Bun.file(`game/web/tests${path}`), { headers: { 'Content-Type': 'text/javascript' } });
  } })).ready;
  const chosen = chromium({ needs: ['gpu'] }); assert(!chosen.unavailable, chosen.unavailable);
  browser = await connectedBrowser(owner, chosen.executable, { name: 'lifecycle-order', args: ['--enable-unsafe-webgpu'] });
}, 60000);
afterAll(async () => { await owner.cleanup(); }, 60000);
for (const name of Object.keys(cases)) test(`lifecycle transition ${name}`, async () => {
  const page = await browser.newPage();
  try {
    await page.goto(`http://127.0.0.1:${server.port}`);
    const failure = await page.evaluate(async ({ name, sources }) => { try { globalThis.lifecycleRefusal = sources.refusal; const { cases } = await import('./lifecycle-cases.mjs'); await cases[name](sources); return null; } catch (e) { return String(e); } }, { name, sources });
    assert.equal(failure, null);
  } finally { await page.close(); }
}, 60000);

const seeds = [
  ['close', 'host', 'if (closing) return closing;', ''],
  ['resize', 'host', "facts = next; request('resize', { facts: next }).catch(failure);", "request('resize', { facts: next }).then(() => { facts = next; }).catch(failure);"],
  ['refusalSink', 'host', ' : console.error(reason)', ' : undefined'],
  ['stopLoss', 'worker', 'stopped = true; lifetime.abort();', 'stopped = false;'],
  ['queuedStop', 'worker', "if (data.type === 'stop' ||", 'if (false ||', 'Error: stop interrupts a pending frame'],
  ['queuedLoss', 'worker', 'if ((!away && held && !repaint) || suspended || failed || (stopped || recovering)) return;', 'if ((!away && held && !repaint) || suspended || failed || stopped) return;', 'Error: queued turn never draws on the lost device'],
  ['suspended', 'worker', 'if (!held && !suspended && !recovering)', 'if (!held && !recovering)', 'Error: suspended resize submits nothing'],
  ['firstLoss', 'worker', 'if (++losses >= 5)', 'if (++losses >= 1)'],
  ['frameRefusal', 'worker', 'bindEncoder(answered, module, { request, refused,', 'bindEncoder(answered, module, { request,', 'Error: frame refusal keeps the session repair'],
  ['diagnostic', 'refusal', 'AbortSignal.timeout(5000)', 'new AbortController().signal'],
  ['soundClock', 'sound', 'node.port.postMessage({ held, volume });', 'node.port.postMessage({ volume });'],
  ['soundClose', 'sound', 'if (!current()) return null;', ''],
  ['sharedStop', 'shared', "if (type === 'stop') {", 'if (false) {'],
  ['assetBody', 'assets', '.catch(() => null);', ';'],
];
for (const [name, file, from, to, expected] of seeds) test(`lifecycle seed ${name} is refused`, async () => {
  assert(sources[file].includes(from), `seed exists: ${name}`);
  const changed = { ...sources, [file]: sources[file].replace(from, to) };
  if (name === 'queuedLoss') changed.worker = changed.worker.replace('if (recovering) await recover();', '').replace('if (recovering) return;', '');
  if (name === 'suspended') changed.worker = changed.worker.replace('if (suspended) return;', '');
  const page = await browser.newPage();
  try {
    await page.goto(`http://127.0.0.1:${server.port}`);
    const error = await page.evaluate(async ({ name, sources }) => {
      globalThis.lifecycleRefusal = sources.refusal;
      try { const { cases } = await import('./lifecycle-cases.mjs'); await cases[name](sources); return null; }
      catch (error) { return String(error); }
    }, { name, sources: changed });
    assert(error && !/ReferenceError|SyntaxError|TypeError/.test(error), `seed refused by its acceptance: ${name}: ${error}`);
    if (expected) assert.equal(error, expected);
  } finally { await page.close(); }
}, 60000);
