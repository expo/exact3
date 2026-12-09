// Development-only O14 reload worker (LLP 1183.009 O6–O14, LLP 1229 D4 Slice 3).
// Lives strictly under `game/dev/` (zero shipped bytes in `game/web/` delivery bundles).
// Answers the ten O14 commands (`warm`, `hold`, `carry`, `adopt`, `draw`, `show`, `resume`,
// `end`, `forked`, `content`) plus `start`, `input`, and `resize` for one generation's Wasm module.

let wasm = null;
let ptr = 0;
let device = null;
let submitFrame = null;
let rawDevice = null;
let schema = null;
let wire = null;
let ring = null;
let generation = 0;
let held = true;
let staged = false;
let stopped = false;
let raf = null;
let canvasSize = [640, 360, 1];
let currentArgs = new Uint8Array(0);
let currentSeed = 1n;

const enc = new TextEncoder();
const dec = new TextDecoder();

const outBytes = () => new Uint8Array(wasm.memory.buffer, wasm.output(ptr), wasm.output_len(ptr));
const msgText = () => {
  const plen = wasm.panic_len?.() ?? 0;
  if (plen > 0) {
    return dec.decode(new Uint8Array(wasm.memory.buffer, wasm.panic_message(), plen));
  }
  return dec.decode(new Uint8Array(wasm.memory.buffer, wasm.message(ptr), wasm.message_len(ptr)));
};

function putBytes(bytes) {
  const addr = wasm.allocate(ptr, bytes.length);
  if (!addr && bytes.length > 0) throw new Error(msgText() || 'wasm allocate failed');
  if (bytes.length > 0) new Uint8Array(wasm.memory.buffer, addr, bytes.length).set(bytes);
}

function callWasm(name, ...args) {
  if (stopped) throw new Error('worker stopped');
  if (wasm.panicked(ptr)) throw new Error(`poisoned session: ${msgText()}`);
  const rc = wasm[name](ptr, ...args);
  if (rc !== 0) throw new Error(msgText() || `${name} refused (${rc})`);
}

function stopLoop() {
  if (raf !== null) {
    cancelAnimationFrame(raf);
    raf = null;
  }
}

async function drawOnce(phase = 1.0) {
  if (!device || !submitFrame) return { drawn: false, frameBytes: 0 };
  callWasm('frame', 0, phase);
  const frame = outBytes();
  const arenaLen = wasm.output_arena_len ? wasm.output_arena_len(ptr) : 0;
  const frameCopy = new Uint8Array(frame);
  if (frameCopy.length > 0) {
    const encoded = arenaLen > 0 ? frameCopy : ring.encodeWire(frameCopy);
    await submitFrame(encoded);
  }
  return { drawn: true, frameBytes: frameCopy.length };
}

function scheduleTick() {
  if (held || staged || stopped || raf !== null) return;
  raf = requestAnimationFrame(async now => {
    raf = null;
    if (held || staged || stopped) return;
    try {
      callWasm('live', now);
      const turn = JSON.parse(dec.decode(outBytes()));
      if (turn.draw) await drawOnce(turn.phase ?? 1.0);
    } catch (err) {
      stopLoop();
      postMessage({ type: 'failure', generation, error: String(err?.message ?? err) });
      return;
    }
    scheduleTick();
  });
}

function packAdoptPayload(argsBytes, seedBigInt, saveBytes) {
  const buf = new Uint8Array(4 + argsBytes.length + 8 + saveBytes.length);
  const view = new DataView(buf.buffer);
  view.setUint32(0, argsBytes.length, true);
  buf.set(argsBytes, 4);
  view.setBigUint64(4 + argsBytes.length, seedBigInt, true);
  buf.set(saveBytes, 4 + argsBytes.length + 8);
  return buf;
}

const handlers = {
  async warm({ gen, wasmUrl, schemaUrl, wireUrl, ringUrl, canvas, width, height, scale }) {
    generation = gen;
    canvasSize = [width ?? 640, height ?? 360, scale ?? 1];
    [schema, wire, ring] = await Promise.all([
      import(schemaUrl),
      import(wireUrl),
      import(ringUrl),
    ]);
    currentSeed = BigInt(schema.seed ?? 1n);
    currentArgs = wire.encode(schema.defaultArgs ?? {}, schema.argumentsShape);

    const response = await fetch(wasmUrl);
    if (!response.ok) throw new Error(`failed to fetch ${wasmUrl} (${response.status})`);
    const { instance } = await WebAssembly.instantiateStreaming(response, {});
    wasm = instance.exports;
    ptr = wasm.session_new(generation, BigInt(generation));
    if (!ptr) throw new Error('session_new returned null');

    if (canvas && navigator.gpu) {
      const adapter = await navigator.gpu.requestAdapter();
      if (!adapter) throw new Error('WebGPU adapter unavailable');
      rawDevice = await adapter.requestDevice();
      const bound = await ring.bindEncoder(rawDevice, canvas, {
        width: Math.max(1, Math.round(canvasSize[0] * canvasSize[2])),
        height: Math.max(1, Math.round(canvasSize[1] * canvasSize[2])),
      });
      device = bound.device;
      submitFrame = bound.submit;
    }
    return { generation, surface: Boolean(device) };
  },

  async start({ argsBytes, seed } = {}) {
    if (argsBytes) currentArgs = new Uint8Array(argsBytes);
    if (seed !== undefined) currentSeed = BigInt(seed);
    const init = new Uint8Array(currentArgs.length + 8);
    init.set(currentArgs, 0);
    new DataView(init.buffer).setBigUint64(currentArgs.length, currentSeed, true);
    putBytes(init);
    callWasm('make');
    if (device) callWasm('attach', 0, canvasSize[0], canvasSize[1], canvasSize[2]);
    staged = false;
    held = false;
    await drawOnce(1.0);
    scheduleTick();
    callWasm('hash');
    return { tick: Number(wasm.next_tick(ptr)), hash: dec.decode(outBytes()) };
  },

  async hold() {
    held = true;
    stopLoop();
    callWasm('hash');
    return { tick: Number(wasm.next_tick(ptr)), hash: dec.decode(outBytes()) };
  },

  async carry() {
    held = true;
    stopLoop();
    callWasm(wasm.save_with_content ? 'save_with_content' : 'save');
    const save = new Uint8Array(outBytes());
    let holding = [];
    if (wasm.holding_actions) {
      callWasm('holding_actions');
      holding = dec
        .decode(outBytes())
        .split('\n')
        .filter(Boolean)
        .map(line => {
          const [player, action] = line.split('\t');
          return { player: Number(player), action };
        });
    }
    callWasm('hash');
    const hash = dec.decode(outBytes());
    return {
      tick: Number(wasm.next_tick(ptr)),
      hash,
      save,
      argsBytes: currentArgs,
      seed: currentSeed.toString(),
      holding,
    };
  },

  async adopt({ save, argsBytes, seed, allowRestart = true, stillHeld = [] }) {
    if (argsBytes) currentArgs = new Uint8Array(argsBytes);
    if (seed !== undefined) currentSeed = BigInt(seed);
    const payload = packAdoptPayload(currentArgs, currentSeed, new Uint8Array(save));
    putBytes(payload);
    callWasm('adopt_staged', allowRestart ? 1 : 0);
    const adopted = JSON.parse(dec.decode(outBytes()));
    staged = true;
    held = true;

    callWasm('probe_fork');
    const probe = JSON.parse(dec.decode(outBytes()));

    if (device) callWasm('attach', 0, canvasSize[0], canvasSize[1], canvasSize[2]);

    if (wasm.reconcile_actions) {
      const lines = stillHeld.map(item => `${item.player ?? 0}\t${item.action}`).join('\n');
      putBytes(enc.encode(lines));
      callWasm('reconcile_actions');
    }

    return {
      outcome: adopted.outcome,
      refusal: adopted.refusal,
      tick: adopted.tick,
      hash: adopted.hash,
      paused: probe.paused,
      ticksRun: probe.ticks_run,
      forkHash: probe.hash,
    };
  },

  async draw() {
    return drawOnce(1.0);
  },

  async show() {
    callWasm('commit_staged');
    staged = false;
    held = false;
    scheduleTick();
    callWasm('hash');
    return { tick: Number(wasm.next_tick(ptr)), hash: dec.decode(outBytes()) };
  },

  async resume() {
    held = false;
    scheduleTick();
    callWasm('hash');
    return { tick: Number(wasm.next_tick(ptr)), hash: dec.decode(outBytes()) };
  },

  async forked() {
    callWasm('forked_save');
    return { save: new Uint8Array(outBytes()) };
  },

  async content({ bytes }) {
    if (!wasm.content) throw new Error('game does not declare supplied content');
    putBytes(new Uint8Array(bytes));
    callWasm('content');
    return { ok: true };
  },

  async input({ kind, at }) {
    if (held || staged || stopped) return { queued: false };
    wasm.stamp(ptr, Number.isFinite(at) ? at : performance.now());
    putBytes(wire.encode({ at: wasm.next_tick(ptr), player: 0, kind }, schema.input));
    callWasm('input');
    return { queued: true };
  },

  async resize({ width, height, scale }) {
    canvasSize = [width, height, scale];
    if (device && ptr) callWasm('resize', 0, width, height, scale);
    return { ok: true };
  },

  async end() {
    stopped = true;
    held = true;
    stopLoop();
    try {
      rawDevice?.destroy?.();
    } catch {}
    if (wasm && ptr) {
      try {
        wasm.session_free(ptr);
      } catch {}
      ptr = 0;
    }
    return { ended: true };
  },
};

self.onmessage = async ({ data }) => {
  const { id, op, payload = {} } = data;
  try {
    const fn = handlers[op];
    if (!fn) throw new Error(`unknown O14 op: ${op}`);
    const result = await fn(payload);
    const transfer = result?.save instanceof Uint8Array ? [result.save.buffer] : [];
    postMessage({ id, ok: true, result }, transfer);
  } catch (err) {
    postMessage({ id, ok: false, error: String(err?.message ?? err) });
  }
};
