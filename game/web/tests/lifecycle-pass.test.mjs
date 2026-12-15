import assert from 'node:assert/strict';
import { beforeAll, afterAll, test } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { parseAst } from 'rolldown/parseAst';
import { gateSeams } from '../build.mjs';
import { DEVICE_PAGE, deviceSeams } from '../device-seams.mjs';
import { chromium } from '../../../tools/browser/launch.mjs';
import { Owner } from '../../scripts/check-owner.mjs';
import { connectedBrowser, ownedServer } from '../../scripts/check-resources.mjs';
import { cases } from './lifecycle-pass-cases.mjs';
import { instrument, emitted } from './lifecycle-instrument.mjs';

const owner = new Owner();
const sources = Object.fromEntries(await Promise.all(['host', 'worker', 'assets', 'refusal', 'embed', 'store', 'sound-worker', 'pages', 'wire'].map(async name => [name, await readFile(`game/web/${name}.mjs`, 'utf8')])));
function stored(s) {
  const seams = new Function('assert', 'DEVICE_PAGE', 'deviceSeams', s.pages.slice(s.pages.indexOf('export function pageSeams')).replace('export ', '') + '\nreturn pageSeams;')(assert, DEVICE_PAGE, deviceSeams);
  const host = embed => { const pair = { './host.mjs': s.host, './worker.mjs': s.worker }; seams(pair, { keys: {}, startText: '{}', store: { save: 'whole-save', settings: 'settings' }, embed }); return pair['./host.mjs']; };
  return { ...s, storedHost: host(false), storedMount: host(true) };
}
let browser, server;
beforeAll(async () => {
  server = await ownedServer(owner, () => Bun.serve({ port: 0, fetch: request => {
    const path = new URL(request.url).pathname;
    if (path.startsWith('/assets/')) {
      let timer;
      return new Response(new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array(2));
          let parts = 0;
          timer = setInterval(() => {
            controller.enqueue(new Uint8Array(2));
            if (++parts === 6) { clearInterval(timer); controller.close(); }
          }, 1000);
        },
        cancel() { clearInterval(timer); },
      }));
    }
    if (path === '/favicon.ico') return new Response(null, { status: 204 });
    return path === '/' ? new Response('<!doctype html><title>Lifecycle schedules</title>', { headers: { 'Content-Type': 'text/html' } })
      : new Response(Bun.file(`game/web/tests${path}`), { headers: { 'Content-Type': 'text/javascript' } });
  } })).ready;
  const chosen = chromium({ needs: ['gpu'] }); assert(!chosen.unavailable, chosen.unavailable);
  browser = await connectedBrowser(owner, chosen.executable, { name: 'lifecycle-pass', args: ['--enable-unsafe-webgpu'] });
}, 60000);
afterAll(async () => { await owner.cleanup(); }, 60000);
async function run(name, s = sources, variant, target) {
  const page = await browser.newPage();
  try {
    await page.goto(`http://127.0.0.1:${server.port}`);
    return await page.evaluate(async ({ name, s, variant, target }) => {
      globalThis.lifecycleRefusal = s.refusal;
      try { const { cases, startup } = await import('./lifecycle-pass-cases.mjs');
        if (name === 'enumerate') {
          let count = 0, starts = 0, callbacks = 0, timers = 0, messages = 0, afterFree = 0;
          for (const earlyLoss of [false, true]) for (const stored of variant.store ? [undefined, { save: [] }] : [undefined]) for (const typed of stored ? [false, true] : [false]) {
            const state = { ...variant, earlyLoss, stored, typed }, awaits = await startup(s, state);
            for (let at = 0; at < awaits.pauses.length; at++) {
              const run = await startup(s, state, at); callbacks += run.callbacks; timers += run.timers; messages += run.messages; afterFree += run.afterFree;
            }
            callbacks += awaits.callbacks; timers += awaits.timers; messages += awaits.messages; afterFree += awaits.afterFree;
            count += awaits.pauses.length; starts++;
          }
          return { result: { count, starts, callbacks, timers, messages, afterFree } };
        }
        return { result: name === 'startup' ? await startup(s, variant, target) : await cases[name](s) }; }
      catch (error) { return { error: String(error) }; }
    }, { name, s: stored(s), variant, target });
  } finally { await page.close(); }
}
for (const name of Object.keys(cases)) test(`lifecycle pass ${name}`, async () => assert.equal((await run(name)).error, undefined), 60000);

// Enumerate the full boolean capability domain; every recorded page is a member,
// including the store plus silent bridge combination and future page combinations.
function variant(bits, s = sources) {
  const [store, BRIDGE, ASSETS, SOUND, EMBED] = Array.from({ length: 5 }, (_, n) => !!(bits & (1 << n)));
  const pair = { './host.mjs': s.host, './worker.mjs': s.worker };
  const bare = gateSeams(pair, { keys: {}, startText: '{}', store: store && {}, embed: EMBED && {} }, SOUND, ASSETS, BRIDGE);
  for (const files of Object.values(bare)) for (const variants of Object.values(files)) for (const source of variants) parseAst(source);
  const modules = Object.fromEntries(['assets', 'store', 'sound-worker', 'pages', 'wire'].map(name => [`./${name}.mjs`, instrument(s[name], name)]));
  return { store, source: instrument(pair['./worker.mjs'], 'worker'), refusalSource: instrument(s.refusal, 'refusal'), modules, flags: { BRIDGE, ASSETS, SOUND, EMBED } };
}
test('every generated capability kind stops at every startup await', async () => {
  let awaits = 0, starts = 0, callbacks = 0, timers = 0, messages = 0, afterFree = 0;
  for (let bits = 0; bits < 32; bits++) {
    const result = await run('enumerate', sources, variant(bits));
    assert.equal(result.error, undefined, `kind ${bits}: ${result.error}`);
    awaits += result.result.count; starts += result.result.starts; callbacks += result.result.callbacks; timers += result.result.timers; messages += result.result.messages; afterFree += result.result.afterFree;
  }
  assert(timers > 0 && callbacks > timers, 'startup registers both timers and animation callbacks');
  console.log(JSON.stringify({ startupKinds: 32, startupAwaits: awaits, startupStates: starts, schedules: awaits + starts, callbacks, timers, messages, wasmAfterFree: afterFree }));
}, 60000);

const seeds = [
  ['recoveryEnds', 'worker', 'current(); recovering = false;', 'current(); losses = 0; recovering = false;'],
  ['recoveryEnds', 'worker', 'repaint = false; losses = 0;', 'repaint = false;'],
  ['storedRefusals', 'pages', 'report(String(keeper.error))', 'options.onError?.(String(keeper.error))', /reaches its sink|sink reports each/],
  ['storedRefusals', 'pages', 'report(started.storeError)', 'options.onError?.(started.storeError)', /reaches its sink|sink reports each/],
  ['storedRefusals', 'store', 'await storage.putRefused(config.save, identityOf(stored.save), storedBlob);', '', /a load refusal is kept aside before the fresh world/],
  ['storedRefusals', 'store', 'report(holding);', 'throw Error(holding);', /cannot be kept still opens/],
  ['storedRefusals', 'store', "const forget = () => enqueue(() => write(null, settings(), config.save, true));", "const forget = () => enqueue(async () => { await write(null, settings(), config.save, true); await storage.dropRefused(config.save); });", /leaves the kept copy/],
  ['fatalRejections', 'host', 'reason?.reported || ', ''],
  ['fatalRejections', 'host', '{ reported: fatal }', '{ reported: false }'],
  ['fatalRejections', 'embed', 'if (!error.reported) report(error)', 'report(error)'],
  ['refusals', 'embed', 'onError: options.onError && report', 'onError: reason => options.onError?.(reason)'],
  ['refusals', 'host', 'if ((EMBED && options.signal?.aborted) || reason?.reported || (fatal && failed)) return;\n    if (fatal) failed = true;', 'if ((EMBED && options.signal?.aborted) || failed) return;\n    failed = true;'],
  ['closedControls', 'host', "if (closing) return Promise.reject(Error('session closed; fix: open a new game'));", ''],
  ['closedControls', 'host', "send: (topic, value) => {\n        if (closing) return Promise.reject(Error('session closed; fix: open a new game'));", 'send: (topic, value) => {'],
  ['refusals', 'host', 'if ((EMBED && options.signal?.aborted) || reason?.reported || (fatal && failed)) return;', 'if (EMBED && options.signal?.aborted) return;'],
  ['fifthLoss', 'worker', 'if (++losses >= 5)', 'if (false)'],
  ['picturedRest', 'worker', '!recovering || suspended ||', '!recovering ||'],
  ['picturedRest', 'worker', 'turned.draw || repaint', 'turned.draw'],
  ['startupDevice', 'worker', 'raw?.destroy();', ''],
  ['diagnosticClose', 'refusal', '[signal, AbortSignal.timeout(5000)].filter(Boolean)', '[AbortSignal.timeout(5000)]'],
  ['assetProgress', 'assets', 'signal: h.signal', 'signal: AbortSignal.any([h.signal, AbortSignal.timeout(5000)])'],
  ['assetProgress', 'assets', 'signal: h.signal', 'signal: new AbortController().signal'],
];
for (const [name, file, from, to, reason] of seeds) test(`lifecycle pass seed ${name}/${file} is refused`, async () => {
  assert(sources[file].includes(from), `seed exists: ${from}`);
  const result = await run(name, { ...sources, [file]: sources[file].replace(from, to) });
  assert(result.error && !/ReferenceError|SyntaxError|TypeError/.test(result.error), `seed refused by acceptance: ${result.error}`);
  if (reason) assert.match(result.error, reason, 'the seed is refused by the check it is for');
}, 60000);
test('removing the generated restore guard is refused by the await enumeration', async () => {
  const v = variant(3);
  const from = "await wait(import('./store.mjs').then(m => m.default('restore', options.stored, { put, invoke })))";
  // Mutate the generated body, keeping the source of the rule in pages.mjs.
  const pair = { './host.mjs': sources.host, './worker.mjs': sources.worker };
  gateSeams(pair, { keys: {}, startText: '{}', store: {}, embed: false }, false, false, true);
  assert(pair['./worker.mjs'].includes(from));
  pair['./worker.mjs'] = pair['./worker.mjs'].replace(from + '; current();', from + ';');
  v.source = instrument(pair['./worker.mjs'], 'worker');
  const normal = await run('startup', sources, v, -1); assert.equal(normal.error, undefined);
  let refused = false;
  for (let at = 0; at < normal.result.pauses.length; at++) if ((await run('startup', sources, v, at)).error?.includes('no wasm after free')) refused = true;
  assert(refused, 'unguarded restore is refused');
}, 60000);

// One emitted page for every capability kind used by the recorded deliveries.
test('emitted workers stop at every startup await and registered callback', async () => {
  const pages = [
    ['game/web/dist', false, {}],
    ['game/web/sounding/dist', false, { SOUND: true }],
    ['game/fixtures/easel/web/dist', false, { ASSETS: true }],
    ['game/web/dist-kept', true, {}],
    ['game/web/sounding/dist-kept', true, { SOUND: true }],
    ['game/fixtures/bridge/web/dist', false, { BRIDGE: true, EMBED: true }],
    ['game/fixtures/plant-life/web/dist', true, { BRIDGE: true, SOUND: true, ASSETS: true }],
  ];
  let count = 0, starts = 0, callbacks = 0, timers = 0, messages = 0;
  for (const [directory, store, flags] of pages) {
    const bundle = await emitted(directory), result = await run('enumerate', sources, { bundle, store, flags });
    assert.equal(result.error, undefined, `${directory}: ${result.error}`);
    count += result.result.count; starts += result.result.starts; callbacks += result.result.callbacks; timers += result.result.timers; messages += result.result.messages;
  }
  assert(timers > 0 && callbacks > timers, 'emitted startup registers both timers and animation callbacks');
  console.log(JSON.stringify({ emittedKinds: pages.length, startupAwaits: count, startupStates: starts, callbacks, timers, messages, wasmAfterFree: 0 }));
}, 60000);

test('a registered callback that reads wasm after stop is refused', async () => {
  const from = 'enqueue(() => live(now))';
  assert(sources.worker.includes(from));
  const changed = { ...sources, worker: sources.worker.replace(from, 'enqueue(() => wasm.live(pointer, now))') };
  const result = await run('startup', changed, variant(0, changed), -1);
  assert(result.error?.includes('no wasm after free'), result.error);
});

test('a posted message that reads wasm after stop is refused', async () => {
  const from = 'result: await dispatch(data)';
  assert(sources.worker.includes(from));
  const changed = { ...sources, worker: sources.worker.replace(from, "result: data.type === 'state' ? wasm.state(pointer) : await dispatch(data)") };
  const result = await run('startup', changed, variant(0, changed), -1);
  assert(result.error?.includes('no wasm after free'), result.error);
});

test('a registered timer that reads wasm after stop is refused', async () => {
  const from = '      watchLoss(); wake();';
  assert(sources.worker.includes(from));
  const changed = { ...sources, worker: sources.worker.replaceAll(from, '      watchLoss(); setTimeout(() => wasm.state(pointer), 0); wake();') };
  const result = await run('startup', changed, variant(0, changed), -1);
  assert(result.error?.includes('no wasm after free'), result.error);
});
