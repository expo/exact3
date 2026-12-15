// Page-controlled backing-store render scale (`maxPixelRatio`, `renderScale`, live `renderScale(...)`):
// validates options before spawning the worker or acquiring page resources, strips scale options
// from workerOptions (preserving device seams), computes `min(devicePixelRatio, maxPixelRatio) * renderScale`,
// updates live via awaited `resize` with rollback on worker refusal (`E0106`), reacts to DPR changes
// without altering CSS pointer coordinates, and verifies W1 seeded mutations.
// `bun test game/web/tests/render-scale.test.mjs`
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { pageSeams } from '../pages.mjs';
import { compile, turns } from './lifecycle-cases.mjs';

const hostSource = await readFile('game/web/host.mjs', 'utf8');
const workerSource = await readFile('game/web/worker.mjs', 'utf8');
const flags = { LOOKS: false, FRAME_RATE: false, SOUND: false, ASSETS: false, MARKS: false, BRIDGE: false, EMBED: false, GAMEPAD: false, OS_TEXT: false };

function target() {
  const map = new Map();
  return {
    addEventListener(type, fn, options) {
      if (options?.signal?.aborted) return;
      const set = map.get(type) ?? map.set(type, new Set()).get(type);
      set.add(fn);
      options?.signal?.addEventListener('abort', () => set.delete(fn), { once: true });
    },
    removeEventListener(type, fn) { map.get(type)?.delete(fn); },
    dispatch(type, event = {}) { for (const fn of [...(map.get(type) ?? [])]) fn(event); },
    count() { let n = 0; for (const set of map.values()) n += set.size; return n; },
  };
}

function harness({ source = hostSource, dpr = 2, width = 1280, height = 832, refuseResize = () => '', embed = false, hold = () => false, timers = {} } = {}) {
  const win = target(), doc = Object.assign(target(), { hidden: false, querySelector: () => null });
  const canvas = Object.assign(target(), {
    focus() {}, setPointerCapture() {}, dataset: {},
    getBoundingClientRect: () => ({ left: 10, top: 20, width, height }),
    transferControlToOffscreen: () => ({}),
  });
  const workers = [], queries = [], errors = [];
  class Worker {
    constructor() { this.sent = []; this.terminated = 0; workers.push(this); }
    postMessage(data) {
      this.sent.push(data);
      if (hold(data)) return;
      const err = data.type === 'resize' ? refuseResize(data.facts) : '';
      queueMicrotask(() => this.onmessage?.({ data: { type: 'reply', id: data.id, result: {}, error: err } }));
    }
    terminate() { this.terminated++; }
  }
  const env = {
    ...flags, ...timers, EMBED: embed, Worker, window: win, document: doc, navigator: {}, performance,
    record: (type, data) => ({ type, ...data }),
    console: { error: e => errors.push(String(e)) },
    ResizeObserver: class { observe() {} disconnect() {} },
    matchMedia: () => { const m = target(); queries.push(m); return m; },
  };
  Object.defineProperty(env, 'devicePixelRatio', { get: () => dpr, configurable: true });
  const open = compile(source.replace('PAGE_KEYS_SETUP', 'const keys = {};').replaceAll('import(', 'loadModule('), env, 'open');
  return {
    open: (options = {}) => open(canvas, options),
    canvas,
    workers,
    errors,
    setDpr(next) { dpr = next; queries.at(-1)?.dispatch('change'); },
    setSize(w, h) { width = w; height = h; },
    listeners: () => win.count() + doc.count() + canvas.count(),
  };
}

async function runScaleBehavior(mutate = s => s) {
  const source = mutate(hostSource);

  // 1. Defaults preserve full devicePixelRatio and strip scale options from workerOptions.
  {
    const h = harness({ source, dpr: 2 });
    const game = await h.open({ held: true });
    const start = h.workers[0].sent.find(m => m.type === 'start');
    assert.deepEqual(start.facts, { width: 1280, height: 832, ratio: 2 });
    assert.equal('maxPixelRatio' in start.options, false);
    assert.equal('renderScale' in start.options, false);
    assert.deepEqual(await game.renderScale(), { maxPixelRatio: Infinity, renderScale: 1, ratio: 2 });
    await game.close();
  }

  // 2. open(canvas, { maxPixelRatio, renderScale }) computes min(dpr, maxPixelRatio) * renderScale
  //    without changing CSS width/height or pointer CSS coordinates, and strips both from workerOptions.
  {
    const h = harness({
      source, dpr: 2, width: 1280, height: 832,
      refuseResize: f => Math.round(f.width * f.ratio) > 8192 ? 'E0106: invalid size; fix: keep target within 8192 pixels' : '',
    });
    const game = await h.open({ maxPixelRatio: 1.5, renderScale: 0.5 });
    const start = h.workers[0].sent.find(m => m.type === 'start');
    assert.deepEqual(start.facts, { width: 1280, height: 832, ratio: 0.75 });
    assert.equal('maxPixelRatio' in start.options, false);
    assert.equal('renderScale' in start.options, false);

    // Pointer input remains in CSS points regardless of backing-store scale.
    h.canvas.dispatch('pointerdown', { pointerId: 1, clientX: 110, clientY: 70, timeStamp: 1 });
    await turns();
    const ptr = h.workers[0].sent.find(m => m.type === 'input' && m.kind?.name === 'Pointer');
    assert.deepEqual(ptr.kind[0].position, [100 * 64, 50 * 64]);
    assert.deepEqual(ptr.kind[0].view_size, [1280 * 64, 832 * 64]);

    // 3. Live renderScale({ ... }) awaits resize, updates one or both fields, and skips no-op calls.
    const r1 = await game.renderScale({ maxPixelRatio: 1 });
    assert.deepEqual(r1, { maxPixelRatio: 1, renderScale: 0.5, ratio: 0.5 });
    const r2 = await game.renderScale({ renderScale: 1 });
    assert.deepEqual(r2, { maxPixelRatio: 1, renderScale: 1, ratio: 1 });
    const rNoop = await game.renderScale({ maxPixelRatio: 1, renderScale: 1 });
    assert.deepEqual(rNoop, { maxPixelRatio: 1, renderScale: 1, ratio: 1 });
    assert.deepEqual(h.workers[0].sent.filter(m => m.type === 'resize').map(m => m.facts.ratio), [0.5, 1]);

    // 4. Worker refusal (e.g., E0106 over 8192 px) rejects renderScale() without committing scale or facts,
    //    and two overlapping refused calls both reject without letting the second see the first's refused facts.
    const [refusedA, refusedB] = await Promise.allSettled([
      game.renderScale({ maxPixelRatio: 4, renderScale: 4 }),
      game.renderScale({ maxPixelRatio: 4, renderScale: 4 }),
    ]);
    assert.equal(refusedA.status, 'rejected');
    assert.equal(refusedB.status, 'rejected');
    assert.match(String(refusedA.reason), /E0106/);
    assert.match(String(refusedB.reason), /E0106/);
    assert.deepEqual(await game.renderScale(), { maxPixelRatio: 1, renderScale: 1, ratio: 1 });
    assert.equal(h.workers[0].sent.filter(m => m.type === 'resize').length, 4);

    // 4b. Zero-size canvas rejects scale mutation (no silent commit) while read-only renderScale() still works.
    h.setSize(0, 0);
    await assert.rejects(game.renderScale({ renderScale: 0.5 }), /zero canvas size.*fix:/);
    assert.deepEqual(await game.renderScale(), { maxPixelRatio: 1, renderScale: 1, ratio: 1 });
    h.setSize(1280, 832);

    // 5. Changing devicePixelRatio re-applies min(dpr, maxPixelRatio) * renderScale.
    h.setDpr(0.75);
    await turns();
    assert.deepEqual(h.workers[0].sent.filter(m => m.type === 'resize').map(m => m.facts.ratio), [0.5, 1, 8, 8, 0.75]);

    // 6. Invalid live renderScale rejects without mutating active scale or posting a resize.
    for (const bad of [{ renderScale: 0 }, { renderScale: -1 }, { renderScale: 4.5 }, { renderScale: NaN }, { renderScale: Infinity }, { renderScale: '1' }, { maxPixelRatio: 0 }, { maxPixelRatio: -2 }, { maxPixelRatio: NaN }, { maxPixelRatio: '2' }, { maxPixelRatio: 5e-324, renderScale: 0.5 }, null, [1]]) {
      await assert.rejects(game.renderScale(bad), /fix:/);
    }
    assert.deepEqual(await game.renderScale(), { maxPixelRatio: 1, renderScale: 1, ratio: 0.75 });
    assert.equal(h.workers[0].sent.filter(m => m.type === 'resize').length, 5);

    await game.close();
    await assert.rejects(game.renderScale({ renderScale: 1 }), /session closed/);
  }

  // 7. Invalid open() options reject BEFORE spawning a worker or registering any listeners.
  for (const bad of [null, [1], { maxPixelRatio: 0 }, { maxPixelRatio: -1 }, { maxPixelRatio: NaN }, { maxPixelRatio: '1' }, { renderScale: 0 }, { renderScale: -0.5 }, { renderScale: 5 }, { renderScale: Infinity }, { renderScale: NaN }, { maxPixelRatio: 5e-324, renderScale: 0.5 }]) {
    const h = harness({ source, dpr: 2 });
    await assert.rejects(h.open(bad), /fix:/);
    assert.equal(h.workers.length, 0, 'invalid open options must reject before spawning a worker');
    assert.equal(h.listeners(), 0, 'invalid open options must leave zero listeners');
  }
}

test('open and live renderScale compute min(dpr, maxPixelRatio) * renderScale, roll back on refusal, and reject invalid inputs early', () => runScaleBehavior());

test('device and pointerLock pageSeams compose cleanly with renderScale in host.mjs', () => {
  for (const game of [{ devices: true, startText: '{}' }, { devices: true, pointerLock: true, wheel: true, startText: '{}' }]) {
    const emitted = { './host.mjs': hostSource, './worker.mjs': workerSource };
    pageSeams(emitted, game);
    assert(emitted['./host.mjs'].includes('delete workerOptions.maxPixelRatio;'));
  }
});

// W1 seeded mutation refusals: breaking each invariant must fail the suite.
for (const [name, from, to] of [
  ['ignores maxPixelRatio/renderScale in size()', 'Math.min(devicePixelRatio, s.max) * s.factor', 'devicePixelRatio'],
  ['leaks maxPixelRatio/renderScale into workerOptions', 'delete workerOptions.maxPixelRatio; delete workerOptions.renderScale;', ''],
  ['accepts renderScale > 4', '|| factor > 4', ''],
  ['commits scale before worker accepts resize', "if (JSON.stringify(nextFacts) !== JSON.stringify(facts)) { await request('resize', { facts: nextFacts }); facts = nextFacts; }\n      Object.assign(scaled, chosen); resized();", "Object.assign(scaled, chosen);\n      if (JSON.stringify(nextFacts) !== JSON.stringify(facts)) { facts = nextFacts; await request('resize', { facts: nextFacts }); } resized();"],
  ['omits live resize on renderScale()', "await request('resize', { facts: nextFacts });", ''],
]) {
  test(`W1 seed refused: ${name}`, async () => {
    assert(hostSource.includes(from), `seed anchor missing: ${name}`);
    await assert.rejects(runScaleBehavior(s => s.replace(from, to)));
  });
}

for (const finish of ['reply', 'timeout']) test(`retiring an embed settles requests on ${finish}`, async () => {
  let fallback;
  const timers = {
    setTimeout(fn, ms) { assert.equal(ms, 250); fallback = fn; return 1; },
    clearTimeout() { fallback = undefined; },
  };
  const h = harness({ embed: true, timers, hold: ({ type }) => ['resize', 'state', 'stop'].includes(type) });
  const controller = new AbortController();
  const game = await h.open({ signal: controller.signal });
  const worker = h.workers[0];
  const outcomes = [];
  for (const call of [game.renderScale({ renderScale: 0.5 }), game.state()]) {
    call.then(() => outcomes.push('resolved'), error => outcomes.push(error.message));
  }
  await turns();
  assert.ok(worker.sent.some(m => m.type === 'resize'));
  controller.abort();
  controller.abort();
  const stops = worker.sent.filter(m => m.type === 'stop');
  assert.equal(stops.length, 1);
  const reply = m => worker.onmessage({ data: { type: 'reply', id: m.id, result: {} } });
  if (finish === 'reply') reply(stops[0]); else fallback();
  await turns();
  assert.equal(worker.terminated, 1);
  assert.equal(outcomes.length, 2, 'all outstanding calls settle by retirement');
  for (const outcome of outcomes) assert.match(outcome, /closed|cancelled/);
  for (const m of worker.sent) reply(m);
  worker.onerror({ preventDefault() {}, message: 'late failure' });
  await turns();
  assert.equal(outcomes.length, 2);
  assert.deepEqual(h.errors, []);
  const replacement = harness({ embed: true });
  const reopened = await replacement.open();
  assert.equal((await reopened.renderScale({ renderScale: 0.5 })).ratio, 1);
  await reopened.close();
});
