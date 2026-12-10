// The page host's and sound's lifecycle on Bun, with the browser, worker and audio boundaries as doubles:
// suspension as the union of its sources, a failed open that leaves nothing running, a gesture gate that a
// refused resume does not use up, and a context whose worklet does not load. Each seed undoes one part of what a case
// holds, and the case refuses it. `bun test game/web/tests/lifecycle.test.mjs`.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { session } from './away-harness.mjs';
import { compile, deferred, turns } from './lifecycle-cases.mjs';

const sources = { host: await readFile('game/web/host.mjs', 'utf8'), sound: await readFile('game/web/sound.mjs', 'utf8') };
const flags = { LOOKS: false, SOUND: false, ASSETS: false, MARKS: false, BRIDGE: false, EMBED: false, GAMEPAD: false, OS_TEXT: false };

function target(extra = {}) {
  const map = new Map();
  return Object.assign({
    addEventListener(type, fn, options) {
      if (options?.signal?.aborted) return;
      const set = map.get(type) ?? map.set(type, new Set()).get(type);
      set.add(fn);
      options?.signal?.addEventListener('abort', () => set.delete(fn), { once: true });
    },
    removeEventListener(type, fn) { map.get(type)?.delete(fn); },
    dispatch(type, event = {}) { for (const fn of [...(map.get(type) ?? [])]) fn(event); },
    count(...types) { let n = 0; for (const [type, set] of map) if (!types.length || types.includes(type)) n += set.size; return n; },
  }, extra);
}

/** A host compiled with its build's flags over doubles; `reply` answers each message the worker is posted. */
function page(source, { hidden = false, transfer = () => ({}), reply = () => ({}), sound = false, audio = {} } = {}) {
  const win = target(), doc = target({ hidden, querySelector: () => null }), workers = [], errors = [];
  const canvas = target({ focus() {}, setPointerCapture() {}, dataset: {}, getBoundingClientRect: () => ({ left: 0, top: 0, width: 100, height: 100 }), transferControlToOffscreen: transfer });
  class Worker {
    constructor() { this.sent = []; this.terminated = 0; workers.push(this); }
    postMessage(data) {
      this.sent.push(data);
      queueMicrotask(() => {
        let result, error = '';
        try { result = reply(data); } catch (e) { error = String(e); }
        this.onmessage({ data: { type: 'reply', id: data.id, result, error } });
      });
    }
    terminate() { this.terminated++; }
  }
  const audioEnv = sound && soundDoubles(audio);
  const env = { ...flags, SOUND: sound, Worker, window: win, document: doc, navigator: {}, devicePixelRatio: 1, performance,
    record: (type, data) => ({ type, ...data }), console: { error: e => errors.push(String(e)) },
    ResizeObserver: class { observe() {} disconnect() {} }, matchMedia: () => target(),
    loadModule: async () => ({ page: compile(source.sound, { ...audioEnv, window: win, document: doc, navigator: {}, console: { error: e => errors.push(String(e)) } }, 'page') }) };
  const open = compile(source.host.replace('PAGE_KEYS_SETUP', "const keys = { Space: 'jump' };").replaceAll('import(', 'loadModule('), env, 'open');
  return { open: options => open(canvas, options), win, doc, canvas, workers, errors, audio: audioEnv,
    suspends: () => workers.flatMap(w => w.sent).filter(m => m.type === 'suspend').map(m => m.value),
    listeners: () => win.count() + doc.count() + canvas.count() };
}

/** The audio boundary: contexts whose `resume` and worklet loading a case decides, and frames it runs. */
function soundDoubles({ resume = context => { context.state = 'running'; }, addModule = async () => {} } = {}) {
  const contexts = [], frames = new Map();
  let frame = 0;
  class AudioContext {
    constructor() { Object.assign(this, { state: 'suspended', sampleRate: 48000, baseLatency: 0, outputLatency: 0, destination: {} }); this.audioWorklet = { addModule: () => addModule(this) }; contexts.push(this); }
    async suspend() { this.state = 'suspended'; }
    async resume() { await doubles.resume(this); }
    async close() { if (this.state === 'closed') throw Error('InvalidStateError: closed twice'); this.state = 'closed'; this.onstatechange?.(); }
  }
  class AudioWorkletNode { constructor() { this.port = { postMessage() {}, close() {} }; } connect() {} disconnect() {} }
  const doubles = { resume, contexts, AudioContext, AudioWorkletNode,
    MessageChannel: class { constructor() { this.port1 = { close() {} }; this.port2 = { close() {} }; } },
    readSidecar: async () => null, decodeRefusal: () => '', fetch: async () => ({}), WebAssembly: { compileStreaming: async () => ({}) },
    requestAnimationFrame: fn => { frames.set(++frame, fn); return frame; }, cancelAnimationFrame: id => frames.delete(id),
    async frames() { for (const [id, fn] of [...frames]) { frames.delete(id); fn(0); } await turns(); } };
  return doubles;
}
const soundReply = data => data.type === 'start' ? { sound: true } : data.type === 'sound' && data.value.sounds ? { sounds: [], hz: 60 } : {};
const opens = h => h.workers[0].sent.filter(m => m.type === 'sound' && m.value.open).length;
const gateListeners = h => h.win.count('pointerdown', 'pointerup', 'keydown');
const cases = {};

cases.union = async source => {
  const h = page(source), game = await h.open();
  // An explicit suspension outlives hiding and showing the page.
  await game.suspend(true); assert.equal(h.suspends().at(-1), true);
  h.doc.hidden = true; h.doc.dispatch('visibilitychange'); await turns(); assert.equal(h.suspends().at(-1), true);
  h.doc.hidden = false; h.doc.dispatch('visibilitychange'); await turns();
  assert.equal(h.suspends().at(-1), true, 'showing the page resumed an explicitly suspended session');
  // An explicit resume while hidden stays suspended until the page shows.
  h.doc.hidden = true; h.doc.dispatch('visibilitychange'); await game.suspend(false);
  assert.equal(h.suspends().at(-1), true, 'suspend(false) resumed a hidden page');
  h.doc.hidden = false; h.doc.dispatch('visibilitychange'); await turns();
  assert.equal(h.suspends().at(-1), false, 'a shown page its caller resumed did not resume');
  await game.close();
  // A page opened hidden suspends at once.
  const hidden = page(source, { hidden: true }), opened = await hidden.open();
  assert.deepEqual(hidden.suspends(), [true]); await opened.close();
};

cases.away = async source => {
  const s = session({ page: source.host });
  try {
    await s.start();
    await s.request('suspend', true); s.visible(false); await turns(); s.visible(true); await turns();
    assert.equal(s.snapshot().suspended, true, 'showing the page resumed an explicitly suspended session');
    s.freeze(); await turns(); await s.request('suspend', false);
    assert.equal(s.snapshot().suspended, true, 'suspend(false) resumed a frozen page');
    s.thaw(); await turns(); assert.equal(s.snapshot().suspended, false, 'a thawed page its caller resumed did not resume');
  } finally { await s.close(); }
};

cases.failedOpen = async source => {
  const refused = page(source, { reply: data => { if (data.type === 'start') throw Error('WebGPU unavailable'); } });
  await assert.rejects(refused.open(), /WebGPU unavailable/);
  assert.equal(refused.workers[0].terminated, 1); assert.equal(refused.listeners(), 0);
  let prevented = false;
  refused.canvas.dispatch('keydown', { code: 'Space', preventDefault() { prevented = true; } });
  assert.equal(prevented, false); assert.equal(refused.workers[0].sent.filter(m => m.type === 'input').length, 0);
  // A canvas that cannot transfer its surface throws after the worker and the listeners exist: both end.
  const thrown = page(source, { sound: true, transfer: () => { throw Error('offscreen refused'); } });
  await assert.rejects(thrown.open(), /offscreen refused/);
  assert.equal(thrown.workers[0].terminated, 1, 'the worker outlives a refused transfer');
  assert.equal(thrown.listeners(), 0, 'listeners outlive a refused transfer');
};

cases.gate = async source => {
  // Escape and a touch's pointer-down do not gesture; a touch's pointer-up does, and the gate's listeners then end.
  const h = page(source, { sound: true, reply: soundReply }), game = await h.open();
  await turns(); await h.audio.frames();
  const context = h.audio.contexts[0];
  h.win.dispatch('keydown', { key: 'Escape' }); h.win.dispatch('pointerdown', { pointerType: 'touch' }); await turns();
  assert.equal(context.state, 'suspended'); assert.equal(opens(h), 0, 'non-activating input opened the output');
  assert.equal(gateListeners(h), 3, 'non-activating input used up the gate');
  h.win.dispatch('pointerup', { pointerType: 'touch' }); await turns();
  assert.equal(context.state, 'running'); assert.equal(opens(h), 1); assert.equal(gateListeners(h), 0, 'the gate outlives running audio');
  await game.close();

  // A refused resume, then one that leaves the context suspended, keep the gate; the next gesture runs audio.
  let attempts = 0;
  const r = page(source, { sound: true, reply: soundReply, audio: { resume: c => { if (++attempts === 1) throw Error('NotAllowedError'); if (attempts > 2) c.state = 'running'; } } });
  const refusedGame = await r.open();
  await turns(); await r.audio.frames();
  r.win.dispatch('pointerdown', { pointerType: 'mouse' }); await turns();
  assert.equal(r.audio.contexts[0].state, 'suspended'); assert.equal(gateListeners(r), 3, 'a refused resume used up the gate');
  r.win.dispatch('keydown', { key: ' ' }); await turns();
  assert.equal(r.audio.contexts[0].state, 'suspended'); assert.equal(gateListeners(r), 3, 'a resume that left the context suspended used up the gate');
  r.win.dispatch('keydown', { key: 'ArrowRight' }); await turns();
  assert.equal(r.audio.contexts[0].state, 'running', 'the gesture after a refused resume did not resume');
  assert.equal(opens(r), 1, 'the output opens once'); assert.equal(gateListeners(r), 0);
  assert(!r.errors.some(e => /NotAllowedError/.test(e)), `a refused resume is not said as a failure: ${r.errors}`);
  await refusedGame.close();
};

cases.worklet = async source => {
  const failing = page(source, { sound: true, reply: soundReply, audio: { addModule: async () => { throw Error('worklet refused'); } } });
  const game = await failing.open();
  await turns(); await failing.audio.frames(); await turns();
  assert.equal(failing.audio.contexts.length, 1); assert.equal(failing.audio.contexts[0].state, 'closed', 'the context outlives its worklet');
  assert(failing.errors.some(e => /worklet refused/.test(e)), `the failure is said: ${failing.errors}`);
  await game.close();

  // The browser closes a linked context; the reopened one's worklet fails, and it is closed too.
  const second = deferred();
  let loads = 0;
  const reopen = page(source, { sound: true, reply: soundReply, audio: { addModule: () => ++loads === 1 ? Promise.resolve() : second.promise } });
  const reopened = await reopen.open();
  await turns(); await reopen.audio.frames(); await turns();
  await reopen.audio.contexts[0].close(); await turns();
  second.reject(Error('worklet refused on reopening')); await turns();
  assert.equal(reopen.audio.contexts.length, 2); assert.equal(reopen.audio.contexts[1].state, 'closed', 'the reopened context outlives its worklet');
  assert(reopen.errors.some(e => /worklet refused on reopening/.test(e)), `the reopening's failure is said: ${reopen.errors}`);
  await reopened.close();
};

const titles = {
  union: 'host tracks explicit suspend() and document.hidden independently',
  away: 'a page that keeps time away rests while its caller suspends it, it is hidden or it is frozen',
  failedOpen: 'failed open() terminates the worker and leaves no listener',
  gate: 'sound does not stall after non-activating input or a refused resume, and its gate ends once audio runs',
  worklet: 'a context whose worklet does not load is closed, first and on reopening',
};
for (const [name, title] of Object.entries(titles)) test(title, () => cases[name](sources));

const seeds = [
  ['visibility posts its own part', 'union', 'host', "request('suspend', { value: resting() }).catch(failure); });", "request('suspend', { value: document.hidden }).catch(failure); });"],
  ['suspend() posts its own part', 'union', 'host', "return request('suspend', { value: resting() }); },", "return request('suspend', { value }); },"],
  ['suspend() posts its own part away', 'away', 'host', "return request('suspend', { value: resting() }); },", "return request('suspend', { value }); },"],
  ['transfer outside the start cleanup', 'failedOpen', 'host', 'const starting = new Promise(start => { facts = size(); const offscreen = canvas.transferControlToOffscreen(); start(', 'facts = size(); const offscreen = canvas.transferControlToOffscreen(); const starting = new Promise(start => { start('],
  ['non-activating input gestures', 'gate', 'host', "event.key === 'Escape' || (name === 'pointerdown' && event.pointerType === 'touch') || ", ''],
  ['the first gesture ends the gate', 'gate', 'host', '(gate.gestured = true, gate.wake?.())', '(served.abort(), gate.gestured = true, gate.wake?.())'],
  ['a later gesture does not resume', 'gate', 'sound', 'if (gestured) return void apply().catch(report);', 'if (gestured) return;'],
  ['running audio keeps the gate', 'gate', 'sound', '    gate.serve?.();\n', ''],
  ['a failed worklet keeps its context', 'worklet', 'sound', 'if (current()) { context = undefined; opened.close().catch(() => {}); }', ''],
];
for (const [name, kase, file, from, to] of seeds) test(`lifecycle seed ${name} is refused`, async () => {
  assert.equal(sources[file].split(from).length, 2, `seed source missing: ${name}`);
  await assert.rejects(cases[kase]({ ...sources, [file]: sources[file].replace(from, to) }), assert.AssertionError);
});
