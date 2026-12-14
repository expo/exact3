import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { pageSeams } from '../pages.mjs';
import { protocolOf } from '../build.mjs';
import { compile, deferred, turns } from './lifecycle-cases.mjs';

export const source = await readFile('game/web/worker.mjs', 'utf8');
export const host = await readFile('game/web/host.mjs', 'utf8');
const assetsSource = await readFile('game/web/assets.mjs', 'utf8');
export const store = await readFile('game/web/store.mjs', 'utf8');
const table = JSON.parse(await readFile('game/web/messages.json', 'utf8'));
const recordSource = await readFile('game/web/record.mjs', 'utf8');
export const config = { save: 'world', settings: 'settings' };
export const bytes = spans => [...new TextEncoder().encode(JSON.stringify(spans))];
export const spans = value => JSON.parse(new TextDecoder().decode(Uint8Array.from(value)));

// All session policy runs in the source modules. The doubles own only the browser,
// wasm and storage boundaries, with explicit module, frame, capture and put completions.
export function session({ worker = source, keeper = store, page = host, saved, now = 0, hidden = false, away = true, keeperError = false, tracking = text => text, assets = false, delayArrival = false, live = false, most = 2, blobs = new Map(saved ? [['world', Uint8Array.from(saved)]] : []) } = {}) {
  const sources = { './worker.mjs': worker, './host.mjs': page, './store.mjs': keeper };
  pageSeams(sources, { keys: {}, startText: '{}', store: config, away: away ? { topic: 'away', most } : null });
  sources['./host.mjs'] = tracking(sources['./host.mjs']);
  const module = deferred(), attach = deferred(), present = deferred(), frames = new Map(), writes = [], captures = [];
  let world = [], incoming, length = 0, allocation = 0, frameId = 0, running, controls, error, freeze = false, uploaded = false, ticks = [];
  const memory = { buffer: new ArrayBuffer(65536) };
  const out = value => { const b = value instanceof Uint8Array ? value : Uint8Array.from(bytes(value)); new Uint8Array(memory.buffer, 0, b.length).set(b); length = b.length; };
  const wasm = new Proxy({ memory, panicked: () => false, panic_len: () => 0, output: () => 0, output_len: () => length, output_arena_len: () => 0,
    allocate: (_, n) => { allocation = n; return 32768; }, next_tick: () => 1n,
    message: () => { const b = new TextEncoder().encode('bad world; fix: load a valid saved world'); new Uint8Array(memory.buffer, 16384, b.length).set(b); return 16384; }, message_len: () => 45,
  }, { get(target, name) { return target[name] ?? ((...args) => {
    if (name === 'input') { assert.equal(incoming.at, 1n); assert.equal(incoming.kind[0].topic, 'away'); world.push(Number(incoming.kind[0].payload[0])); }
    if (name === 'load') { try { const value = spans(new Uint8Array(memory.buffer, 32768, allocation)); if (!Array.isArray(value)) return 1; world = value; } catch { return 1; } }
    if (name === 'make') world = [];
    if (name === 'save') out(world);
    if (name === 'state') out({ game: { spans: [...world] } });
    if (name === 'attach' || name === 'resize') out(new Uint8Array([32, 0, 0, 0, 32, 0, 0, 0]));
    if (name === 'shelve') out(new Uint8Array());
    if (name === 'pictures_facts') return 1n;
    if (name === 'arrived') return uploaded ? 1 : 0;
    if (name === 'rebuild') uploaded = false;
    if (name === 'upload') out(new Uint8Array(32));
    if (name === 'advance' && args[1] > 0n) ticks.push([...world]);
    if (name === 'live') { ticks.push([...world]); out(new Uint8Array([1, 0, 0, 0, 0, 1, 0, 0, 0])); }
    return 0;
  }); } });
  const storage = { get: async name => { if (keeperError) throw Error('keeper unavailable'); return blobs.get(name); }, drop: async name => blobs.delete(name), close() {},
    put: (name, value) => { const done = deferred(); writes.push({ name, value, ...done }); return done.promise; } };
  const keeperModule = compile(sources['./store.mjs'].replace('export default function use', 'function use'), { Date: { now: () => now } }, '({ page, restore, pack, unpack })');
  let assetsModule;
  const loadModule = async path => path === './assets.mjs' ? assetsModule ??= compile(assetsSource, workerEnv, '({ make, arrive })') : ({ default: (kind, ...args) => kind === 'page' ? keeperModule.page(...args, storage) : keeperModule.restore(...args) });
  let busy = false, presented = false, generation = 1, loss = deferred(), dead = false, recovery, upload;
  const lose = () => { dead = true; loss.resolve(); upload?.resolve(); upload = null; };
  const device = {
    hold() {}, prewarm() {}, attach: () => attach.promise, resize: async () => {}, generation: () => generation, capabilities: () => 0, lost: () => loss.promise,
    async recover() {
      recovery = deferred(); const outcome = await recovery.promise; recovery = null;
      if (outcome === 'reject') throw Object.assign(Error('acquisition refused'), { retry: true });
      generation++; loss = deferred(); dead = false;
      if (outcome === 'lost') lose();
    },
    submit_bytes() { assert(!dead, 'upload needs a live device'); uploaded = true; if (delayArrival && generation > 1) upload = deferred(); },
    pending: () => busy || dead || !!upload, poll: () => dead ? [{ body: { name: 'DeviceLost' } }] : [], settled: () => upload?.promise ?? present.promise, free() {},
  };
  const record = compile(recordSource, { messages: protocolOf(table, away ? ['away'] : []), OffscreenCanvas: Object }, 'record');
  const flags = { BRIDGE: false, EMBED: false, SOUND: false, ASSETS: assets, MARKS: false, GAMEPAD: false, OS_TEXT: false };
  const workerEnv = { ...flags, Date: { now: () => now }, onmessage: null, WorkerGlobalScope: undefined, self: {}, record, inspect: null,
    bindEncoder: () => ({ wasm, pointer: 1, device, draw: () => { if (dead) throw Error('device lost'); out(new Uint8Array(32)); busy = !presented; } }),
    navigator: { gpu: { requestAdapter: async () => ({ info: {}, requestDevice: async () => ({ destroy() {} }) }) } },
    WebAssembly: { compileStreaming: async () => module.promise }, fetch: async () => ({ ok: true, arrayBuffer: async () => new ArrayBuffer(8) }), loadModule,
    encode: value => { if (typeof value === 'bigint') return [Number(value)]; incoming = value; return new Uint8Array(); },
    decodeReplies: value => value, encodeWire() {}, decodeReport: () => ({}), argumentsShape: {}, seed: 1n, input: {},
    crypto: { subtle: { digest: async () => new ArrayBuffer(32) } }, recordedFrame: value => value,
    gpuTimestamps: false, webGpuDeviceDescriptor: () => undefined,
    requestAnimationFrame: fn => { frames.set(++frameId, fn); return frameId; }, cancelAnimationFrame: id => frames.delete(id),
    postMessage: data => queueMicrotask(() => running.onmessage({ data })), console: { error: value => { error = value; } },
  };
  class Worker {
    constructor() { running = this; compile(sources['./worker.mjs'].replace('// Test worker seam.', 'inspect = () => ({ wall, recovering, suspended });').replaceAll('import(', 'loadModule('), workerEnv, 'serve')(); }
    postMessage(data) { if (data.type === 'save' && freeze) captures.push(data); else queueMicrotask(() => workerEnv.onmessage({ data })); }
    terminate() {}
  }
  const document = Object.assign(new EventTarget(), { hidden, querySelector: () => null });
  const canvas = Object.assign(new EventTarget(), { getBoundingClientRect: () => ({ width: 32, height: 32 }), transferControlToOffscreen: () => ({}), dataset: {} });
  const hostAbort = new AbortController();
  const env = { ...flags, AbortController: class { constructor() { return hostAbort; } }, Worker, document, window: new EventTarget(), navigator: {}, loadModule, devicePixelRatio: 1,
    record: workerEnv.record, performance, ResizeObserver: class { observe() {} disconnect() {} }, matchMedia: () => new EventTarget(),
  };
  const opened = compile(sources['./host.mjs'].replaceAll('import(', 'loadModule('), env, 'open')(canvas, { held: !live, onError: value => { error = value; } });
  opened.then(value => { controls = value; }, value => { error = value; });
  const request = async (name, ...args) => { assert(controls, 'host finished startup'); return controls[name](...args); };
  return {
    opened, request, ticks, snapshot: () => workerEnv.inspect(), recovering: () => !!recovery, world: () => [...world], saved: () => blobs.get('world'), writes, captures, frames,
    aborted: () => hostAbort.signal.aborted, ready: () => !!controls, error: () => error,
    clock: value => { now = value; },
    visible(value) { document.hidden = !value; document.dispatchEvent(new Event('visibilitychange')); },
    lose,
    freeze() { document.dispatchEvent(new Event('freeze')); }, thaw() { document.dispatchEvent(new Event('resume')); },
    delayCapture(value = true) { freeze = value; },
    async complete(kind, accepted = true) {
      if (kind === 'recover') recovery?.resolve(accepted === true ? 'ok' : accepted === false ? 'reject' : accepted);
      if (kind === 'upload') { upload?.resolve(); upload = null; }
      if (kind === 'module') module.resolve({});
      if (kind === 'attach') attach.resolve();
      if (kind === 'present') { presented = true; busy = false; present.resolve(); }
      if (kind === 'capture' && captures.length) workerEnv.onmessage({ data: captures.shift() });
      if (kind === 'put' && writes.length) { const w = writes.shift(); if (accepted) { blobs.set(w.name, w.value); w.resolve(); } else w.reject(Error('put refused')); }
      await turns();
    },
    async start() { for (const kind of ['module', 'attach', 'present']) await this.complete(kind); return opened; },
    async frame() { for (const [id, fn] of [...frames]) { frames.delete(id); fn(0); } await turns(); },
    async close() { if (controls) await controls.close(); else { workerEnv.onmessage({ data: { type: 'stop', id: 0 } }); await turns(); } },
    unpack: keeperModule.unpack, pack: keeperModule.pack,
  };
}
