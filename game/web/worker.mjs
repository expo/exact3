import { decodeRefusal } from './refusal.mjs';
import { bindEncoder, encodeWire, recordedFrame } from './ring/ring.mjs';
import { decodeReplies } from './ring/shared/replies.mjs';
import { decodeReport, encode } from './wire.mjs';
import { record } from './record.mjs';
import { input, argumentsShape, tickRate, seed } from './schema.mjs';
/* BRIDGE_IMPORTS */

export function serve() {
let wasm, pointer, device, submitFrame, raw, refusals, names, startRefusal, held = true, suspended = false, failed = false;
let callback, submission = 0n, heard;
let stopped = false, bridgeHistory = 0;
let bridge, bridgeBusy = false, inputCount = 0, inputBytes = 0, inputThrough = { id: 0, at: 0n };
const publish = () => {
  if (!BRIDGE || !bridge || stopped) return;
  const history = Number(wasm.bridge_history(pointer, bridge));
  if (history !== bridgeHistory) { bridgeHistory = history; bridgeBusy = false; }
  if (bridgeBusy) return;
  invoke('bridge_take', bridge); const bytes = [...output()];
  if (bytes.length > 4) { bridgeBusy = true; postMessage(record('published', { bytes, history })); }
};
const levels = BRIDGE && new Set();
let chain = Promise.resolve();
// A device is asked for as the worker loads, while the page sends `start`; the first start takes it.
const ask = async allowFallback => {
  if (!navigator.gpu) throw Error('WebGPU unavailable; fix: enable WebGPU in a secure browser');
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter || (adapter.info.isFallbackAdapter && !allowFallback)) throw Error('hardware adapter required; fix: enable hardware WebGPU or explicitly allow fallback');
  return adapter.requestDevice();
};
let asked = ask(false); asked.catch(() => {});
const output = () => new Uint8Array(wasm.memory.buffer, wasm.output(pointer), wasm.output_len(pointer));
// The refusal table is fetched at the first refusal that needs it, once while it is
// held; a fetch that fails, or a table that is not an object, is fetched at the next.
const table = () => refusals ??= fetch(new URL('./refusals.json', import.meta.url))
  .then(r => r.ok ? r.json() : null).then(rows => rows instanceof Object ? rows : Promise.reject())
  .catch(() => { refusals = undefined; return null; }); const nameTable = () => names ??= fetch(new URL('./names.json', import.meta.url)).then(r => r.ok ? r.json() : null).then(rows => rows instanceof Object ? rows : Promise.reject()).catch(() => { names = undefined; return null; });
// A receipt's sentence: any fault of the table gives the code and says so.
async function sentence(bytes) {
  const text = new TextDecoder().decode(bytes), typed = bytes[0] === 0;
  if (!typed && !/^E\d{4}$/.test(text)) return text;
  const code = typed ? text.slice(1, 6) : text, rows = await table();
  try {
    const sidecar = typed ? await nameTable() : {}, found = typed ? decodeRefusal(bytes, rows, sidecar) : typeof rows[code].template === 'string' && `${code}: ${rows[code].template}`;
    if (typeof found === 'string') return found;
  } catch {}
  return `${code}: the refusal table could not be read; fix: reload the page`;
}
// A refusal's bytes are copied at once; its sentence is made once, where it is first reported.
const refused = (prefix = '') => {
  const length = wasm.panic_len();
  const bytes = length
    ? new Uint8Array(wasm.memory.buffer, wasm.panic_message(), length)
    : new Uint8Array(wasm.memory.buffer, wasm.message(pointer), wasm.message_len(pointer));
  return Object.assign(Error(prefix), { bytes: new Uint8Array(bytes) });
};
let poison;
const poisoned = () => poison ??= refused('poisoned session: ');
const describe = async error => error?.bytes ? (error.described ??= sentence(error.bytes).then(text => Error(error.message + text))) : error;
const invoke = (name, ...args) => {
  if (failed || wasm.panicked(pointer)) throw poisoned();
  try { if (wasm[name](pointer, ...args) !== 0) throw refused(); }
  catch (error) { if (wasm.panicked(pointer)) throw poisoned(); throw error; }
  if (BRIDGE && ['load', 'restore', 'rewind'].includes(name)) reconcile();
};
const read = name => { invoke(name); return JSON.parse(new TextDecoder().decode(output())); };
const state = () => { const s = read('state'); if (s.game.x_bits !== undefined) { const b = new ArrayBuffer(4), v = new DataView(b); v.setUint32(0, s.game.x_bits, true); s.game.x = v.getFloat32(0, true); delete s.game.x_bits; } return { ...s, ...s.game }; };
const put = bytes => {
  if (wasm.panicked(pointer)) throw poisoned();
  const ptr = wasm.allocate(pointer, bytes.length); if (!ptr) throw refused();
  new Uint8Array(wasm.memory.buffer, ptr, bytes.length).set(bytes);
};
// Last admitted page levels survive world resets; keys and buttons share these edges.
const reconcile = BRIDGE && (() => {
  invoke('bridge_holding'); const world = decode(output(), { seq: input }), saved = new Set();
  if (inputCount) postMessage(record('inputTaken', { through: inputThrough.id })); inputCount = inputBytes = 0; inputThrough.at = 0n;
  for (const event of world) { const kind = event.kind; if (event.player === 0) { if (kind.name === 'Pressed') saved.add(kind[0]); if (kind.name === 'Released') saved.delete(kind[0]); } if (kind.name === 'Message') { inputCount++; inputBytes += kind[0].payload.length; inputThrough.at = event.at > inputThrough.at ? event.at : inputThrough.at; } }
  for (const name of new Set([...saved, ...levels])) if (saved.has(name) !== levels.has(name)) { put(encode({ at: wasm.next_tick(pointer), player: 0, kind: { name: levels.has(name) ? 'Pressed' : 'Released', 0: name } }, input)); invoke('input'); }
});
const stopCallback = () => { if (callback !== undefined) cancelAnimationFrame(callback); callback = undefined; };
const fail = async error => {
  if (failed || ((BRIDGE || EMBED) && stopped)) return; failed = true; stopCallback();
  if ((!(BRIDGE || EMBED) || !stopped) && wasm?.panicked(pointer)) error = poisoned();
  error = await describe(error); console.error(error); postMessage(record('failure', { error: String(error) }));
};
const enqueue = fn => { chain = chain.then(fn).catch(fail); };
const drain = async () => {
  while (device.pending()) {
    const replies = decodeReplies(device.poll());
    if (replies.some(r => r.body.name === 'DeviceLost')) return false;
    for (const r of replies) {
      if (['Refused', 'Fault'].includes(r.body.name)) throw Error(r.body.reason ?? r.body.refusal.reason);
    }
    if (device.pending()) await device.settled();
  }
  return true;
};
const ran = n => { SOUND && heard?.take(); if (BRIDGE && n && inputCount && wasm.next_tick(pointer) > inputThrough.at) { postMessage(record('inputTaken', { through: inputThrough.id })); inputCount = inputBytes = 0; } };
const pixels = () => { const o = output(), v = new DataView(o.buffer, o.byteOffset, 8); return [v.getUint32(0, true), v.getUint32(4, true)]; };
const advance = n => { invoke('advance', BigInt(n)); ran(n); };
const turn = () => { const o = output(), v = new DataView(o.buffer, o.byteOffset, o.byteLength); return { draw: o[0] & 1, rest: o[0] & 2, phase: v.getFloat32(1, true), ticks: v.getUint32(5, true) }; };
async function draw(phase, inspect = true) {
  submitFrame(++submission, 0, phase);
  const digest = inspect ? [...new Uint8Array(await crypto.subtle.digest('SHA-256', recordedFrame(output(), wasm.output_arena_len(pointer))))].map(b => b.toString(16).padStart(2, '0')).join('') : null;
  if (!await drain()) return;
  BRIDGE && publish();
  if (!inspect) return;
  invoke('report', 0, phase); const report = decodeReport(output()), s = state();
  return { digest, report, hash: s.hash, state: s };
}
const schedule = () => {
  if (!held && !suspended && !failed && (!(BRIDGE || EMBED) || !stopped) && callback === undefined) callback = requestAnimationFrame(now => {
    callback = undefined; enqueue(() => live(now));
  });
};
async function live(now) {
  if (held || suspended || failed || ((BRIDGE || EMBED) && stopped)) return;
  invoke('live', now); const turned = turn();
  if (turned.ticks) ran(turned.ticks);
  if (turned.draw) await draw(turned.phase, false);
  else if (BRIDGE) publish();
  if (!turned.rest) schedule();
}
const wake = () => { invoke('clock', 2); schedule(); };
function watchLoss() {
  const generation = device.generation();
  device.lost().then(() => enqueue(async () => {
    if (failed || ((BRIDGE || EMBED) && stopped) || generation !== device.generation()) return;
    stopCallback(); if (ASSETS) await (await import('./assets.mjs')).arrive(null, held ? null : () => draw(1));
    else { device.poll(); await device.recover(); invoke('rebuild', device.generation()); if (!held) await draw(1, false); }
    watchLoss(); wake();
  }));
}
// Test worker seam.
async function dispatch(data) {
  if ((BRIDGE || EMBED) && stopped) return;
  switch (data.type) {
    case 'start': {
      if (wasm) throw Error('session exists; fix: start a fresh worker');
      const { canvas, facts, options } = data;
      MARKS && performance.mark('start.start');
      const request = async () => (raw = await ask(options.allowFallback));
      // The device asked for as the worker loaded (asked again where the page allows a fallback adapter) answers
      // while the module is fetched and compiled; a failure of the module is reported before one of the device. A device
      // is kept once the encoder is bound to it: one that answers a start that failed is destroyed.
      const first = asked?.catch(error => options.allowFallback ? ask(true) : Promise.reject(error));
      asked = null; first?.catch(() => {});
      let binding, answered;
      try {
        const module = await WebAssembly.compileStreaming(fetch(new URL('./fixture.wasm', import.meta.url)))
          .catch(error => { throw Error(`the game's module did not compile (${error.message}); fix: serve the game's wasm beside its worker, as application/wasm`); });
        MARKS && performance.mark('start.compiled');
        answered = await (first ?? ask(options.allowFallback));
        binding = bindEncoder(answered, module, { request });
      } catch (error) { first?.then(d => d.destroy(), () => {}); answered?.destroy(); throw error; }
      raw = answered;
      MARKS && performance.mark('start.device');
      ({ wasm, pointer, device, draw: submitFrame } = binding);
      device.hold(true);
      const args = encode(PAGE_START, argumentsShape);
      const bytes = new Uint8Array(args.length + 8); bytes.set(args); new DataView(bytes.buffer).setBigUint64(args.length, seed, true);
      const assets = ASSETS && await import('./assets.mjs');
      if (ASSETS) await assets.make({ wasm, pointer, put, invoke, output, device, decodeReplies }, bytes); else { put(bytes); invoke('make'); }
      /* PAGE_STORE_RESTORE */
      if (SOUND) heard = (await import('./sound-worker.mjs')).worker(wasm, pointer, tickRate);
      if (BRIDGE && options.bridge?.some(Boolean)) { bridge = wasm.bridge_new(pointer, options.bridge[0]); if (options.bridge[1]) invoke('messages_attach', bridge); }
      if (EMBED && bridge && options.bridge[2]) for (const name of OMITTED_PUBLICATIONS) { put(encode(name, 'Str')); invoke('bridge_omit', bridge); }
      MARKS && performance.mark('start.made');
      invoke('attach', 0, facts.width, facts.height, facts.ratio); [canvas.width, canvas.height] = pixels();
      // A page shows no frame before the device holds its pictures of `start` (LLP 1183.006 B7).
      const arrived = ASSETS ? await assets.arrive(() => device.attach(0, canvas), () => draw(1)) : await device.attach(0, canvas);
      MARKS && performance.mark('start.attached');
      held = options.held ?? false; device.hold(held); const shown = ASSETS ? arrived : await draw(1, false); watchLoss(); wake();
      MARKS && performance.mark('start.drawn');
      return { ...state(), ...(ASSETS ? { first: shown.digest, uploads: shown.uploads } : {}), ...(startRefusal ? { storeError: String(await describe(startRefusal)) } : {}), ...(SOUND ? { sound: true } : {}) };
    }
    case 'input':
      if (BRIDGE && data.kind.name === 'Message') { const { topic, payload } = data.kind[0]; try { if (!Object.hasOwn(messagesIn, topic) || !Array.isArray(payload)) throw Error('declare its shape'); if (inputCount >= 64 || inputBytes + payload.length > 65536) throw Error('64 messages or 64 KiB wait for a tick'); decode(Uint8Array.from(payload), messagesIn[topic]); } catch (e) { throw Error(`${topic}: ${e.message}; fix: use the declared shape and wait for a tick`); } }
      put(encode({ at: wasm.next_tick(pointer), player: 0, kind: data.kind }, input)); invoke('input'); if (BRIDGE) { if (data.kind.name === 'Pressed') levels.add(data.kind[0]); if (data.kind.name === 'Released') levels.delete(data.kind[0]); } if (BRIDGE && data.kind.name === 'Message') { inputCount++; inputBytes += data.kind[0].payload.length; inputThrough = { id: data.id, at: inputThrough.at > wasm.next_tick(pointer) ? inputThrough.at : wasm.next_tick(pointer) }; } schedule(); return;
    case 'advance':
      if (suspended) throw Error('session suspended; fix: resume before advancing');
      if (!held) throw Error('clock live; fix: hold it before explicit advance');
      if (!Number.isSafeInteger(data.n) || data.n < 0) throw Error('invalid tick count; fix: use a nonnegative integer');
      advance(data.n); return state();
    case 'draw': return draw(data.phase);
    case 'resize': {
      const { width, height, ratio } = data.facts;
      invoke('resize', 0, width, height, ratio); await device.resize(0, ...pixels());
      if (!held) { await draw(1, false); wake(); } return;
    }
    case 'clock':
      stopCallback(); held = data.value === 'held'; device.hold(held || suspended); invoke('clock', 3); schedule(); return state();
    case 'suspend': stopCallback(); suspended = data.value; device.hold(held || suspended); invoke('clock', 3); if (!suspended) schedule(); return state();
    case 'state': return state();
    case 'save': invoke('save'); return [...output()];
    case 'load': put(Uint8Array.from(data.bytes)); invoke('load'); SOUND && heard?.take(); if (BRIDGE) await draw(1, false); wake(); return state();
    case 'barrier': return;
    case 'stop': if (BRIDGE || EMBED) stopped = true; stopCallback(); device.free(); wasm.session_free(pointer); return;
    // Test message seam.
    default: if (BRIDGE && data.type === 'publishedAck') { if (data.history !== bridgeHistory) return; bridgeBusy = false; publish(); return; } if (SOUND && data.type === 'sound') return heard.message(data.value); throw Error('unknown message; fix: use the host control surface');
  }
}
onmessage = ({ data }) => enqueue(async () => {
  try { data = record(data.type, data); postMessage(record('reply', { id: data.id, result: await dispatch(data), error: '' })); }
  catch (error) {
    if ((!(BRIDGE || EMBED) || !stopped) && wasm?.panicked(pointer)) error = poisoned();
    error = await describe(error);
    postMessage(record('reply', { id: data.id, result: undefined, error: String(error) }));
    if ((!(BRIDGE || EMBED) || !stopped) && wasm?.panicked(pointer)) fail(error);
  }
});
}
if (typeof WorkerGlobalScope !== 'undefined' && self instanceof WorkerGlobalScope) serve(); export { bindEncoder, encodeWire, decodeReplies, decodeReport, encode, input, argumentsShape, seed };
