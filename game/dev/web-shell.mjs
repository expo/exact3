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

// EventSource acknowledges receipt before a worker warms. Deduplicate inside the
// queue so a reconnect retries a failed swap even if the first attempt is still running.
export function createReloadQueue() {
  let serial = Promise.resolve();
  let applied;
  return (fn, eventId) => {
    const next = serial.then(async () => {
      if (eventId && eventId === applied) return;
      const result = await fn();
      if (eventId && result.ok) applied = eventId;
      return result;
    });
    serial = next.catch(() => {});
    return next;
  };
}

/** Stacks presentation canvases over the author's canvas, which keeps focus and input. */
export async function mountReloadShell(
  authorCanvas,
  { keyMap = {}, defaultArgs, workerUrl = '/dev/web-worker.mjs' } = {},
) {
  const parent = authorCanvas.parentElement;
  const wrapper = document.createElement('div');
  wrapper.dataset.exactReloadWrapper = 'true';
  wrapper.style.position = 'relative';
  wrapper.style.display = 'inline-block';
  parent.insertBefore(wrapper, authorCanvas);
  wrapper.appendChild(authorCanvas);

  const statusBar = document.createElement('div');
  statusBar.dataset.exactReloadStatus = 'true';
  statusBar.style.fontFamily = 'ui-monospace, SFMono-Regular, Menlo, monospace';
  statusBar.style.fontSize = '12px';
  statusBar.style.padding = '6px 8px';
  statusBar.style.whiteSpace = 'pre-wrap';
  statusBar.style.opacity = '0.85';
  wrapper.insertAdjacentElement('afterend', statusBar);

  let lastStatus = '';
  const setStatus = text => {
    lastStatus = text;
    statusBar.textContent = text;
  };

  let active = null; // { gen, genInfo, client, canvas }
  let kept = null; // { genInfo, carried }
  let holding = false;
  let closed = false;
  let holdQueue = [];
  const heldCodes = new Set();
  const events = [];
  const enqueue = createReloadQueue();

  const record = ev => {
    events.push(ev);
    return ev;
  };

  const makePresentationCanvas = gen => {
    const c = document.createElement('canvas');
    c.dataset.exactReloadGen = String(gen);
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
  const onKeyDown = ev => {
    if (closed || !keyMap[ev.code]) return;
    ev.preventDefault();
    if (heldCodes.has(ev.code)) return;
    const already = [...heldCodes].some(c => keyMap[c] === keyMap[ev.code]);
    heldCodes.add(ev.code);
    if (already) return;
    if (holding) holdQueue.push({ type: 'keydown', code: ev.code, timeStamp: ev.timeStamp });
    else if (active) forwardInput(active.client, ev).catch(() => {});
  };
  const onKeyUp = ev => {
    if (closed || !keyMap[ev.code] || !heldCodes.delete(ev.code)) return;
    ev.preventDefault();
    if ([...heldCodes].some(c => keyMap[c] === keyMap[ev.code])) return;
    if (holding) holdQueue.push({ type: 'keyup', code: ev.code, timeStamp: ev.timeStamp });
    else if (active) forwardInput(active.client, ev).catch(() => {});
  };
  authorCanvas.addEventListener('keydown', onKeyDown);
  authorCanvas.addEventListener('keyup', onKeyUp);

  async function warmCandidate(genInfo) {
    const canvas = makePresentationCanvas(genInfo.gen);
    const offscreen = canvas.transferControlToOffscreen();
    const client = createWorkerClient(workerUrl);
    const rect = authorCanvas.getBoundingClientRect();
    const width = rect.width || authorCanvas.width || 640;
    const height = rect.height || authorCanvas.height || 360;
    const scale = devicePixelRatio || 1;
    try {
      const warmed = await client.call(
        'warm',
        {
          gen: genInfo.gen,
          wasmUrl: genInfo.wasmUrl,
          schemaUrl: genInfo.schemaUrl,
          wireUrl: '/dev/wire.mjs',
          ringUrl: '/dev/ring/ring.mjs',
          repliesUrl: '/dev/ring/shared/replies.mjs',
          defaultArgs: genInfo.defaultArgs ?? defaultArgs,
          canvas: offscreen,
          width,
          height,
          scale,
        },
        { timeoutMs: WARM_BUDGET_MS, transfer: [offscreen] },
      );
      return { ok: true, canvas, client, warmed };
    } catch (err) {
      client.terminate();
      canvas.remove();
      return { ok: false, error: err.message };
    }
  }

  async function applyGenerationNow(genInfo) {
    if (closed) return record({ ok: false, gen: genInfo.gen, stage: 'closed', error: 'shell closed' });
    const t0 = performance.now();
    const cand = await warmCandidate(genInfo);
    if (closed) {
      if (cand.ok) {
        cand.client.terminate();
        cand.canvas.remove();
      }
      return record({ ok: false, gen: genInfo.gen, stage: 'closed', error: 'shell closed' });
    }
    if (!cand.ok) {
      setStatus(`gen ${genInfo.gen} abandoned (warm): ${cand.error}`);
      return record({ ok: false, gen: genInfo.gen, stage: 'warm', error: cand.error });
    }
    const { canvas, client, warmed } = cand;

    if (!active) {
      try {
        const started = await client.call('start', {}, { timeoutMs: HOLD_BUDGET_MS });
        canvas.style.visibility = 'visible';
        active = { gen: genInfo.gen, genInfo, client, canvas };
        setStatus(
          `gen ${genInfo.gen} started at tick ${started.tick} (${Math.round(performance.now() - t0)} ms)`,
        );
        return record({
          ok: true,
          gen: genInfo.gen,
          outcome: 'started',
          tick: started.tick,
          hash: started.hash,
          surface: warmed.surface,
        });
      } catch (err) {
        client.terminate();
        canvas.remove();
        setStatus(`gen ${genInfo.gen} abandoned (start): ${err.message}`);
        return record({ ok: false, gen: genInfo.gen, stage: 'start', error: err.message });
      }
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
      const drawn = await client.call('draw', {}, { timeoutMs: HOLD_BUDGET_MS });
      if (performance.now() - holdStart > HOLD_BUDGET_MS) {
        throw new Error(`hold exceeded ${HOLD_BUDGET_MS} ms budget`);
      }
      await client.call('show', {}, { timeoutMs: HOLD_BUDGET_MS });
      canvas.style.visibility = 'visible';
      old.canvas.remove();
      old.client.call('end').catch(() => {}).finally(() => old.client.terminate());
      kept = { genInfo: old.genInfo, carried };
      active = { gen: genInfo.gen, genInfo, client, canvas };
      holding = false;
      for (const ev of compactHoldQueue(holdQueue)) {
        await forwardInput(client, ev);
      }
      holdQueue = [];
      const holdMs = Math.round(performance.now() - holdStart);
      const why = adopted.refusal
        ? ` (${adopted.refusal})`
        : adopted.paused
          ? ' (paused: no tick ran)'
          : '';
      setStatus(
        `gen ${genInfo.gen} ${adopted.outcome}${why} at tick ${adopted.tick} (hold ${holdMs} ms)`,
      );
      return record({
        ok: true,
        gen: genInfo.gen,
        ...adopted,
        surface: warmed.surface,
        drawn: drawn.drawn,
        frameBytes: drawn.frameBytes,
        holdMs,
      });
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
      return record({ ok: false, gen: genInfo.gen, stage: 'adopt', error: err.message });
    }
  }

  const applyGeneration = genInfo => enqueue(() => applyGenerationNow(genInfo));

  /** `back` (O11/O15): returns to the kept previous generation and carried save without rebuild. */
  const back = () =>
    enqueue(async () => {
      if (closed) return record({ ok: false, outcome: 'refused', error: 'shell closed' });
      if (!kept) return record({ ok: false, outcome: 'refused', error: 'no kept generation' });
      const target = kept;
      const old = active;
      const cand = await warmCandidate(target.genInfo);
      if (!cand.ok) {
        return record({ ok: false, gen: target.genInfo.gen, stage: 'back-warm', error: cand.error });
      }
      const { canvas, client, warmed } = cand;
      try {
        const adopted = await client.call(
          'adopt',
          {
            save: target.carried.save,
            argsBytes: target.carried.argsBytes,
            seed: target.carried.seed,
            allowRestart: false,
            stillHeld: stillHeldActions(),
          },
          { timeoutMs: HOLD_BUDGET_MS },
        );
        const drawn = await client.call('draw', {}, { timeoutMs: HOLD_BUDGET_MS });
        await client.call('show', {}, { timeoutMs: HOLD_BUDGET_MS });
        canvas.style.visibility = 'visible';
        old?.canvas?.remove();
        old?.client?.call('end').catch(() => {}).finally(() => old.client.terminate());
        active = { gen: target.genInfo.gen, genInfo: target.genInfo, client, canvas };
        setStatus(`gen ${target.genInfo.gen} rolled-back at tick ${adopted.tick}`);
        return record({
          ok: true,
          gen: target.genInfo.gen,
          outcome: 'rolled-back',
          tick: adopted.tick,
          hash: adopted.hash,
          surface: warmed.surface,
          drawn: drawn.drawn,
        });
      } catch (err) {
        client.terminate();
        canvas.remove();
        return record({ ok: false, gen: target.genInfo.gen, stage: 'back', error: err.message });
      }
    });

  /** `restart` (O15): starts a fresh tick-0 world under the active generation. */
  const restart = () =>
    enqueue(async () => {
      if (closed) return record({ ok: false, outcome: 'refused', error: 'shell closed' });
      if (!active) return record({ ok: false, outcome: 'refused', error: 'no active generation' });
      const old = active;
      const cand = await warmCandidate(old.genInfo);
      if (!cand.ok) {
        return record({ ok: false, gen: old.gen, stage: 'restart-warm', error: cand.error });
      }
      const { canvas, client, warmed } = cand;
      try {
        await old.client.call('hold', {}, { timeoutMs: HOLD_BUDGET_MS });
        const carried = await old.client.call('carry', {}, { timeoutMs: HOLD_BUDGET_MS });
        const started = await client.call('start', {}, { timeoutMs: HOLD_BUDGET_MS });
        canvas.style.visibility = 'visible';
        old.canvas.remove();
        old.client.call('end').catch(() => {}).finally(() => old.client.terminate());
        kept = { genInfo: old.genInfo, carried };
        active = { gen: old.gen, genInfo: old.genInfo, client, canvas };
        setStatus(`gen ${old.gen} restarted at tick ${started.tick}`);
        return record({
          ok: true,
          gen: old.gen,
          outcome: 'restarted',
          tick: started.tick,
          hash: started.hash,
          surface: warmed.surface,
        });
      } catch (err) {
        client.terminate();
        canvas.remove();
        await old.client.call('resume', {}, { timeoutMs: HOLD_BUDGET_MS }).catch(() => {});
        return record({ ok: false, gen: old.gen, stage: 'restart', error: err.message });
      }
    });

  const sse = new EventSource('/dev/reload/stream');
  const onGeneration = ev => enqueue(() => applyGenerationNow(JSON.parse(ev.data)), ev.lastEventId);
  const onDiagnostic = ev => enqueue(() => {
    if (!closed) statusBar.textContent = JSON.parse(ev.data).message ?? lastStatus;
  });
  sse.addEventListener('generation', onGeneration);
  sse.addEventListener('diagnostic', onDiagnostic);

  return {
    applyGeneration,
    back,
    restart,
    events,
    status: () => (!closed && active ? active.client.call('status') : Promise.resolve(null)),
    activeGen: () => (closed ? null : (active?.gen ?? null)),
    close() {
      if (closed) return;
      closed = true;
      holding = false;
      holdQueue = [];
      heldCodes.clear();
      authorCanvas.removeEventListener('keydown', onKeyDown);
      authorCanvas.removeEventListener('keyup', onKeyUp);
      sse.removeEventListener('generation', onGeneration);
      sse.removeEventListener('diagnostic', onDiagnostic);
      sse.close();
      active?.client?.terminate();
      active?.canvas?.remove();
      active = null;
    },
  };
}
