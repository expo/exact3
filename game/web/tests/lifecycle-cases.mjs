// Browser schedules drive the complete page and worker modules through their entry points.
export const check = (value, message) => { if (!value) throw Error(message); };
export const deferred = () => { let resolve, reject; const promise = new Promise((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; };
export const turns = async () => { for (let i = 0; i < 96; i++) await Promise.resolve(); };
export const settled = async promise => { let done = false, error; promise.then(() => { done = true; }, e => { done = true; error = e; }); await turns(); check(done, 'operation must settle without its retired dependency'); if (error) throw error; };
export const compile = (source, env, name) => new Function('env', `with(env) { ${source.replace(/^import .*;$/gm, '').replaceAll('export ', '').replaceAll('import.meta.url', "'https://example.test/worker.mjs'")}\nreturn ${name}; }`)(env);
const flags = { LOOKS: false, FRAME_RATE: false, SOUND: false, ASSETS: false, MARKS: false, BRIDGE: false, EMBED: false, GAMEPAD: false, OS_TEXT: false };
const record = (type, data) => ({ type, ...data });

export async function pageHost(source, options = {}) {
  const messages = [], errors = [], sinks = [], callbacks = [], replies = [];
  let width = 100, observer, dead = false, stops = 0, instance;
  const canvas = document.createElement('canvas'); document.body.append(canvas);
  canvas.getBoundingClientRect = () => ({ width, height: 100, left: 0, top: 0 });
  canvas.transferControlToOffscreen = () => ({});
  class Worker {
    constructor() { instance = this; }
    postMessage(data) {
      messages.push(data);
      if (dead) return;
      const reply = () => { if (data.type === 'stop') stops++; this.onmessage({ data: record('reply', { id: data.id, result: data.type === 'start' ? options.started ?? {} : {}, error: options.refuse && data.type === 'resize' ? `E0106: invalid size ${data.facts.width}; fix: use at most 8192 pixels` : '' }) }); };
      if (options.hold?.includes(data.type) || (data.type === 'resize' && options.delay) || (data.type === 'start' && options.delayStart)) replies.push(reply); else queueMicrotask(reply);
    }
    terminate() { dead = true; options.onTerminate?.(); }
  }
  const env = { ...flags, ...options.flags, Worker, record, actions: ['move'], messagesIn: { commands: 'Str' }, publications: {}, publication: () => ({ convert: value => value }), encode: () => { options.encoded?.(); return []; }, encodedSize: () => 1, devicePixelRatio: 1, console: { error: e => { errors.push(String(e)); sinks.push('console'); } },
    ResizeObserver: class { constructor(fn) { observer = fn; } observe() {} disconnect() { callbacks.push('disconnect'); } },
    matchMedia: () => ({ addEventListener() {}, removeEventListener() { callbacks.push('unlisten'); } }),
    ...options.env,
  };
  const open = compile(source.replace('PAGE_KEYS_SETUP', 'const keys = {};').replaceAll('import(', 'loadModule('), env, 'open');
  const opts = options.callback ? { onError: error => { errors.push(String(error)); sinks.push('callback'); } } : {};
  const game = options.embed ? compile(options.embed, { ...env, open, EMBED_COMMAND: 'commands' }, 'mount')(canvas, opts) : await open(canvas, opts);
  if (options.delayStart) game.ready.catch(() => {});
  await turns();
  return { game, messages, errors, sinks, callbacks, replies, instance: () => instance, stops: () => stops, resize(n) { width = n; observer(); }, remove() { canvas.remove(); } };
}

export function gameWorker(source, options = {}) {
  const messages = [], calls = [], frames = new Map(), timers = new Map(), fetches = [], registered = [], timed = [];
  let next = 0, freed = false, dead = false, generation = 1, loss = deferred(), waiting, raw, factory;
  const memory = { buffer: new ArrayBuffer(65536) };
  let uploaded = false, operations = [], delayed = false;
  const begin = kind => { const work = { kind, ...deferred() }; operations.push(work); return work; };
  let length = 0, errorBytes = new Uint8Array(), submits = 0, uploads = 0, recovered = 0, lostDraws = 0;
  const out = value => { const bytes = value instanceof Uint8Array ? value : new TextEncoder().encode(JSON.stringify(value)); new Uint8Array(memory.buffer, 64, bytes.length).set(bytes); length = bytes.length; };
  const access = name => { calls.push([name, freed]); if (freed) throw Error('access after session_free: ' + name); };
  const wasm = new Proxy({ ...options.wasm?.(memory, out), memory, output: () => 64, output_len: () => length, output_arena_len: () => 0,
    panic_len: () => 0, panicked: () => false,
    message: () => { new Uint8Array(memory.buffer, 4096, errorBytes.length).set(errorBytes); return 4096; }, message_len: () => errorBytes.length,
    session_free: () => { freed = true; }, allocate: () => 8192, next_tick: () => 1n,
  }, { get(target, key) {
    const value = target[key];
    if (typeof value === 'function') return (...args) => { access(key); return value(...args); };
    return value ?? (() => {
    access(key);
    if (key === 'attach' || key === 'resize') out(new Uint8Array([100, 0, 0, 0, 100, 0, 0, 0]));
    if (key === 'state') out({ game: {}, hash: 'unchanged' });
    if (key === 'report') out({ pixels: [100, 100] });
    if (key === 'live') { const b = new Uint8Array(9); b[0] = (typeof options.rest === 'function' ? options.rest() : options.rest) ? 2 : 1; out(b); }
    if (key === 'shelve') out(new Uint8Array(8));
    if (key === 'pictures_facts') return 1n;
    if (key === 'arrived') return uploaded ? 1 : 0;
    if (key === 'rebuild') uploaded = false;
    if (key === 'upload') out(new Uint8Array(32));
    if (key === 'bridge_new') return 2;
    if (key === 'bridge_take') out(new Uint8Array(4));
    if (key === 'load') { errorBytes = options.typed ? new Uint8Array([0, ...new TextEncoder().encode('E0112')]) : new TextEncoder().encode('E0112: invalid phase; fix: use 0 through 1'); return 1; }
    return 0;
  }); } });
  const device = {
    generation: () => { if (freed) throw Error('released device'); return generation; }, capabilities: () => 0, lost: () => loss.promise,
    prewarm() {},
    hold() {}, attach: async () => { if (options.earlyLoss) { options.earlyLoss = false; dead = true; loss.resolve(); } }, resize: async () => {},
    submit_bytes() { submits++; uploads++; uploaded = true; if (delayed) waiting = begin('upload'); },
    free() { raw.destroy(); }, pending: () => !!waiting || dead,
    poll() { if (dead) return [{ body: { name: 'DeviceLost' } }]; return []; },
    settled: () => waiting?.promise ?? Promise.resolve(),
    recover: async () => { recovered++; const outcome = delayed ? await factory() : raw; if (options.recovery) await options.recovery.promise; if (freed) throw Error('released device'); dead = false; generation++; loss = deferred(); if (outcome.alreadyLost) raw.destroy(); },
  };
  raw = { destroy() { options.events?.push('destroy'); dead = true; loss.resolve(); waiting?.resolve(); operations = operations.filter(o => o !== waiting); waiting = null; }, limits: {}, lost: loss.promise };
  const asked = options.asked ?? Promise.resolve(raw);
  const env = { ...flags, ...options.flags, ...options.env, record, onmessage: null, self: {}, WorkerGlobalScope: undefined,
    postMessage: data => { options.receive?.(data); if (data.type === 'reply') options.events?.push('reply:' + data.id); messages.push(data); },
    navigator: { gpu: { requestAdapter: async () => {
      if (options.adapter) return options.adapter.promise;
      const outcome = delayed ? await begin('recover').promise : 'ok';
      if (outcome === 'absent') return null;
      return { info: {}, requestDevice: async () => {
        if (!delayed) return asked;
        if (outcome === 'reject') throw Error('device request refused; fix: request an available adapter');
        return { ...raw, alreadyLost: outcome === 'lost' };
      } };
    } } },
    WebAssembly: { compileStreaming: response => { response.catch(() => {}); return options.compiled?.promise ?? Promise.resolve({}); } },
    fetch: (url, init) => { fetches.push({ url: String(url), init }); if (init?.signal?.aborted) return Promise.reject(Error('aborted')); if (options.sidecars && String(url).includes('.json')) return Promise.resolve({ ok: true, json: async () => ({ E0112: { template: 'invalid phase; fix: use 0 through 1', arguments: [] } }) }); if (String(url).includes('/assets/')) return Promise.resolve({ ok: true, arrayBuffer: async () => new ArrayBuffer(8) }); return new Promise((_, reject) => init?.signal?.addEventListener('abort', () => reject(Error('aborted')), { once: true })); },
    setTimeout: fn => { timers.set(++next, fn); registered.push(fn); timed.push(fn); return next; }, clearTimeout: id => timers.delete(id),
    requestAnimationFrame: fn => { frames.set(++next, fn); registered.push(fn); return next; }, cancelAnimationFrame: id => frames.delete(id),
    console: { error: error => messages.push({ logged: String(error) }) },
    decodeReport: bytes => JSON.parse(new TextDecoder().decode(bytes)), encode: () => new Uint8Array(), input: {}, argumentsShape: {}, seed: 1n, tickRate: 60, OMITTED_PUBLICATIONS: [],
    crypto: { subtle: { digest: async () => new ArrayBuffer(32) } },
    encodeWire() {}, decodeRefusal: () => 'E0112: invalid phase; fix: use 0 through 1', decodeReplies: bytes => bytes, recordedFrame: bytes => bytes,
    gpuTimestamps: false, webGpuDeviceDescriptor: () => undefined,
    bindEncoder: (raw, module, encoderOptions) => (factory = encoderOptions.request, { wasm, pointer: 1, device, draw(id, view, phase) {
      access('frame'); if ((options.losses && submits < options.losses) || options.failDraw?.()) { submits++; dead = true; loss.resolve(); }
      if (dead) { lostDraws++; throw Error('device lost; fix: recover'); }
      if (phase < 0) { errorBytes = new TextEncoder().encode('E0112: invalid phase; fix: use 0 through 1'); throw encoderOptions.refused?.() ?? Error('encoder refused frame; read its message; fix: validate a complete frame'); }
      submits++; out(new Uint8Array(32)); if (delayed) waiting = begin('present');
    } }),
  };
  env.AbortSignal = { any: AbortSignal.any.bind(AbortSignal), timeout: ms => { const c = new AbortController(); env.setTimeout(() => c.abort(), ms); return c.signal; } };
  const modules = {};
  env.loadModule = async path => {
    if (!modules[path]) {
      const source = options.modules?.[path];
      check(source, 'module supplied: ' + path);
      modules[path] = compile(source.replaceAll('import(', 'loadModule(').replace('export default function use', 'function use'), env, path.includes('assets') ? '({ make, arrive })' : path.includes('store') ? '({ default: use })' : '({ worker })');
    }
    return modules[path];
  };
  env.readSidecar = compile(options.refusalSource ?? globalThis.lifecycleRefusal, env, 'readSidecar');
  if (options.bundle) {
    env.seam = { ...env };
    env.loadStatic = path => modules[path] ??= compile(options.bundle[path].replaceAll('import(', 'loadModule('), env, 'bundleExports');
    env.loadModule = async path => env.loadStatic(path);
    env.loadStatic('./worker.mjs').serve();
  } else compile(source.replace('PAGE_START', '{}').replaceAll('import(', 'loadModule('), env, 'serve')();
  const send = (type, data = {}) => { const id = ++next; env.onmessage({ data: { type, id, ...data } }); return id; };
  const reply = id => messages.find(m => m.type === 'reply' && m.id === id);
  return { send, reply, messages, calls, frames, timers, fetches, registered, timed, device, raw, env,
    delay() { delayed = true; },
    pending: () => operations.map(o => o.kind),
    complete(kind, outcome) {
      const at = operations.findIndex(o => o.kind === kind); if (at < 0) return;
      const [work] = operations.splice(at, 1);
      if (kind !== 'recover') { if (waiting === work) waiting = null; if (outcome === 'lost') raw.destroy(); }
      work.resolve(outcome);
    },
    submits: () => submits, uploads: () => uploads, lostDraws: () => lostDraws, recovered: () => recovered,
    async start(held = false) { const id = send('start', { canvas: options.canvas ?? {}, facts: { width: 100, height: 100, ratio: 1 }, options: { held, bridge: [true, false, false] } }); await turns(); check(reply(id) && !reply(id).error, 'start succeeds: ' + JSON.stringify(reply(id))); },
    wait() { waiting = deferred(); }, release() { waiting?.resolve(); waiting = null; },
    frame() { for (const [id, fn] of [...frames]) { frames.delete(id); fn(1); } },
    async stop() { send('stop'); await turns(); },
  };
}

export const cases = {
  async close(s) {
    const h = await pageHost(s.host);
    try { await h.game.close(); await settled(h.game.close()); check(h.stops() === 1, 'one stop for sequential closes'); await settled(h.game.state().then(() => { throw Error('closed request accepted'); }, () => {})); }
    finally { h.remove(); }
  },
  async concurrentClose(s) {
    const h = await pageHost(s.host);
    try { await settled(Promise.all([h.game.close(), h.game.close()])); check(h.stops() === 1, 'one stop for overlapping closes'); }
    finally { h.remove(); }
  },
  async resize(s) {
    const h = await pageHost(s.host, { delay: true });
    try { h.resize(200); h.resize(100); h.replies.reverse().forEach(fn => fn()); await turns(); check(h.messages.filter(m => m.type === 'resize').map(m => m.facts.width).join() === '200,100', 'latest requested size reaches the worker'); }
    finally { await h.game.close(); h.remove(); }
  },
  async refusalSink(s) {
    const h = await pageHost(s.host, { refuse: true });
    try { h.resize(9000); await turns(); check(h.errors.some(e => /E0106.*fix:/.test(e)), 'event refusal reaches the default diagnostic sink'); }
    finally { await h.game.close(); h.remove(); }
  },
  async stopLoss(s) {
    const w = gameWorker(s.worker); await w.start(true); await w.stop();
    check(!w.calls.some(([, freed]) => freed), 'device destruction cannot read the freed session');
    check(!w.messages.some(m => m.type === 'failure'), 'device destruction cannot report after close');
    const id = w.send('state'); await turns(); check(w.reply(id)?.error, 'worker refuses a request after stop'); check(!w.calls.some(([, freed]) => freed), 'refused post-stop requests read no freed session');
  },
  async queuedStop(s) {
    const w = gameWorker(s.worker); await w.start(); w.wait(); w.send('resize', { facts: { width: 120, height: 100, ratio: 1 } }); await turns();
    const id = w.send('stop'); w.frame(); await turns(); check(w.reply(id), 'stop interrupts a pending frame');
    w.release(); await turns(); check(!w.calls.some(([, freed]) => freed), 'queued frame cannot read the freed session');
  },
  async queuedLoss(s) {
    const w = gameWorker(s.worker); await w.start(); w.wait(); w.send('resize', { facts: { width: 120, height: 100, ratio: 1 } }); await turns();
    w.frame(); w.raw.destroy(); w.release(); await turns();
    check(w.lostDraws() === 0, 'queued turn never draws on the lost device');
    check(w.recovered() === 1 && !w.messages.some(m => m.type === 'failure'), 'queued turn yields to loss recovery'); await w.stop();
  },
  async suspended(s) {
    const w = gameWorker(s.worker); await w.start(); w.send('suspend', { value: true }); await turns(); const before = w.submits();
    w.send('resize', { facts: { width: 120, height: 100, ratio: 1 } }); await turns(); check(w.submits() === before, 'suspended resize submits nothing');
    w.raw.destroy(); await turns(); check(w.submits() === before, 'suspended recovery submits nothing');
    w.send('suspend', { value: false }); await turns(); w.frame(); await turns(); check(w.recovered() === 1 && w.submits() > before, 'resume retains repaint demand'); await w.stop();
  },
  async firstLoss(s) { const w = gameWorker(s.worker, { earlyLoss: true }); await w.start(true); check(w.recovered() === 1, 'initial loss recovers before the first frame'); await w.stop(); },
  async frameRefusal(s) {
    const w = gameWorker(s.worker); await w.start(true); const id = w.send('draw', { phase: -0.25 }); await turns();
    check(/E0112: invalid phase; fix: use 0 through 1/.test(w.reply(id)?.error), 'frame refusal keeps the session repair'); await w.stop();
  },
  async diagnostic(s) {
    const w = gameWorker(s.worker, { typed: true }); await w.start(true); const refused = w.send('load', { bytes: [] }); const barrier = w.send('barrier'); await turns();
    check(w.timers.size > 0, 'diagnostics have a deadline covering fetch and body');
    for (let n = 0; n < 8; n++) { for (const [id, fn] of [...w.timers]) { w.timers.delete(id); fn(); } await turns(); }
    check(/E0112:.*fix:/.test(w.reply(refused)?.error) && w.reply(barrier), 'diagnostic fallback releases the serialized queue'); await w.stop();
  },
  async startingStop(s) {
    const compiled = deferred(), w = gameWorker(s.worker, { compiled });
    w.send('start', { canvas: {}, facts: {}, options: {} }); await turns(); const id = w.send('stop'); await turns();
    check(w.reply(id), 'stop interrupts unfinished startup'); compiled.resolve({}); await turns();
    check(!w.calls.length, 'retired compilation creates no session');
  },
};

function soundPage(source, options = {}) {
  const contexts = [], nodes = [], requests = [], modules = [], frames = new Map(), loads = deferred();
  let id = 0;
  class AudioContext {
    constructor() { this.state = 'suspended'; this.sampleRate = 48000; this.destination = {}; this.audioWorklet = { addModule: () => { const step = deferred(); modules.push(step); return step.promise; } }; contexts.push(this); }
    async suspend() { this.state = 'suspended'; }
    async resume() { this.state = 'running'; }
    async close() { this.state = 'closed'; this.onstatechange?.(); }
  }
  class AudioWorkletNode {
    constructor(context, name, config) { this.context = context; this.config = config.processorOptions; this.messages = []; this.port = { postMessage: m => this.messages.push(m), close() {} }; nodes.push(this); }
    connect() {} disconnect() { this.disconnected = true; }
  }
  const env = { AudioContext, AudioWorkletNode, readSidecar: async () => null, decodeRefusal: () => '',
    WebAssembly: { compileStreaming: () => options.loading ? loads.promise : Promise.resolve({}) }, fetch: () => Promise.resolve({}),
    requestAnimationFrame: fn => { frames.set(++id, fn); return id; }, cancelAnimationFrame: id => frames.delete(id),
  };
  const gate = { gestured: true }, listen = () => {};
  const controller = compile(source, env, 'page')(async (type, { value }) => { requests.push(value); if (value.sounds) return { sounds: [], hz: 60 }; if (options.ack && value.port) await options.ack.promise; return {}; }, listen, true, gate);
  const start = async () => { for (const fn of frames.values()) fn(); frames.clear(); await turns(); };
  return { controller, contexts, nodes, requests, modules, loads, gate, start };
}
cases.soundClock = async s => {
  const h = soundPage(s.sound); await h.start(); h.modules[0].resolve(); await h.controller.ready;
  await h.contexts[0].close(); await turns(); h.controller.clock(false); h.modules[1].resolve(); await turns();
  const node = h.nodes.at(-1), last = node.messages.filter(m => 'held' in m).at(-1)?.held ?? node.config.held;
  check(last === false, 'replacement mixer applies the newest clock'); await h.controller.close();
};
cases.soundClose = async s => {
  const h = soundPage(s.sound); await h.start();
  await settled(h.controller.close()); check(h.contexts[0].state === 'closed', 'close releases a context still loading its worklet');
  h.modules[0].resolve(); await turns();
  check(h.nodes.length === 0 && !h.requests.some(r => r.port || r.open), 'retired worklet creates no node and posts no worker request');
};
cases.soundLoading = async s => {
  const h = soundPage(s.sound, { loading: true }); await h.start(); await settled(h.controller.close());
  h.loads.resolve({}); await turns(); check(h.contexts.length === 0, 'closed sound creates no late context');
};
cases.soundAck = async s => {
  const ack = deferred(), h = soundPage(s.sound, { ack }); await h.start(); h.modules[0].resolve(); await turns();
  await h.controller.close(); const count = h.requests.length; ack.resolve(); await turns();
  check(h.requests.length === count && h.contexts.every(c => c.state === 'closed'), 'late sound acknowledgement sends no open and closes no replacement');
};
cases.assetBody = async s => {
  for (const failed of ['facts', 'catalogue', 'records']) {
    const calls = [], bytes = new Uint8Array(8), memory = new WebAssembly.Memory({ initial: 1 });
    const env = { fetch: async url => String(url).includes(failed) ? new Response(new ReadableStream({ start(c) { c.error(Error('body interrupted')); } })) : new Response(bytes) };
    const make = compile(s.assets, env, 'make');
    let error;
    try { await make({ device: { generation: () => 1, lost: () => new Promise(() => {}) }, wasm: { memory, pictures_facts: () => 1n }, pointer: 1,
      signal: new AbortController().signal, output: () => bytes, current() {}, wait: work => work, put() {}, invoke(name) { calls.push(name); if (name === 'absent') throw Error('E0837: missing asset; fix: serve its record'); } }, bytes); }
    catch (e) { error = String(e); }
    check(failed === 'records' ? calls.includes('absent') && /E0837.*fix:/.test(error) : error?.includes(`assets/${failed} did not arrive; fix:`), `failed ${failed} body keeps the named asset refusal`);
  }
};

cases.sharedStop = async s => {
  for (const phase of ['starting', 'recovering']) {
    const opening = deferred(), recovery = deferred(), messages = [], frames = new Map();
    let freed = 0, closed = 0, borrowed = false;
    const session = { adapter: () => ({}), generation: () => 1, lost: () => new Promise(() => {}), pending: () => false, poll: () => [], recover: async () => { borrowed = true; try { await recovery.promise; } finally { borrowed = false; } }, free: () => { check(!borrowed, 'release waits for a wasm borrow to return'); freed++; } };
    const host = { postMessage: data => messages.push(data), requestAnimationFrame: fn => { frames.set(1, fn); return 1; }, cancelAnimationFrame: id => frames.delete(id), close: () => closed++ };
    compile(s.shared, { decodeReplies: rows => rows }, 'serve')(() => opening.promise, host);
    host.onmessage({ data: { type: 'start' } }); await turns();
    if (phase === 'recovering') { opening.resolve(session); await turns(); host.onmessage({ data: { type: 'recover' } }); await turns(); }
    host.onmessage({ data: { type: 'stop' } }); await turns();
    check(closed === 1 && messages.some(m => m.stopped), `shared worker stops during ${phase}`);
    const after = messages.length; opening.resolve(session); recovery.resolve(); await turns();
    check(messages.length === after && freed === 1 && frames.size === 0, `retired ${phase} cannot publish a device`);
  }
};
cases.closeCounts = async s => {
  for (const size of [8, 64]) {
    const h = await pageHost(s.host);
    try { await settled(Promise.all(Array.from({ length: size }, () => h.game.close()))); check(h.stops() === 1, 'one stop independent of close count'); check(h.callbacks.length === 2, 'listeners removed exactly once'); }
    finally { h.remove(); }
  }
};
cases.diagnosticBodies = async s => {
  for (const kind of ['headers', 'body']) {
    const timers = new Map(); let next = 0, signal;
    const read = compile(s.refusal, {
      AbortSignal: { any: AbortSignal.any.bind(AbortSignal), timeout: () => {
        const c = new AbortController(), id = ++next;
        timers.set(id, () => { timers.delete(id); c.abort(); }); return c.signal;
      } },
      fetch: (url, init) => {
        signal = init.signal;
        const body = () => new Promise((_, reject) => signal.addEventListener('abort', () => reject(Error('aborted')), { once: true }));
        return kind === 'headers' ? body() : Promise.resolve({ ok: true, json: body });
      },
    }, 'readSidecar');
    const pending = read('https://example.test/refusals.json'); await turns();
    check(timers.size === 1, 'one deadline covers the complete diagnostic');
    for (const fn of timers.values()) fn();
    check(await pending === null && signal.aborted && timers.size === 0, `${kind} deadline aborts and returns the fallback`);
  }
};
