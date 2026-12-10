// Cross-thread event.timeStamp capture and clock-origin rebasing across both
// the plain `input` path (`host.mjs`) and the `devices` path (`device-seams.mjs`)
// into `worker.mjs` -> `wasm.stamp(pointer, rebasedMs)` (LLP 1221.000 D3.2).
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { pageSeams } from '../pages.mjs';
import { compile, gameWorker, turns } from './lifecycle-cases.mjs';
import { element, pointer } from './device-harness.mjs';

const hostSource = await readFile('game/web/host.mjs', 'utf8');
const workerSource = await readFile('game/web/worker.mjs', 'utf8');
const refusalSource = await readFile('game/web/refusal.mjs', 'utf8');
const flags = { LOOKS: false, SOUND: false, ASSETS: false, MARKS: false, EMBED: false, BRIDGE: false, GAMEPAD: false, OS_TEXT: false };

function makeTarget() {
  const map = new Map();
  return {
    addEventListener(type, fn, opts) {
      const set = map.get(type) ?? map.set(type, new Set()).get(type);
      set.add(fn);
      opts?.signal?.addEventListener('abort', () => set.delete(fn), { once: true });
    },
    removeEventListener(type, fn) { map.get(type)?.delete(fn); },
    contains(other) { return other === this; },
    dispatch(type, fields = {}) {
      const event = { target: this, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }, ...fields };
      for (const fn of [...(map.get(type) ?? [])]) fn(event);
      return event;
    },
  };
}

async function runHostAndWorker({ devices, held, mutateHost = s => s, mutateWorker = s => s }) {
  const built = { './host.mjs': hostSource, './worker.mjs': workerSource };
  pageSeams(built, { name: 'ts', devices, pointerLock: devices, wheel: devices, startText: '{}', keys: { KeyW: 'up' } });
  const winOrigin = 1_000_000.0, workerOrigin = 1_000_050.0;
  const stamps = [];
  let workerPort;
  class Worker {
    constructor() {
      workerPort = gameWorker(mutateWorker(built['./worker.mjs']), {
        refusalSource,
        receive: data => this.onmessage({ data }),
        env: { performance: { timeOrigin: workerOrigin, now: () => 9999.0, mark() {} } },
        wasm: () => ({
          stamp: (_, at) => { stamps.push(at); },
          devices_epoch: () => 0,
          devices_wants: () => 1,
          devices_key: () => 0,
          devices_button: () => 0,
          devices_pointer: () => 0,
          devices_focus: () => 0,
          devices_lock: () => 0,
          devices_motion: () => 0,
          devices_wheel: () => 0,
        }),
      });
    }
    postMessage(data) { workerPort.env.onmessage({ data }); }
    terminate() {}
  }
  const win = makeTarget(), doc = Object.assign(makeTarget(), { hidden: false, querySelector: () => null });
  const canvas = element('canvas');
  Object.assign(canvas, {
    focus() {}, setPointerCapture() {}, dataset: {},
    getBoundingClientRect: () => ({ left: 10, top: 20, width: 400, height: 300 }),
    transferControlToOffscreen: () => ({}),
    requestPointerLock: () => { doc.pointerLockElement = canvas; doc.dispatch('pointerlockchange'); },
  });
  const env = {
    ...flags, Worker, window: win, document: doc, navigator: {}, devicePixelRatio: 1,
    performance: { timeOrigin: winOrigin, now: () => 777.0, mark() {} },
    record: (type, data) => ({ type, ...data }),
    console: { error() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    matchMedia: () => makeTarget(),
  };
  const open = compile(mutateHost(built['./host.mjs']), env, 'open');
  const game = await open(canvas, { held, onError(err) { throw Error(String(err)); } });
  await turns();
  return { game, canvas, doc, stamps };
}

test('plain input path captures event.timeStamp and rebases across clock origins', async () => {
  const { canvas, stamps } = await runHostAndWorker({ devices: false, held: false });
  canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 120.5 });
  canvas.dispatch('pointerdown', { ...pointer(1, 1), timeStamp: 135.25 });
  await turns();
  // originDelta = 1_000_000 - 1_000_050 = -50.0 ms
  assert.deepEqual(stamps, [70.5, 85.25]);
});

test('device path captures event.timeStamp and rebases across clock origins', async () => {
  const { canvas, stamps } = await runHostAndWorker({ devices: true, held: false });
  canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 200.0 });
  canvas.dispatch('pointerdown', { ...pointer(1, 1), timeStamp: 215.75 });
  await turns();
  // pointerdown sends Pointer + Button with the identical rebased event.timeStamp.
  assert.deepEqual(stamps, [150.0, 165.75, 165.75]);
});

test('held clock does not enqueue live placement timestamps', async () => {
  const plain = await runHostAndWorker({ devices: false, held: true });
  plain.canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 120.5 });
  await turns();
  assert.deepEqual(plain.stamps, []);

  const dev = await runHostAndWorker({ devices: true, held: true });
  dev.canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 200.0 });
  await turns();
  assert(dev.stamps.every(v => Number.isNaN(v)), `expected NaN stamps in held mode, got ${dev.stamps}`);
});

test('seeded: dropping event.timeStamp capture is refused on both paths', async () => {
  await assert.rejects(async () => {
    const { canvas, stamps } = await runHostAndWorker({
      devices: false, held: false,
      mutateHost: s => s.replace('Number.isFinite(e?.timeStamp) ? e.timeStamp : performance.now()', 'performance.now()'),
    });
    canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 120.5 });
    await turns();
    assert.deepEqual(stamps, [70.5]);
  });
  await assert.rejects(async () => {
    const { canvas, stamps } = await runHostAndWorker({
      devices: true, held: false,
      mutateHost: s => s.replace('Number.isFinite(e?.timeStamp) ? e.timeStamp : performance.now()', 'performance.now()'),
    });
    canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 200.0 });
    await turns();
    assert.deepEqual(stamps, [150.0]);
  });
});

test('seeded: dropping cross-origin clock rebasing is refused on both paths', async () => {
  await assert.rejects(async () => {
    const { canvas, stamps } = await runHostAndWorker({
      devices: false, held: false,
      mutateWorker: s => s.replaceAll('data.at + originDelta', 'data.at'),
    });
    canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 120.5 });
    await turns();
    assert.deepEqual(stamps, [70.5]);
  });
  await assert.rejects(async () => {
    const { canvas, stamps } = await runHostAndWorker({
      devices: true, held: false,
      mutateWorker: s => s.replaceAll('data.at + originDelta', 'data.at'),
    });
    canvas.dispatch('keydown', { code: 'KeyW', timeStamp: 200.0 });
    await turns();
    assert.deepEqual(stamps, [150.0]);
  });
});
