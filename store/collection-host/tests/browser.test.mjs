import {expect, test} from 'bun:test';
import {mkdtemp, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {dirname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {brotliCompressSync, constants} from 'node:zlib';
import {parseAst} from 'rolldown/parseAst';
import {suiteBrowser} from '../../../tools/browser/launch.mjs';
import {browserMissing} from '../../../tools/browser/agent-playwright.mjs';
import {ownerSuite} from '../../web-host/tests/owner-cases.mjs';

const root = fileURLToPath(new URL('../../..', import.meta.url));
const target = resolve(root, process.env.CARGO_TARGET_DIR ?? 'target');
const engines = ['chromium', 'firefox', 'webkit'];
const built = (profile, file) => join(target, 'wasm32-unknown-unknown', profile, file);
// The library links the canonical collection Wasm; the projected example adds the projected view operations.
const product = (profile, projected = true) =>
  built(profile, projected ? 'examples/projected_collection.wasm' : 'exact_collection_host.wasm');
const storeBuild = built('web', 'exact_store_web_host.wasm');
const storeAsset = join(root, 'store/web-host/store.wasm');
const worker = 'store/collection-host/collection-worker.mjs';
const frame = 'store/collection-host/view-frame.mjs';
const fixture = 'store/collection-host/tests/worker-fixture.mjs';
const selector = 'store/collection-host/projected-view.mjs';
const adapter = 'store/collection-host/viewport-slab.mjs';
const codec = 'host/web-js/typed-slab.js';
const shared = [worker, frame];
let release;

function minify(file) {
  const build = Bun.spawnSync([process.execPath, 'build', '--no-bundle', '--minify', file],
    {cwd: root, stdout: 'pipe', stderr: 'pipe'});
  if (build.exitCode !== 0) throw Error(`build ${file}: ${build.stderr.toString()}`);
  return build.stdout;
}

function releaseScripts() {
  return release ??= new Map(shared.map(file => [join(root, file), minify(file)]));
}
const jsSeeds = {
  landed: ['target.reply ?? {ok: false, refusal: failed}', '{ok: false, refusal: failed}'],
  closedEndpoint: ['if (!grant) throw error;', 'throw error;'],
  // Move the acknowledgment ahead of the barrier and let the pump finish tearing down.
  overtakingClose: ['closing = target;\n          clearTimeout(timer);\n          pump();',
    `send(target, {ok: true, value: null});
          closing = {port: {postMessage() {}}};
          clearTimeout(timer);
          pump();`],
  repeatSettle: ['delay = retried ? 0 : 5000;', 'delay = 5000;'],
  forgottenGrantEnd: ["case 'grant-end': if (grant?.key === data.key) endGrant(); return;",
    "case 'grant-end': return;"],
  uncertain: ["endGrant();\n          fail('unknown commit outcome",
    "fail('unknown commit outcome"],
  cancelNoop: ['enqueue(request(data, target.port.project), target);',
    "if (data.op === 'cancel_page') send(target, {ok: true, value: null}); else enqueue(request(data, target.port.project), target);"],
  ticketSurvives: ['if (opened && !failed) wasm.collection_control(handle, 2, 0n);', ''],
  viewSurvives: ['    view?.end();', ''],
  refusalEpoch: ['[Number(first), first, second][value]', '[Number(first), Number(first), second][value]'],
  growingLookupDouble: ['memoryView(ptr, len).set(bytes.subarray(0, len));',
    'memoryView(ptr, len).set(bytes.subarray(0, len));\n    if (op === 1) memoryView(ptr, len).set(bytes.subarray(0, len));'],
  idOnlyCopy: ['value = ptr ? memoryView(ptr, length) : null',
    'value = ptr ? new Uint8Array(memoryView(ptr, length)) : null'],
  initialCodecNonce: ["import('./viewport-slab.mjs')", "import('./viewport-slab.mjs?r=0')"],
  overrunWasmOpenKept: ["if (target.op === 'open' && target.port.project) {", 'if (false) {'],
  overrunWasmOpenFullKept: ['try { cancelOpens(target.grant); } catch {}', 'cancelOpens(target.grant);'],
};

async function mutant(seed) {
  const script = await Bun.file(join(root, worker)).text();
  const edit = jsSeeds[seed];
  if (!edit) throw Error(`unknown worker seed ${seed}`);
  const [from, to] = edit;
  if (script.split(from).length !== 2) throw Error(`worker seed ${seed} must match exactly once`);
  return script.replace(from, () => to);
}

async function releaseMutant(script) {
  const directory = await mkdtemp(join(tmpdir(), 'collection-seed-'));
  try {
    const file = join(directory, 'collection-worker.mjs');
    await Bun.write(file, script);
    return minify(file);
  } finally { await rm(directory, {recursive: true, force: true}); }
}

async function measuredCodec() {
  let script = await Bun.file(join(root, 'host/web-js/typed-slab.js')).text();
  for (const [anchor, work] of [
    ['  for (let index = 0; index < count; index++) {', 'captured'],
    ['  const data = rows.map((row, index) => {', 'validated'],
    ['  for (let row = 0; row < count; row++) {', 'written'],
    ['  rowObject(row) {', 'decoded'],
  ]) {
    if (script.split(anchor).length !== 2) throw Error(`codec count ${work} must match exactly once`);
    script = script.replace(anchor, `${anchor}\n    viewportCodecWork.${work}++;`);
  }
  const write = '  const {data, poolLength, poolUnits, ascii} = snapshotSlabRows(snapshot, schema, utf16Offsets);';
  if (script.split(write).length !== 2) throw Error('redundant slab pass must match exactly once');
  script = script.replace(write, `${write}
  if (new URL(globalThis.location.href).searchParams.get('slab') === 'deep') {
    const retained = globalThis.viewportCodecRetained;
    if (retained?.length > snapshot.length) snapshotSlabRows(retained, schema, utf16Offsets);
    globalThis.viewportCodecRetained = retained?.length > snapshot.length ? retained : snapshot;
  }`);
  return 'const viewportCodecWork = globalThis.viewportCodecWork = {captured: 0, validated: 0, written: 0, decoded: 0};\n' + script;
}

function server({cacheCodec = false, observeReceipt = false, growStore = false, projected = false} = {}) {
  let fetched = 0, frameFetches = 0, codecFetches = 0, selectorFetches = 0;
  let codecFailure, setupReads;
  const codecURLs = [], frameURLs = [];
  const site = Bun.serve({hostname: '127.0.0.1', port: 0, async fetch({url}) {
    const request = new URL(url), dev = request.pathname.startsWith('/dev/');
    const prefix = dev ? '/dev' : '', path = request.pathname.slice(prefix.length);
    const send = (body, type, cache = 'no-store') =>
      new Response(body, {headers: {'Content-Type': type, 'Cache-Control': cache}});
    const script = file => send(Bun.file(join(root, file)), 'text/javascript');
    const sharedScript = file => dev ? script(file) : send(releaseScripts().get(join(root, file)), 'text/javascript');
    const pageFailure = async (asset, file) => {
      if (codecFailure !== asset) return;
      codecFailure = undefined;
      return send(`throw Error('page ${asset} evaluation failed');\n${await Bun.file(join(root, file)).text()}`,
        'text/javascript');
    };
    const redirect = query => Response.redirect(new URL(`${prefix}/tests/collection-fixture?${query}`, url));
    const codecResponse = (body, asset) => {
      codecURLs.push(path + request.search);
      if (codecFailure === asset && ++setupReads === 2) {
        return send("throw {kind: 'HostFailure', reason: 'load the viewport codec again'};", 'text/javascript');
      }
      return send(body, 'text/javascript', cacheCodec ? 'public, max-age=3600' : 'no-store');
    };
    switch (path) {
      case '/': return send('<!doctype html><title>Collection store</title>', 'text/html');
      case '/owner': return send('<!doctype html><title>Collection owner</title><script type="module" src="/tests/owner-page.mjs"></script>', 'text/html');
      case '/owner.mjs': return script('store/web-host/owner.mjs');
      case '/tests/owner-page.mjs': return script('store/web-host/tests/owner-page.mjs');
      case '/tests/source-cases.mjs': return script('store/collection-host/tests/source-cases.mjs');
      case '/tests/reference-cases.mjs': return script('store/collection-host/tests/reference-cases.mjs');
      case '/tests/collection-schedules.json':
        return send(Bun.file(join(target, 'collection-schedules.json')), 'application/json');
      case '/tests/view-import-worker.mjs':
        return send(`import {serve} from '${prefix}/collection-host/collection-worker.mjs';
          const scope = {};
          serve(scope);
          if (typeof scope.onmessage !== 'function') throw Error('serve did not install a worker handler');
          const handle = ({data: {id}}) => self.postMessage({id, ok: true, value: 'app handler'});
          self.onmessage = handle;
          await import('${prefix}/collection-host/view-frame.mjs');
          if (self.onmessage !== handle) throw Error('importing viewFrame replaced the application worker handler');`,
        'text/javascript');
      case '/worker.mjs': return send(`import '${prefix}/collection-host/collection-worker.mjs';`, 'text/javascript');
      case '/tests/flush-worker.mjs': return redirect('cut');
      case '/tests/memory-worker.mjs': return redirect('memory');
      case '/tests/failing-worker.mjs': return redirect(`fail&${request.searchParams}`);
      case '/tests/seed-worker.mjs': return redirect(request.searchParams.get('seed') === 'order' ? 'order' : 'memory');
      case '/tests/collection-fixture': {
        const seed = request.searchParams.get('seed') ?? request.searchParams.get('slab');
        const module = `${prefix}/collection-host/collection-worker.mjs${jsSeeds[seed] ? `?seed=${encodeURIComponent(seed)}` : ''}`;
        if (request.searchParams.has('slab')) {
          return send(`import ${JSON.stringify(module)};
            import {snapshot} from '${prefix}/collection-host/view-frame.mjs';
            import {installSlabFixture} from '${prefix}/tests/worker-fixture.mjs';
            installSlabFixture(snapshot);`, 'text/javascript');
        }
        return send(`import ${JSON.stringify(module)}; import '${prefix}/tests/worker-fixture.mjs';`, 'text/javascript');
      }
      case '/tests/worker-fixture.mjs': return script(fixture);
      case '/collection-host/collection-worker.mjs':
        return Response.redirect(new URL(`${prefix}/${worker}${request.search}`, url));
      case '/store/collection-host/collection-worker.mjs': {
        const seed = request.searchParams.get('seed');
        if (!seed) return sharedScript(worker);
        const script = await mutant(seed);
        return send(dev ? script : await releaseMutant(script), 'text/javascript');
      }
      case '/host/web-js/typed-slab.js':
        codecFetches++;
        if (codecFailure === 'pageCodec') return pageFailure('pageCodec', 'host/web-js/typed-slab.js');
        return codecResponse(dev ? await measuredCodec() : Bun.file(join(root, codec)), 'codecDependency');
      case '/store/collection-host/viewport-slab.mjs':
        if (codecFailure === 'pageAdapter') return pageFailure('pageAdapter', 'store/collection-host/viewport-slab.mjs');
        if (observeReceipt) {
          const body = await Bun.file(join(root, adapter)).text();
          const entry = 'pack(bytes) {';
          if (body.split(entry).length !== 2) throw Error('receipt probe must match the packer entry once');
          return codecResponse(body.replace(entry, `${entry}\n      globalThis.checkSlabReceipt?.(bytes);`), 'codecLoad');
        }
        return codecResponse(Bun.file(join(root, adapter)), 'codecLoad');
      case '/store/collection-host/projected-view.mjs':
        selectorFetches++;
        return await pageFailure('pageSelector', 'store/collection-host/projected-view.mjs') ??
          script('store/collection-host/projected-view.mjs');
      case '/collection-host/view-frame.mjs':
        return Response.redirect(new URL(`${prefix}/${frame}${request.search}`, url));
      case '/store/collection-host/view-frame.mjs':
        frameFetches++;
        frameURLs.push(path + request.search);
        if (codecFailure === 'workerFrame' && ++setupReads === 2) {
          const body = await sharedScript(frame).text();
          return send(`throw {kind: 'HostFailure', reason: 'load the worker frame again'};\n${body}`, 'text/javascript');
        }
        return sharedScript(frame);
      case '/store/collection-host/collection.wasm':
        fetched++;
        return send(Bun.file(product(dev ? 'debug' : 'web', projected)), 'application/wasm');
      case '/web-host/file-layer.mjs':
      case '/store/web-host/file-layer.mjs': return script('store/web-host/file-layer.mjs');
      case '/store-only/worker.mjs': return script('store/web-host/worker.mjs');
      case '/store-only/session.mjs': return script('store/web-host/session.mjs');
      case '/store-only/file-layer.mjs': return script('store/web-host/file-layer.mjs');
      case '/store-only/store.wasm': {
        const wasm = Buffer.from(await Bun.file(storeBuild).arrayBuffer());
        // An empty-name custom section adds 100 bytes without changing runtime behavior.
        return send(growStore ? Buffer.concat([wasm, Uint8Array.of(0, 98), new Uint8Array(98)]) : wasm, 'application/wasm');
      }
      default: return new Response(null, {status: 404});
    }
  }});
  return {site, fetched: () => fetched, frameFetches: () => frameFetches,
    codecFetches: () => codecFetches, selectorFetches: () => selectorFetches, codecURLs, frameURLs,
    failCodec: seed => { codecFailure = seed; setupReads = 0; }};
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
      const reference = ['referenceSchedules', 'viewQueue', 'viewHandover', 'viewTypedSlab'].includes(method);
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

  for (const [build, prefix] of [['release', ''], ['development', '/dev']]) {
    test(`${engine} recovers projected view binding and setup in ${build}`, async () => {
      const {site, failCodec, frameURLs, selectorFetches, codecFetches} = server({projected: true});
      const watched = server({cacheCodec: true, observeReceipt: true, projected: true});
      try {
        await withContext(engine, async context => {
          const run = (seed, origin = site.url.href) => sourceCase(context, origin, prefix, 'viewTypedSlab',
            `slab-${engine}-${build}-${seed}`, seed);
          const before = [selectorFetches(), codecFetches()];
          await run('canonicalInvocation');
          expect([selectorFetches(), codecFetches()]).toEqual(before);
          const errors = [];
          for (const seed of ['windowImportScripts', 'zeroPushLease', 'zeroWasmPushLease', 'futureDeleteLease',
            'nullDeletePush', 'nullDeletePushPlain', 'refusedPush', 'refusedPushPlain',
            'markerPushPlain', 'slabPushPlain', 'markerOpenPlain', 'slabOpenPlain',
            'overrunWasmOpen', 'overrunWasmOpenFull', 'emptyFields', 'fieldGetters', 'tupleGetter', 'workerFrame', 'workerFrameCold']) {
            try {
              const start = frameURLs.length;
              failCodec(seed);
              await run(seed);
              if (seed === 'workerFrame') expect(frameURLs.slice(start)).toEqual([`/${frame}`, `/${frame}`, `/${frame}?r=1`]);
              if (seed === 'workerFrameCold') expect(frameURLs.slice(start)).toEqual([`/${frame}`, `/${frame}`]);
            } catch (error) { errors.push(error.message); }
          }
          await refuse(() => run('overrunWasmOpenKept'), 'the overrun open stranded its confirmed lease');
          await refuse(() => run('overrunWasmOpenFullKept'), 'maintenance failed');
          await run('idOnly', watched.site.url.href);
          await refuse(() => run('idOnlyCopy', watched.site.url.href), 'projected receipt copied Wasm bytes');
          expect(errors).toEqual([]);
        });
      } finally {
        watched.site.stop(true);
        site.stop(true);
      }
    }, 120000);

    test(`${engine} transfers direct viewport slabs in ${build}`, async () => {
      const {site, codecFetches, selectorFetches, failCodec} = server({projected: true});
      try {
        await withContext(engine, async context => {
          const run = (tag, seed) => sourceCase(context, site.url.href, prefix, 'viewTypedSlab',
            `slab-${engine}-${build}-${tag}`, seed);
          const before = codecFetches();
          const selectors = selectorFetches();
          const errors = [];
          await run('import', 'import').catch(error => errors.push(error.message));
          await run('credit', 'credit').catch(error => errors.push(error.message));
          expect(selectorFetches()).toBe(selectors);
          expect(codecFetches()).toBe(before);
          for (const seed of ['nested', 'nullableUnit', 'wideProjection']) {
            const counts = [selectorFetches(), codecFetches()];
            await run(seed, seed).catch(error => errors.push(error.message));
            const fetches = [selectorFetches() - counts[0], codecFetches() - counts[1]];
            if (fetches.some(Boolean)) errors.push(`${seed} fetched selector/codec ${fetches}, expected 0,0`);
          }
          await run('shortAbort', 'shortAbort');
          const recovery = {};
          for (const seed of [
            'corrupt', 'stale', 'grant', 'revision', 'pool', 'missing', 'extra', 'live', 'liveMissing', 'range', 'snapshot',
            'abort', 'open', 'truncated', 'shortLease', 'move_to', 'return_credit', 'oversize', 'queuedDemand',
            'invocation', 'full', 'explicitFull', 'explicitFullUnit', 'u32',
            'openHeader', 'openWrongGrant', 'openZeroLease', 'openWrongLease', 'moveWrongLease',
            'stalePush', 'crossRealm', 'demandType', 'taggedDemand', 'cancelQueued', 'explicitFullPlain',
            'sharedDemand', 'idleClose',
            'growingLookup', 'openSlabLease', 'openWrongLeaseLarge', 'replayedOpen', 'replayedOpenLarge', 'creditWrongLease',
            'backwardHead', 'backwardHeadPlain', 'codecLoad', 'codecDependency', 'shortWasmOpen', 'emptyOpenLease', 'staleCredit',
            'supersededCredit', 'futurePush', 'zeroPush', 'quietSlab', 'shortOversize', 'truncatedQueuedOpen',
            'packedWrongLease', 'missingConfirmedLease', 'zeroConfirmedLease', 'zeroWasmLease', 'queuedOpens',
            'repairReset', 'repairResetPlain', 'repairResetSame', 'repairResetSamePlain',
            'staleMove', 'staleMovePlain', 'supersededMove', 'sharedMove', 'pageSelector', 'pageAdapter', 'pageCodec',
          ]) {
            try {
              failCodec(seed);
              const reading = await run(seed, seed);
              if (reading?.closeRequests) recovery[seed] = reading;
            }
            catch (error) { errors.push(error.message); }
          }
          if (errors.length) throw Error(errors.join('\n'));
          await refuse(() => run('growingLookupDouble', 'growingLookupDouble'), 'lookup reservation and copy lengths');
          console.log(`${engine} ${build} slab ${JSON.stringify(await run('normal'))}`);
          console.log(`${engine} ${build} recovery ${JSON.stringify(recovery)}`);
          await refuse(() => run('copied', 'copied'), 'slab buffer was not detached');
          await refuse(() => run('metadataCopied', 'metadataCopied'), 'receipt metadata buffer was not detached');
          if (prefix) await refuse(() => run('deep', 'deep'), 'edit codec visits captured=1 validated=3 written=1 decoded=1');
          const cold = server({cacheCodec: true, observeReceipt: true, projected: true});
          try {
            await sourceCase(context, cold.site.url.href, prefix, 'viewTypedSlab',
              `slab-${engine}-${build}-cold-codec`, 'idOnly');
            expect(cold.codecURLs).toEqual([`/${adapter}`, `/${codec}`]);
            await sourceCase(context, cold.site.url.href, prefix, 'viewTypedSlab',
              `slab-${engine}-${build}-split-codec-key`, 'initialCodecNonce');
            expect(cold.codecURLs.slice(2)).toEqual([`/${adapter}?r=0`, `/${codec}?r=0`]);
          } finally { cold.site.stop(true); }
        });
      } finally { site.stop(true); }
    }, 300000);
  }

  test(`${engine} collection grants and the unchanged owner over OPFS`, async () => {
    const missing = await browserMissing(engine);
    if (missing) throw Error(`${engine} is required: ${missing}`);
    const started = performance.now(), {site, fetched, frameFetches} = server(), results = {};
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
          const before = frameFetches();
          for (const args of cases) {
            try { await run(...args); }
            catch (error) { failed.push(error.message); }
          }
          expect(failed).toEqual([]);
          expect(frameFetches() - before).toBe(0);
          const seeds = [
            await refuse(() => run('maintenanceTrap', 'landed', false, 'landed'), 'the landed apply was answered HostFailure'),
            await refuse(() => run('maintenanceTrap', 'sweep-seed', true, 'closedEndpoint'), 'a closed port stopped the standing failure sweep'),
            await refuse(() => run('terminalClose', 'overtaking-close', 'overtakingClose'), 'close overtook a posted barrier'),
            await refuse(() => run('uncertainCommit', 'uncertain-reply', 'uncertain'), 'the uncertain commit was answered as a definite outcome'),
            await refuse(() => run('regrant', 'forgotten-grant-end', 'forgottenGrantEnd'), 'the open worker refused its next source grant'),
            await refuse(() => run('regrant', 'refusal-epoch', 'refusalEpoch'), 'the stale open reply lost its epoch fields'),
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

function imports(script) {
  const found = [];
  function add(source, dynamic) {
    if (source.type === 'ConditionalExpression') {
      add(source.consequent, dynamic);
      add(source.alternate, dynamic);
      return;
    }
    let path;
    if (source.type === 'Literal') path = source.value;
    else if (dynamic && source.type === 'TemplateLiteral') {
      const [head, tail] = source.quasis;
      if (source.quasis.length === 2 && head.value.cooked.endsWith('?r=') && !tail.value.cooked) {
        path = head.value.cooked;
      }
    }
    if (typeof path !== 'string' || !path.startsWith('.')) throw Error('unresolved publication import');
    found.push({path: path.split(/[?#]/, 1)[0], dynamic});
  }
  const global = node => node.type === 'MemberExpression' && ['globalThis', 'self', 'window'].includes(node.object.name);
  const named = (node, name) => node?.type === 'Identifier' ? node.name === name :
    global(node) && (node.computed ? node.property.value : node.property.name) === name;
  // A fetch reference resolves only as a direct call or a call through `call` or `apply`.
  function fetched(parent, key, grand) {
    if (parent?.type === 'CallExpression' && key === 'callee') return parent.arguments[0];
    if (parent?.type !== 'MemberExpression' || key !== 'object' || parent.computed ||
        grand?.type !== 'CallExpression' || grand.callee !== parent) return;
    const [, second] = grand.arguments;
    if (parent.property.name === 'call') return second;
    if (parent.property.name === 'apply' && second?.type === 'ArrayExpression') return second.elements[0];
  }
  function visit(node, parent, key, grand) {
    if (Array.isArray(node)) return node.forEach(child => visit(child, parent, key, grand));
    if (!node || typeof node.type !== 'string') return;
    if (node.type === 'ImportExpression') add(node.source, true);
    if (node.source && ['ImportDeclaration', 'ExportNamedDeclaration', 'ExportAllDeclaration'].includes(node.type)) {
      add(node.source, false);
    }
    // A computed global name could be fetch, so only a literal one resolves.
    if (global(node) && node.computed && node.property.type !== 'Literal') throw Error('unresolved publication fetch');
    // A pattern key reads its property, so a key that is or could be 'fetch' is refused.
    if (key === 'key' && grand?.type === 'ObjectPattern' &&
        (node.value === 'fetch' || (parent.computed && node.type !== 'Literal'))) throw Error('unresolved publication fetch');
    // A key names a property, except in a pattern, where it reads one.
    const name = key === 'key' && !parent.computed && grand?.type !== 'ObjectPattern' ||
      key === 'property' && !parent.computed && parent.type === 'MemberExpression';
    if (named(node, 'fetch') && !name) {
      const url = fetched(parent, key, grand), base = url?.arguments?.[1];
      if (url?.type !== 'NewExpression' || url.callee.name !== 'URL' ||
          base?.object?.type !== 'MetaProperty' || base.property.name !== 'url') {
        throw Error('unresolved publication fetch');
      }
      add(url.arguments[0], true);
    }
    for (const [field, child] of Object.entries(node)) {
      if (child && typeof child === 'object') visit(child, node, field, parent);
    }
  }
  visit(parseAst(script));
  return found;
}

async function buildStoreWasm() {
  const directory = await mkdtemp(join(target, 'store-only-control-'));
  try {
    const build = Bun.spawn(['cargo', 'build', '--locked', '-p', 'exact-store-web-host',
      '--profile', 'web', '--target', 'wasm32-unknown-unknown', '--target-dir', directory],
    {cwd: root, env: {...process.env, CARGO_INCREMENTAL: '0'}, stdout: 'ignore', stderr: 'pipe'});
    const diagnostic = await new Response(build.stderr).text();
    if (await build.exited !== 0) throw Error(`build stand-alone store control: ${diagnostic}`);
    return Buffer.from(await Bun.file(join(directory, 'wasm32-unknown-unknown/web/exact_store_web_host.wasm')).arrayBuffer());
  } finally { await rm(directory, {recursive: true, force: true}); }
}

test('the Wasm view port size assertion refuses a tagged request and lease pair', async () => {
  const source = await Bun.file(join(root, 'store/collection-host/src/view.rs')).text();
  const first = '#[derive(Default)]\npub(crate) struct ViewPort {';
  const last = 'const _: () = assert!(size_of::<ViewPort>() == 16);';
  const niche = 'Option<(u64, std::num::NonZeroU64)>';
  for (const anchor of [first, last, niche]) {
    if (source.split(anchor).length !== 2) throw Error(`ViewPort anchor must match once: ${anchor}`);
  }
  const declaration = source.slice(source.indexOf(first), source.indexOf(last) + last.length);
  const directory = await mkdtemp(join(tmpdir(), 'exact-view-port-'));
  try {
    // The repository root selects the pinned toolchain, which builds for the Wasm target.
    const build = async text => {
      await Bun.write(join(directory, 'port.rs'), `${text}\n`);
      const rustc = Bun.spawnSync(['rustc', '--edition=2021', '--crate-type=lib', '--target', 'wasm32-unknown-unknown',
        '-A', 'dead_code', '--out-dir', directory, join(directory, 'port.rs')], {cwd: root, stdout: 'pipe', stderr: 'pipe'});
      return [rustc.exitCode, rustc.stderr.toString()];
    };
    expect(await build(declaration)).toEqual([0, '']);
    const [status, diagnostic] = await build(declaration.replace(niche, 'Option<(u64, u64)>'));
    expect(status).not.toBe(0);
    expect(diagnostic).toContain('assertion failed: size_of::<ViewPort>() == 16');
  } finally { await rm(directory, {recursive: true, force: true}); }
});

test('same-build store and collection publications report Brotli bytes', async () => {
  const release = releaseScripts();
  async function served(grow) {
    const {site} = server({growStore: grow});
    try {
      const response = await fetch(new URL('/store-only/store.wasm', site.url));
      if (!response.ok) throw Error(`store-only Wasm HTTP ${response.status}`);
      return Buffer.from(await response.arrayBuffer());
    } finally { site.stop(true); }
  }
  // The store-only publication is the prepared build, measured and compared as the test server serves it.
  const published = await served(false);
  const contents = async file => file === storeAsset ? published :
    release.get(file) ?? Buffer.from(await Bun.file(file).arrayBuffer());
  const sizes = new Map();
  const compressed = bytes => brotliCompressSync(bytes, {params: {
    [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_LGWIN]: 22,
  }}).byteLength;
  async function brotli(file) {
    if (!sizes.has(file)) sizes.set(file, contents(file).then(compressed));
    return sizes.get(file);
  }
  const total = async paths => (await Promise.all([...paths].map(brotli))).reduce((sum, count) => sum + count, 0);
  const overflow = (name, bytes, limit) => bytes > limit ?
    `${name} publication exceeds ${limit} Brotli bytes: ${bytes}` : null;
  const storeLimit = 62513;
  const scripts = shared.map(file => join(root, file));
  const [workerBytes, frameBytes] = await Promise.all(scripts.map(brotli));
  const sharedScripts = workerBytes + frameBytes;
  const collectionURL = resolve(root, 'store/collection-host/collection.wasm');
  const [canonicalWasm, projectedWasm] = [product('web', false), product('web')];
  expect(() => imports('import("./" + moduleName)')).toThrow('unresolved publication import');
  expect(() => imports('fetch(asset)')).toThrow('unresolved publication fetch');
  // A publication serves the collection Wasm build it selects at collection.wasm.
  async function graph(roots, includes = () => true, read = contents, collectionWasm = projectedWasm) {
    const seen = new Set();
    async function visit(file) {
      if (file === collectionURL) file = collectionWasm;
      if (seen.has(file)) return;
      seen.add(file);
      if (file.endsWith('.wasm')) return;
      for (const {path, dynamic} of imports((await read(file)).toString())) {
        const to = resolve(dirname(file), path);
        if (includes(file, to, dynamic)) await visit(to);
      }
    }
    for (const entry of roots) await visit(entry);
    return seen;
  }
  const owner = join(root, 'store/web-host/owner.mjs');
  const fileLayer = join(root, 'store/web-host/file-layer.mjs');
  const projection = [selector, adapter, codec].map(file => join(root, file));
  const canonicalEdge = (from, to, dynamic) => !(dynamic &&
    ((from === scripts[0] && to === projection[1]) || (from === scripts[1] && to === projection[0])));
  const workerStatic = await graph([scripts[0]], (_from, _to, dynamic) => !dynamic);
  const workerCanonical = await graph([scripts[0]], canonicalEdge, contents, canonicalWasm);
  const canonical = await graph([...scripts, owner], canonicalEdge, contents, canonicalWasm);
  const projected = await graph([...scripts, owner]);
  const storeOnly = await graph([join(root, 'store/web-host/worker.mjs'), owner]);
  const workerGraphBytes = await total(workerStatic);
  const collection = await total(canonical);
  const projectedBytes = await total(projected);
  // The viewport delta is the projected scripts plus the projected Wasm build's bytes over the canonical one.
  const slab = projectedBytes - collection;
  const store = await total(storeOnly);
  expect([...workerCanonical]).toContain(fileLayer);
  expect([...storeOnly]).toContain(fileLayer);
  expect(projected.difference(canonical)).toEqual(new Set([...projection, projectedWasm]));
  expect(canonical.difference(projected)).toEqual(new Set([canonicalWasm]));
  expect(storeOnly.has(storeAsset)).toBe(true);
  for (const file of projection) {
    expect(projected.has(file)).toBe(true);
    expect(canonical.has(file)).toBe(false);
    expect(storeOnly.has(file)).toBe(false);
  }
  // The canonical build neither encodes headers for nor queues the projected open (12) and correlated cancel (11).
  async function probe(file, op) {
    const module = await WebAssembly.compile(await Bun.file(file).arrayBuffer()), host = {};
    for (const {module: from, name} of WebAssembly.Module.imports(module)) {
      (host[from] ??= {})[name] = () => { throw Error(`the queue check called host ${name}`); };
    }
    const {exports} = await WebAssembly.instantiate(module, host);
    const handle = exports.collection_new(), raw = exports.collection_raw(handle);
    const start = exports.input(raw, 16);
    if (!start) throw Error('no input buffer');
    const body = exports.collection_input(raw, op, 0x0102030405060708n, 0n, 0);
    if (!body) throw Error(`no input for operation ${op}`);
    const header = [...new Uint8Array(exports.memory.buffer, start, body - start)];
    return {header, queued: exports.collection_push(handle, 1) === 0};
  }
  const canonicalOnly = async file => {
    const [open, cancel, canonical, move] = await Promise.all([12, 11, 7, 8].map(op => probe(file, op)));
    const ok = !open.queued && open.header.join() === '12' &&
      !cancel.queued && cancel.header.join() === '11' &&
      canonical.queued && canonical.header.join() === '7' &&
      move.queued && move.header.join() === '8,1,2,3,4,5,6,7,8';
    return ok ? null : 'canonical collection Wasm handles a projected view operation';
  };
  expect(await canonicalOnly(projectedWasm)).toBe('canonical collection Wasm handles a projected view operation');
  expect(await Promise.all([12, 11, 7, 8].map(op => probe(projectedWasm, op)))).toEqual([
    {header: [12, 1, 2, 3, 4, 5, 6, 7, 8], queued: true},
    {header: [11, 1, 2, 3, 4, 5, 6, 7, 8], queued: true},
    {header: [7], queued: true},
    {header: [8, 1, 2, 3, 4, 5, 6, 7, 8], queued: true},
  ]);
  let lines = 0;
  for (const script of scripts) lines += (await Bun.file(script).text()).trimEnd().split('\n').length;
  // Each ceiling is its base plus [bytes, reason] growth.
  const combinedGrow = [
    [2002, 'The all-inline publication measures 132,189 Brotli bytes on macOS, where this row runs, and 132,045 on Linux. Every collection checks the stored layout and dispatches on the mark in its store-generic paths. Moving the dispatch out of those paths would require a second copy behind a type-erased store. A marked schema links the layout comparison, record codec, row fill, patch completion and hash through APART, adding 6,414 bytes.'],
    [1320, 'The all-inline publication measures 133,509 Brotli bytes on macOS and 133,492 on Linux. An open checks the stored ownership and field set of each collection, key and order encodings are bounded as they are written, a repeated binary delivery answers with the committed head, and a resumed image says whether it is durable (LLP 1172.026.005 §§3 to 6). The store in the same module checks its pool\'s file names and each log record\'s length, takes back file hand-outs a worker abandoned and opens at the epoch its caller gives (LLP 1172.026.004.000 §§1, 5 and 6). The lease registry by directory, the refusal of another kind of store and layout editing are not in this publication: a browser store cannot reach them.'],
    [-450, 'The canonical collection Wasm is its own link unit without the projected open, the correlated cancel, their request headers, or the confirmed-lease reply, which the projected build carries in 433 more Brotli bytes on macOS. That allowance moves to the viewport delta.'],
  ];
  const combinedLimit = combinedGrow.reduce((sum, [bytes]) => sum + bytes, 130187);
  const viewportLimit = [
    [450, 'The viewport delta counts the projected collection Wasm over the canonical one: the projected open, the correlated cancel, their request headers, and the confirmed-lease reply.'],
  ].reduce((sum, [bytes]) => sum + bytes, 7500);
  const projectedLimit = 141009;
  expect(projectedLimit).toBe(combinedLimit + viewportLimit);
  const readings = [
    ['collection worker', workerGraphBytes, 3882], ['shared scripts', sharedScripts, 5742],
    ['store-only', store, storeLimit], ['canonical collection', collection, combinedLimit],
    ['viewport codec', slab, viewportLimit], ['projected collection', projectedBytes, projectedLimit],
  ];
  for (const [name, , limit] of readings) expect(overflow(name, limit + 1, limit)).toContain(`${name} publication exceeds`);
  const adapterFile = projection[1];
  const seeded = async load => {
    const seed = `${await contents(adapterFile)}\n${load};`;
    return [seed, await graph([...scripts, owner], undefined, file => file === adapterFile ? seed : contents(file))];
  };
  const asset = "new URL('../web-host/store.wasm', import.meta.url)";
  for (const fetch of ['fetch', 'globalThis.fetch', 'self.fetch', 'window.fetch']) {
    for (const load of [`${fetch}(${asset})`, `${fetch}.call(globalThis, ${asset})`, `${fetch}.apply(self, [${asset}])`]) {
      const [seed, graphed] = await seeded(load);
      const bytes = await total(graphed) - await brotli(adapterFile) + compressed(seed);
      expect(overflow('projected collection', bytes, projectedLimit))
        .toBe(`projected collection publication exceeds ${projectedLimit} Brotli bytes: ${bytes}`);
      expect(graphed.difference(projected)).toEqual(new Set([storeAsset]));
    }
    for (const load of [`${fetch}(asset)`, `${fetch}.call(globalThis, asset)`, `${fetch}.bind(self)(${asset})`,
      `const load = ${fetch}; load(${asset})`, `[${fetch}][0](${asset})`, `Reflect.apply(${fetch}, self, [${asset}])`,
      `const {fetch: load} = globalThis; load(${asset})`, `const {'fetch': load} = globalThis; load(${asset})`,
      `const {['fetch']: load} = self; load(${asset})`, `const {[name]: load} = window; load(${asset})`,
      `self['fet' + 'ch'](${asset})`]) {
      expect(() => imports(load)).toThrow('unresolved publication fetch');
    }
  }
  const [, extra] = await seeded("fetch.call(globalThis, new URL('./extra.wasm', import.meta.url))");
  expect(extra.difference(projected)).toEqual(new Set([join(root, 'store/collection-host/extra.wasm')]));
  expect(imports("const response = {fetch: 1}.fetch, {'other': kept} = globalThis; class Loader { fetch() {} }")).toEqual([]);
  const failures = readings.map(reading => overflow(...reading)).filter(Boolean);
  const canonicalFailure = await canonicalOnly(canonicalWasm);
  if (canonicalFailure) failures.push(canonicalFailure);
  const [control, grown] = await Promise.all([buildStoreWasm(), served(true)]);
  const mismatch = bytes => bytes.equals(control) ? null : 'store-only Wasm differs from the stand-alone control';
  expect(grown.length).toBe(published.length + 100);
  const grownStore = store - await brotli(storeAsset) + compressed(grown);
  expect(overflow('store-only', grownStore, storeLimit)).toBeNull();
  expect(mismatch(grown)).toBe('store-only Wasm differs from the stand-alone control');
  const storeFailure = mismatch(published);
  if (storeFailure) failures.push(storeFailure);
  if (workerCanonical.has(scripts[1])) failures.push('canonical collection worker imports the view frame');
  // The line ceiling is its base plus [lines, reason] growth.
  const lineLimit = [
    [5, 'A refused projected open cancels any lease Wasm opened for its request, and the frame reads each nullable type pair once.'],
    [13, 'A cancel the queue cannot take stays pending for the next view open, a refused push retires its lease, and a canonical frame refuses a projected envelope or an empty row body and retires any validated open lease on refusal.'],
  ].reduce((sum, [count]) => sum + count, 584);
  if (lines > lineLimit) failures.push(`shared scripts exceed ${lineLimit} source lines: ${lines}`);
  for (const file of [canonicalWasm, projectedWasm]) {
    const module = await WebAssembly.compile(await Bun.file(file).arrayBuffer());
    const exports = WebAssembly.Module.exports(module).map(({name}) => name);
    for (const name of ['get', 'get_many', 'range', 'commit', 'space', 'backpressure_count', 'session_new']) {
      expect(exports).not.toContain(name);
    }
  }
  const [canonicalRaw, projectedRaw] = [canonicalWasm, projectedWasm].map(file => Bun.file(file).size);
  console.log(`collection publication: store-only=${store} B; canonical=${collection} B; projected=${projectedBytes} B; viewport delta=${slab} B; collection Wasm canonical=${await brotli(canonicalWasm)} B (${canonicalRaw} raw), projected=${await brotli(projectedWasm)} B (${projectedRaw} raw); shared scripts=${sharedScripts} B (${lines} lines); worker with static imports=${workerGraphBytes} B; worker=${workerBytes} B; frame=${frameBytes} B`);
  expect(failures).toEqual([]);
}, 180000);
