// Development-only browser shell for whole-instance game reload
// (LLP 1183.009 O6, O8, O11, O12, O14, O15; LLP 1229 D4 Slice 3).
// Stacks each generation's presentation <canvas> over the author's <canvas> from generation 0
// onward so transferControlToOffscreen() is never called on the author's <canvas>.

const WARM_BUDGET_MS = 10_000;
const HOLD_BUDGET_MS = 2_000;

/** Thin RPC client over one `web-worker.mjs` instance with timeout enforcement. */
export function createWorkerClient(workerUrl) {
  const worker = new Worker(workerUrl, { type: 'module' });
  let seq = 0;
  const pending = new Map();
  let onFailure = null;

  worker.onmessage = ({ data }) => {
    if (data?.type === 'failure') {
      onFailure?.(data.error);
      return;
    }
    const entry = pending.get(data.id);
    if (!entry) return;
    pending.delete(data.id);
    clearTimeout(entry.timer);
    if (data.ok) entry.resolve(data.result);
    else entry.reject(new Error(data.error || 'worker call failed'));
  };
  worker.onerror = ev => {
    const msg = ev?.message || 'worker crashed';
    for (const entry of pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(new Error(msg));
    }
    pending.clear();
    onFailure?.(msg);
  };

  const call = (op, payload = {}, { timeoutMs = 5_000, transfer = [] } = {}) =>
    new Promise((resolve, reject) => {
      const id = ++seq;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`${op} timed out after ${timeoutMs} ms`));
      }, timeoutMs);
      pending.set(id, { resolve, reject, timer });
      worker.postMessage({ id, op, payload }, transfer);
    });

  return {
    call,
    setOnFailure(fn) {
      onFailure = fn;
    },
    terminate() {
      for (const entry of pending.values()) {
        clearTimeout(entry.timer);
        entry.reject(new Error('worker terminated'));
      }
      pending.clear();
      worker.terminate();
    },
  };
}

/**
 * Pure input-queue reconciler for keys pressed/released during the O8 hold window (`O12`, Law 6):
 * a key pressed and released inside the hold gives neither event; a key still down stays held.
 */
export function compactHoldQueue(events) {
  const out = [];
  const pressedAt = new Map();
  for (const ev of events) {
    if (ev.type === 'keydown') {
      pressedAt.set(ev.code, out.length);
      out.push(ev);
    } else if (ev.type === 'keyup' && pressedAt.has(ev.code)) {
      out[pressedAt.get(ev.code)] = null;
      pressedAt.delete(ev.code);
    } else {
      out.push(ev);
    }
  }
  return out.filter(Boolean);
}

/**
 * Mounts the stacked-canvas reload shell over `authorCanvas` (never transferring control of
 * `authorCanvas` itself) and subscribes to `/dev/reload/stream`.
 */
export async function mountReloadShell(authorCanvas, { keyMap = {}, workerUrl = '/dev/web-worker.mjs' } = {}) {
  const parent = authorCanvas.parentElement;
  const wrapper = document.createElement('div');
  wrapper.style.position = 'relative';
  wrapper.style.display = 'inline-block';
  parent.insertBefore(wrapper, authorCanvas);
  wrapper.appendChild(authorCanvas);

  const statusBar = document.createElement('div');
  statusBar.dataset.exactReloadStatus = 'true';
  statusBar.style.fontFamily = 'ui-monospace, SFMono-Regular, Menlo, monospace';
  statusBar.style.fontSize = '12px';
  statusBar.style.padding = '6px 8px';
  statusBar.style.opacity = '0.85';
  wrapper.insertAdjacentElement('afterend', statusBar);

  const setStatus = text => {
    statusBar.textContent = text;
  };

  let active = null;
  let holding = false;
  let holdQueue = [];
  const heldCodes = new Set();

  const makePresentationCanvas = () => {
    const c = document.createElement('canvas');
    const rect = authorCanvas.getBoundingClientRect();
    c.width = Math.max(1, Math.round((rect.width || authorCanvas.width || 640) * (devicePixelRatio || 1)));
    c.height = Math.max(1, Math.round((rect.height || authorCanvas.height || 360) * (devicePixelRatio || 1)));
    c.style.position = 'absolute';
    c.style.inset = '0';
    c.style.width = '100%';
    c.style.height = '100%';
    c.style.pointerEvents = 'none';
    c.style.visibility = 'hidden';
    wrapper.appendChild(c);
    return c;
  };

  const stillHeldActions = () => {
    const seen = new Set();
    const out = [];
    for (const code of heldCodes) {
      const action = keyMap[code];
      if (action && !seen.has(action)) {
        seen.add(action);
        out.push({ player: 0, action });
      }
    }
    return out;
  };

  const forwardInput = async (client, ev) => {
    const action = keyMap[ev.code];
    if (!action) return;
    await client.call('input', {
      kind: { name: ev.type === 'keydown' ? 'Pressed' : 'Released', 0: action },
      at: ev.timeStamp,
    });
  };

  authorCanvas.tabIndex = authorCanvas.tabIndex < 0 ? 0 : authorCanvas.tabIndex;
  authorCanvas.addEventListener('keydown', ev => {
    if (!keyMap[ev.code]) return;
    ev.preventDefault();
    if (heldCodes.has(ev.code)) return;
    const already = [...heldCodes].some(c => keyMap[c] === keyMap[ev.code]);
    heldCodes.add(ev.code);
    if (already) return;
    if (holding) holdQueue.push({ type: 'keydown', code: ev.code, timeStamp: ev.timeStamp });
    else if (active) forwardInput(active.client, ev).catch(() => {});
  });
  authorCanvas.addEventListener('keyup', ev => {
    if (!keyMap[ev.code] || !heldCodes.delete(ev.code)) return;
    ev.preventDefault();
    if ([...heldCodes].some(c => keyMap[c] === keyMap[ev.code])) return;
    if (holding) holdQueue.push({ type: 'keyup', code: ev.code, timeStamp: ev.timeStamp });
    else if (active) forwardInput(active.client, ev).catch(() => {});
  });

  async function applyGeneration(genInfo) {
    const t0 = performance.now();
    const canvas = makePresentationCanvas();
    const offscreen = canvas.transferControlToOffscreen();
    const client = createWorkerClient(workerUrl);
    const rect = authorCanvas.getBoundingClientRect();
    const width = rect.width || authorCanvas.width || 640;
    const height = rect.height || authorCanvas.height || 360;
    const scale = devicePixelRatio || 1;

    try {
      await client.call(
        'warm',
        {
          gen: genInfo.gen,
          wasmUrl: genInfo.wasmUrl,
          schemaUrl: genInfo.schemaUrl,
          wireUrl: '/dev/wire.mjs',
          ringUrl: '/dev/ring/ring.mjs',
          canvas: offscreen,
          width,
          height,
          scale,
        },
        { timeoutMs: WARM_BUDGET_MS, transfer: [offscreen] },
      );
    } catch (err) {
      client.terminate();
      canvas.remove();
      setStatus(`gen ${genInfo.gen} abandoned (warm): ${err.message}`);
      return { ok: false, stage: 'warm', error: err.message };
    }

    if (!active) {
      const started = await client.call('start', {}, { timeoutMs: HOLD_BUDGET_MS });
      canvas.style.visibility = 'visible';
      active = { gen: genInfo.gen, client, canvas };
      setStatus(`gen ${genInfo.gen} started at tick ${started.tick} (${Math.round(performance.now() - t0)} ms)`);
      return { ok: true, outcome: 'started', tick: started.tick };
    }

    const old = active;
    holding = true;
    holdQueue = [];
    const holdStart = performance.now();
    try {
      await old.client.call('hold', {}, { timeoutMs: HOLD_BUDGET_MS });
      const carried = await old.client.call('carry', {}, { timeoutMs: HOLD_BUDGET_MS });
      const adopted = await client.call(
        'adopt',
        {
          save: carried.save,
          argsBytes: carried.argsBytes,
          seed: carried.seed,
          allowRestart: genInfo.allowRestart !== false,
          stillHeld: stillHeldActions(),
        },
        { timeoutMs: HOLD_BUDGET_MS },
      );
      await client.call('draw', {}, { timeoutMs: HOLD_BUDGET_MS });
      if (performance.now() - holdStart > HOLD_BUDGET_MS) {
        throw new Error(`hold exceeded ${HOLD_BUDGET_MS} ms budget`);
      }
      await client.call('show', {}, { timeoutMs: HOLD_BUDGET_MS });
      canvas.style.visibility = 'visible';
      old.canvas.remove();
      old.client.call('end').catch(() => {}).finally(() => old.client.terminate());
      active = { gen: genInfo.gen, client, canvas };
      holding = false;
      for (const ev of compactHoldQueue(holdQueue)) {
        await forwardInput(client, ev);
      }
      holdQueue = [];
      const holdMs = Math.round(performance.now() - holdStart);
      const why = adopted.refusal ? ` (${adopted.refusal})` : adopted.paused ? ' (paused: no tick ran)' : '';
      setStatus(`gen ${genInfo.gen} ${adopted.outcome}${why} at tick ${adopted.tick} (hold ${holdMs} ms)`);
      return { ok: true, ...adopted, holdMs };
    } catch (err) {
      client.terminate();
      canvas.remove();
      holding = false;
      await old.client.call('resume', {}, { timeoutMs: HOLD_BUDGET_MS }).catch(() => {});
      for (const ev of compactHoldQueue(holdQueue)) {
        await forwardInput(old.client, ev).catch(() => {});
      }
      holdQueue = [];
      setStatus(`gen ${genInfo.gen} abandoned: ${err.message} (kept gen ${old.gen})`);
      return { ok: false, stage: 'adopt', error: err.message };
    }
  }

  const sse = new EventSource('/dev/reload/stream');
  sse.addEventListener('generation', ev => {
    const info = JSON.parse(ev.data);
    applyGeneration(info);
  });
  sse.addEventListener('diagnostic', ev => {
    const info = JSON.parse(ev.data);
    setStatus(`build failed: ${info.message}`);
  });

  return {
    applyGeneration,
    close() {
      sse.close();
      active?.client?.terminate();
    },
  };
}
