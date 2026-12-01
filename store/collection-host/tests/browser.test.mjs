import {expect, test} from 'bun:test';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {brotliCompressSync, constants} from 'node:zlib';
import {suiteBrowser} from '../../../tools/browser/launch.mjs';
import {browserMissing} from '../../../tools/browser/agent-playwright.mjs';
import {ownerSuite} from '../../web-host/tests/owner-cases.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = resolve(root, process.env.CARGO_TARGET_DIR ?? 'target');
const engines = ['chromium', 'firefox', 'webkit'];
const product = (profile, stem = 'exact_collection_host') => join(target, 'wasm32-unknown-unknown', profile, `${stem}.wasm`);
const worker = 'store/collection-host/collection-worker.mjs';
const fixture = 'store/collection-host/tests/worker-fixture.mjs';
const jsSeeds = {
  landed: ['target.reply ?? {ok: false, refusal: state.failed}', '{ok: false, refusal: state.failed}'],
  closedEndpoint: ['if (!target.grant) throw error;', 'throw error;'],
  overtakingClose: ['state.closing = target;\n          clearTimeout(timer);\n          pump(state);',
    'state.closing = target;\n          clearTimeout(timer);\n          close(state);'],
  repeatSettle: ['state.delay = state.retried ? 0 : 5000;', 'state.delay = 5000;'],
  forgottenGrantEnd: ["case 'grant-end': if (grant?.key === data.key) endGrant(current); return;",
    "case 'grant-end': return;"],
  uncertain: ["endGrant();\n          fail(state, 'the collection commit",
    "fail(state, 'the collection commit"],
  cancelNoop: ['enqueue(current, sourceRequest(data), target);',
    "if (data.op === 'cancel_page') send(target, {ok: true, value: null}); else enqueue(current, sourceRequest(data), target);"],
  ticketSurvives: ['if (state && !state.failed) state.wasm.collection_control(state.handle, 2, 0n);',
    'if (false) state.wasm.collection_control(state.handle, 2, 0n);'],
  viewSurvives: ['    view?.end();', ''],
};

async function mutant(seed) {
  const script = await Bun.file(join(root, worker)).text();
  const edit = jsSeeds[seed];
  if (!edit) throw Error(`unknown worker seed ${seed}`);
  const [from, to] = edit;
  if (script.split(from).length !== 2) throw Error(`worker seed ${seed} must match exactly once`);
  return script.replace(from, () => to);
}

function server() {
  let fetched = 0;
  const site = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch({url}) {
    const request = new URL(url), dev = request.pathname.startsWith('/dev/');
    const prefix = dev ? '/dev' : '', path = request.pathname.slice(prefix.length);
    const send = (body, type) => new Response(body, {headers: {'Content-Type': type, 'Cache-Control': 'no-store'}});
    const script = file => send(Bun.file(join(root, file)), 'text/javascript');
    const redirect = query => Response.redirect(new URL(`${prefix}/tests/collection-fixture?${query}`, url));
    switch (path) {
      case '/': return send('<!doctype html><title>Collection store</title>', 'text/html');
      case '/owner': return send('<!doctype html><title>Collection owner</title><script type="module" src="/tests/owner-page.mjs"></script>', 'text/html');
      case '/owner.mjs': return script('store/web-host/owner.mjs');
      case '/tests/owner-page.mjs': return script('store/web-host/tests/owner-page.mjs');
      case '/tests/source-cases.mjs': return script('store/collection-host/tests/source-cases.mjs');
      case '/tests/reference-cases.mjs': return script('store/collection-host/tests/reference-cases.mjs');
      case '/tests/collection-schedules.json':
        return send(Bun.file(join(target, 'collection-schedules.json')), 'application/json');
      case '/worker.mjs': return send(`import '${prefix}/collection-host/collection-worker.mjs';`, 'text/javascript');
      case '/tests/flush-worker.mjs': return redirect('cut');
      case '/tests/memory-worker.mjs': return redirect('memory');
      case '/tests/failing-worker.mjs': return redirect(`fail&${request.searchParams}`);
      case '/tests/seed-worker.mjs': return redirect(request.searchParams.get('seed') === 'order' ? 'order' : 'memory');
      case '/tests/collection-fixture': {
        const seed = request.searchParams.get('seed');
        const module = `${prefix}/collection-host/collection-worker.mjs${jsSeeds[seed] ? `?seed=${encodeURIComponent(seed)}` : ''}`;
        return send(`import ${JSON.stringify(module)}; import '${prefix}/tests/worker-fixture.mjs';`, 'text/javascript');
      }
      case '/tests/worker-fixture.mjs': return script(fixture);
      case '/collection-host/collection-worker.mjs': {
        const seed = request.searchParams.get('seed');
        return seed ? send(await mutant(seed), 'text/javascript') : script(worker);
      }
      case '/collection-host/view-frame.mjs': return script('store/collection-host/view-frame.mjs');
      case '/collection-host/collection.wasm':
        fetched++;
        return send(Bun.file(product(dev ? 'debug' : 'web')), 'application/wasm');
      case '/web-host/file-layer.mjs': return script('store/web-host/file-layer.mjs');
      case '/store-only/worker.mjs': return script('store/web-host/worker.mjs');
      case '/store-only/session.mjs': return script('store/web-host/session.mjs');
      case '/store-only/file-layer.mjs': return script('store/web-host/file-layer.mjs');
      case '/store-only/store.wasm': return send(Bun.file(product('web', 'exact_store_web_host')), 'application/wasm');
      default: return new Response(null, {status: 404});
    }
  }});
  return {site, fetched: () => fetched};
}

async function withContext(engine, run) {
  if (engine === 'webkit') {
    const {webkit} = await import('playwright-core');
    const profile = await mkdtemp(join(tmpdir(), 'exact-collection-'));
    try {
      const context = await webkit.launchPersistentContext(profile, {headless: true});
      try { await run(context); } finally { await context.close(); }
    } finally { await rm(profile, {recursive: true, force: true}); }
  } else {
    const browser = await suiteBrowser(engine);
    try { await run(await browser.newContext()); } finally { await browser.browser.close(); }
  }
}

async function refuse(run, words) {
  try { await run(); }
  catch (error) {
    if (!error.message.includes(words) || error.message.includes('hung waiting')) throw error;
    return words;
  }
  throw Error(`the seed passed without ${words}`);
}

async function sourceCase(context, origin, prefix, method, ...args) {
  const page = await context.newPage();
  try {
    await page.goto(origin);
    return await page.evaluate(async ([prefix, method, args]) => {
      const reference = ['referenceSchedules', 'viewQueue', 'viewHandover'].includes(method);
      const cases = await import(reference ? '/tests/reference-cases.mjs' : '/tests/source-cases.mjs');
      return cases[method](prefix, ...args);
    }, [prefix, method, args]);
  } catch (error) {
    throw Error(`${method} ${args[0]}: ${error.message}`);
  } finally { await page.close(); }
}

const rawRequests = [
  ['get', {bytes: [1]}], ['get_many', {bytes: [0, 0, 0, 0]}], ['range', {bytes: [], reverse: false}],
  ['commit', {bytes: [0, 0, 0, 0], strict: false}],
  ['commit', {bytes: [0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 9, 8], strict: true}],
  ['maintain'], ['space'], ['backpressure_count'],
];

for (const engine of engines) {
  test(`${engine} collection reference over OPFS`, async () => {
    const missing = await browserMissing(engine);
    if (missing) throw Error(`${engine} is required: ${missing}`);
    const started = performance.now(), {site} = server(), results = {};
    try {
      await withContext(engine, async context => {
        for (const [build, prefix] of [['release', ''], ['development', '/dev']]) {
          const run = (name, seed, schedule) => sourceCase(context, site.url.href, prefix, 'referenceSchedules',
            `reference-${engine}-${build}-${name}`, seed, schedule);
          results[build] = await run('control');
          const seeds = [
            ['cancelNoop', 'pages and marks', 'retired page ticket accepted a replacement'],
            ['ticketSurvives', 'ticket handover', 'a ticket survived its grant end'],
            ['offWindow', 'window and credit 260', 'off-window arrival posted a receipt'],
            ['doubleCredit', 'window and credit 260', 'one credit posted two receipts'],
            ['oldAfterNew', 'window and credit 260', 'superseded receipt reached the frame after a newer demand'],
            ['omitWindowSize', 'window and credit 260', 'view size refusal lost its smaller demand'],
            ['nextPort', 'view handover', 'a receipt reached the next grant port'],
          ];
          results[build].seeds = [];
          for (const [seed, schedule, words] of seeds) {
            results[build].seeds.push(await refuse(() => run(seed, seed, schedule), words));
          }
          const extra = (method, tag, ...args) => sourceCase(context, site.url.href, prefix,
            method, `reference-${engine}-${build}-${tag}`, ...args);
          await extra('viewQueue', 'priority');
          await extra('viewQueue', 'aborted', '', true);
          results[build].seeds.push(await refuse(
            () => extra('viewQueue', 'late-demand', 'demandBehindApply'), 'demand waited behind a heavy apply'));
          for (const mode of ['hide', 'yield', 'hide-death', 'yield-death']) {
            await extra('viewHandover', mode, mode);
          }
          results[build].seeds.push(await refuse(
            () => extra('viewHandover', 'dead-lease', 'hide-death', 'viewSurvives'), 'a view lease survived worker death'));
        }
      });
    } finally { site.stop(true); }
    console.log(`${engine} collection reference ${JSON.stringify(results)} ${Math.round(performance.now() - started)} ms`);
  }, 900000);

  test(`${engine} collection grants and the unchanged owner over OPFS`, async () => {
    const missing = await browserMissing(engine);
    if (missing) throw Error(`${engine} is required: ${missing}`);
    const started = performance.now(), {site, fetched} = server(), results = {};
    try {
      await withContext(engine, async context => {
        for (const dev of [false, true]) {
          const prefix = dev ? '/dev' : '', build = dev ? 'development' : 'release';
          const origin = site.url.href, tag = `collection-${engine}-${build}`;
          const run = (method, name, ...args) => sourceCase(context, origin, prefix, method, `${tag}-${name}`, ...args);
          const cases = [
            ...rawRequests.map(([op, fields], index) => ['rawRefusals', `raw-${index}`, op, fields]),
            ...['terminalClose', 'regrant', 'reclaim', 'uncertainCommit', 'settledRetry', 'busyBarrier', 'isolated', 'memory'].map(method => [method, method]),
            ['maintenanceTrap', 'trap'], ['maintenanceTrap', 'closed-port', true],
            ['handover', 'handover', false], ['handover', 'cut', true],
          ];
          const failed = [];
          for (const args of cases) {
            try { await run(...args); }
            catch (error) { failed.push(error.message); }
          }
          expect(failed).toEqual([]);
          const seeds = [
            await refuse(() => run('maintenanceTrap', 'landed', false, 'landed'), 'the landed apply was answered HostFailure'),
            await refuse(() => run('maintenanceTrap', 'sweep-seed', true, 'closedEndpoint'), 'a closed port stopped the standing failure sweep'),
            await refuse(() => run('terminalClose', 'overtaking-close', 'overtakingClose'), 'close overtook a posted barrier'),
            await refuse(() => run('uncertainCommit', 'uncertain-reply', 'uncertain'), 'the uncertain commit was answered as a definite outcome'),
            await refuse(() => run('regrant', 'forgotten-grant-end', 'forgottenGrantEnd'), 'the open worker refused its next source grant'),
            await refuse(() => run('settledRetry', 'repeat-retry', 'repeatSettle'), 'a second settle refusal armed another retry'),
          ];
          const suite = ownerSuite({context, origin, dev, tag, fetched});
          const owner = {};
          // The remaining byte-store owner cases call the raw operations of the store-only publication.
          for (const name of ['exclusion', 'givenUp', 'silentOpen', 'failedOpen', 'endsInYield']) {
            try { owner[name] = await suite.run(name); }
            catch (error) { throw Error(`owner ${engine} ${build} ${name}: ${error.message}`); }
          }
          results[build] = {seeds, ownerCases: Object.keys(owner), protocolCases: cases.length};
        }
      });
    } finally { site.stop(true); }
    console.log(`${engine} collection ${JSON.stringify(results)} ${Math.round(performance.now() - started)} ms`);
  }, 900000);
}

test('same-build store and collection publications report Brotli bytes', async () => {
  const brotli = async file => brotliCompressSync(Buffer.from(await Bun.file(file).arrayBuffer()), {params: {
    [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_LGWIN]: 22,
  }}).byteLength;
  const total = async paths => (await Promise.all(paths.map(brotli))).reduce((sum, count) => sum + count, 0);
  const share = ['file-layer.mjs', 'owner.mjs'].map(file => join(root, 'store/web-host', file));
  const scripts = [worker, 'store/collection-host/view-frame.mjs'].map(file => join(root, file));
  const collection = await total([...share, ...scripts, product('web')]);
  const store = await total([...share, ...['session.mjs', 'worker.mjs'].map(file => join(root, 'store/web-host', file)),
    product('web', 'exact_store_web_host')]);
  let lines = 0;
  for (const script of scripts) lines += (await Bun.file(script).text()).trimEnd().split('\n').length;
  expect(lines).toBeLessThanOrEqual(584);
  const withinLimit = (name, bytes, limit) => {
    if (bytes > limit) throw Error(`${name} publication exceeds ${limit} Brotli bytes: ${bytes}`);
  };
  // Each ceiling is its base plus [bytes, reason] growth.
  const combinedGrow = [
    [2002, 'The all-inline publication measures 132,189 Brotli bytes on macOS, where this row runs, and 132,045 on Linux. Every collection checks the stored layout and dispatches on the mark in its store-generic paths. Moving the dispatch out of those paths would require a second copy behind a type-erased store. A marked schema links the layout comparison, record codec, row fill, patch completion and hash through APART, adding 6,414 bytes.'],
    [1320, 'The all-inline publication measures 133,509 Brotli bytes on macOS and 133,492 on Linux. An open checks the stored ownership and field set of each collection, key and order encodings are bounded as they are written, a repeated binary delivery answers with the committed head, and a resumed image says whether it is durable (LLP 1172.026.005 §§3 to 6). The store in the same module checks its pool\'s file names and each log record\'s length, takes back file hand-outs a worker abandoned and opens at the epoch its caller gives (LLP 1172.026.004.000 §§1, 5 and 6). The lease registry by directory, the refusal of another kind of store and layout editing are not in this publication: a browser store cannot reach them.'],
  ];
  const combinedLimit = combinedGrow.reduce((sum, [bytes]) => sum + bytes, 130187);
  for (const [name, bytes, limit] of [['store-only', store, 62513], ['combined', collection, combinedLimit]]) {
    expect(() => withinLimit(name, limit + 1, limit)).toThrow(`${name} publication exceeds`);
    withinLimit(name, bytes, limit);
  }
  const module = await WebAssembly.compile(await Bun.file(product('web')).arrayBuffer());
  const exports = WebAssembly.Module.exports(module).map(({name}) => name);
  for (const name of ['get', 'get_many', 'range', 'commit', 'space', 'backpressure_count', 'session_new']) {
    expect(exports).not.toContain(name);
  }
  console.log(`collection publication: store=${store} B combined=${collection} B additional=${collection - store} B; script=${lines} lines; frame=${await brotli(scripts[1])} B`);
}, 60000);
