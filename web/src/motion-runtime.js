// Opt-in Web motion & composable gesture runtime for `exact-static-web` (`LLP 1241` D4, `LLP 1215.001`–`1215.004`).
// Loaded dynamically only on documents that declare `gesture="..."`, gesture events, or reorder handles (`0 B` otherwise).

const PROPS = ['translate', 'scale', 'rotate', 'opacity', 'height'];
const GP_KINDS = ['began', 'changed', 'ended', 'cancelled'];
const GP_HAPTICS = ['selection', 'impact-light', 'impact-medium', 'commit'];

function touchActionCss(mask) {
  const m = mask & 0x3f;
  if (m === 0) return 'none';
  if (m === 0x3f) return 'auto';
  if (m === 0x1f) return 'manipulation';
  const parts = [];
  const lr = m & 0x03, ud = m & 0x0c;
  if (lr === 0x03) parts.push('pan-x');
  else if (lr === 0x01) parts.push('pan-left');
  else if (lr === 0x02) parts.push('pan-right');
  if (ud === 0x0c) parts.push('pan-y');
  else if (ud === 0x04) parts.push('pan-up');
  else if (ud === 0x08) parts.push('pan-down');
  if (m & 0x10) parts.push('pinch-zoom');
  return parts.length ? parts.join(' ') : 'none';
}

function defaultInertAncestor(el) {
  for (let cur = el; cur; cur = cur.parentElement) {
    if (cur.inert || cur.getAttribute?.('inert') != null) return true;
  }
  return false;
}

function defaultController(views) {
  const active = new Map();
  return {
    animate(op) {
      const el = views.get(op.id);
      if (!el || typeof el.animate !== 'function') return;
      const key = `${op.id}:${op.property}`;
      const prev = active.get(key);
      if (prev) {
        try { prev.cancel(); } catch {}
        active.delete(key);
      }
      if (!op.values?.length || !(op.duration > 0)) return;
      const frames = op.values.map((v) => {
        if (op.property === 'translate') {
          const [x, y] = Array.isArray(v) ? v : [v, 0];
          return { translate: `${x}px ${y}px` };
        }
        if (op.property === 'rotate') return { rotate: `${v}deg` };
        if (op.property === 'height') return { height: `${v}px` };
        return { [op.property]: String(v) };
      });
      const anim = el.animate(frames, { duration: op.duration, delay: op.delay || 0, fill: 'backwards' });
      active.set(key, anim);
    },
    retire(id, property) {
      const key = `${id}:${property}`;
      const prev = active.get(key);
      if (prev) {
        try { prev.cancel(); } catch {}
        active.delete(key);
      }
    },
    destroy(id) {
      for (const [k, a] of active) {
        if (k.startsWith(`${id}:`)) {
          try { a.cancel(); } catch {}
          active.delete(k);
        }
      }
    },
  };
}

async function fetchMotionWasm(wasmUrl) {
  const url = new URL(wasmUrl, typeof document === 'object' ? document.baseURI : 'http://localhost/');
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const res = await fetch(url);
      if (res.ok) return await res.arrayBuffer();
      if (res.status < 500 || attempt === 2) throw Error(`motion: wasm fetch HTTP ${res.status}`);
    } catch (err) {
      if (attempt === 2 || /^motion: wasm fetch HTTP 4/.test(err?.message)) throw err;
    }
    await new Promise((r) => setTimeout(r, 10 * (attempt + 1)));
  }
}

/** Instantiate the `exact-web-motion` WASM runtime (`motion.wasm`) over a session's view registry. */
export async function engine({
  clock = { agent: false, now: 0 },
  wall = () => (typeof performance === 'object' ? performance.now() : Date.now()),
  views = new Map(),
  viewId = () => null,
  hooks = {},
  say = () => {},
  controller = null,
  inertAncestor = defaultInertAncestor,
  wasmUrl = 'motion.wasm',
} = {}) {
  const bytes = globalThis.__files ? globalThis.__files('motion.wasm') : await fetchMotionWasm(wasmUrl);
  const made = await WebAssembly.instantiate(bytes, {});
  const w = (made.instance ?? made).exports;
  const enc = new TextEncoder();
  const put = (text) => {
    const b = enc.encode(text);
    const p = w.m_in(b.length);
    if (!p && b.length > 0) throw Error('motion: failed to allocate input buffer');
    if (b.length > 0) new Uint8Array(w.memory.buffer, p, b.length).set(b);
    return b.length;
  };
  const putF64 = (arr) => {
    if (!w.m_in_f64) return 0;
    const p = w.m_in_f64(arr.length);
    if (!p && arr.length > 0) return 0;
    if (arr.length > 0) new Float64Array(w.memory.buffer, p, arr.length).set(arr);
    return arr.length;
  };
  const now = () => (clock.agent ? clock.now : Math.max(clock.now, wall()));
  const api = controller ?? defaultController(views);
  const nodes = new Map(), authored = new Map(), heights = new Map(), observedEls = new Map(), gpDetachers = new Map(), gpHeightNodes = new Set();

  const visObserver = typeof IntersectionObserver === 'function' && w.m_set_visible
    ? new IntersectionObserver((entries) => {
        for (const e of entries) {
          const id = observedEls.get(e.target);
          if (id != null) w.m_set_visible(id, e.isIntersecting ? 1 : 0);
        }
      })
    : null;
  const watchVis = (id) => {
    if (!visObserver) return;
    const el = views.get(id);
    if (!el || observedEls.has(el)) return;
    observedEls.set(el, id);
    visObserver.observe(el);
  };
  const unwatchVis = (id) => {
    if (!visObserver) return;
    const el = views.get(id);
    if (el && observedEls.delete(el)) visObserver.unobserve(el);
    else for (const [k, v] of observedEls) if (v === id) { observedEls.delete(k); visObserver.unobserve(k); }
  };

  const lower = () => {
    const n = w.m_lower(now() / 1000), f = new Float64Array(w.memory.buffer, w.m_out(), n), out = [];
    for (let i = 0; i < n;) {
      const [kind, id, p] = [f[i], f[i + 1], PROPS[f[i + 2]]];
      if (kind === 2) { out.push({ op: 'animate', id, property: p, delay: 0, duration: 0, values: [] }); i += 3; continue; }
      const k = f[i + 6], values = [];
      for (let j = 0, at = i + 7; j < k; j++, at += 4) {
        values.push(p === 'translate' ? (f[at + 2] || f[at + 3] ? [f[at], f[at + 1], f[at + 2], f[at + 3]] : [f[at], f[at + 1]]) : f[at]);
      }
      out.push({ op: 'animate', id, property: p, at: f[i + 3] * 1000, delay: f[i + 4] * 1000, duration: f[i + 5] * 1000, values });
      i += 7 + 4 * k;
    }
    return out;
  };

  const applyBatch = (list) => {
    for (const op of list ?? []) {
      if (op.op === 'animate') api.animate?.(op);
      else if (op.op === 'retire-motion') api.retire?.(op.id, op.property, op.token, op.runtime);
    }
  };

  const num = (v, d) => {
    const n = typeof v === 'number' ? v : parseFloat(v);
    return Number.isFinite(n) ? n : d;
  };

  const observe = (id, [tr, scale, rotate, opacity, transition, velocity], cause) => {
    let n = nodes.get(id);
    if (!n) { nodes.set(id, n = {}); watchVis(id); }
    const parts = typeof tr === 'string' ? tr.trim().split(/\s+/) : [];
    const axis = (p) => (p?.endsWith('%') ? [0, num(p.slice(0, -1), 0)] : [num(p, 0), 0]);
    const [[x, px], [y, py]] = [axis(parts[0] ?? '0'), axis(parts[1] ?? '0')];
    if (n.transition !== transition) {
      n.transition = transition;
      if (!w.m_transitions(id, put(transition ?? '')) && transition) say(`motion: transition ${JSON.stringify(transition)} refused`);
    }
    const speed = typeof velocity === 'string' ? velocity.trim().split(/\s+/).map((v) => (/^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(v) ? Math.fround(Number(v)) : NaN)) : [];
    const supplied = speed.length === 2 && speed.every(Number.isFinite);
    n.velocity = velocity;
    const ok = cause === 'environment' && w.m_observe_cause
      ? w.m_observe_cause(id, x, y, px, py, num(scale, 1), num(rotate, 0), num(opacity, 1), supplied ? 1 : 0, supplied ? speed[0] : 0, supplied ? speed[1] : 0, 1, now() / 1000)
      : w.m_observe(id, x, y, px, py, num(scale, 1), num(rotate, 0), num(opacity, 1), supplied ? 1 : 0, supplied ? speed[0] : 0, supplied ? speed[1] : 0, now() / 1000);
    if (!ok) say(`motion: targets for #${id} refused`);
  };

  const observeHeight = (id, [h, transition] = []) => {
    if (!gpHeightNodes.has(id) || typeof h !== 'number') return;
    let n = nodes.get(id);
    if (!n) nodes.set(id, n = {});
    if (n.transition !== transition) { n.transition = transition; w.m_transitions(id, put(transition ?? '')); }
    w.m_height(id, h, now() / 1000);
  };

  const readGpEvents = () => {
    const n = w.m_gp_events?.() ?? 0;
    if (!n || !w.m_gp_events_out) return [];
    const f = new Float64Array(w.memory.buffer, w.m_gp_events_out(), n), out = [];
    for (let i = 0; i < n;) {
      const tag = f[i];
      if (tag === 1 && i + 10 <= n) {
        out.push({
          type: 'lifecycle',
          programId: f[i + 1],
          node: f[i + 2],
          property: PROPS[f[i + 3]] ?? 'translate',
          kind: GP_KINDS[f[i + 4]] ?? 'cancelled',
          committedTarget: f[i + 5] ? [f[i + 6], f[i + 7]] : null,
          velocity: [f[i + 8], f[i + 9]],
        });
        i += 10;
      } else if (tag === 2 && i + 6 <= n) {
        out.push({
          type: 'present',
          programId: f[i + 1],
          node: f[i + 2],
          property: PROPS[f[i + 3]] ?? 'translate',
          value: [f[i + 4], f[i + 5]],
        });
        i += 6;
      } else if (tag === 3 && i + 3 <= n) {
        out.push({ type: 'haptic', node: f[i + 1], kind: GP_HAPTICS[f[i + 2]] ?? 'selection' });
        i += 3;
      } else if (tag === 4 && i + 9 <= n) {
        out.push({
          type: 'commit',
          node: f[i + 1],
          wireKind: f[i + 2],
          values: [f[i + 3], f[i + 4], f[i + 5], f[i + 6], f[i + 7], f[i + 8]],
        });
        i += 9;
      } else {
        break;
      }
    }
    return out;
  };

  const applyLiveProp = (el, prop, val) => {
    if (!el?.style) return;
    if (prop === 'translate') el.style.translate = `${val[0]}px ${val[1]}px`;
    else if (prop === 'scale') el.style.scale = `${val[0]}`;
    else if (prop === 'rotate') el.style.rotate = `${val[0]}deg`;
    else if (prop === 'opacity') el.style.opacity = `${val[0]}`;
    else if (prop === 'height') el.style.height = `${val[0]}px`;
  };

  const gestureProgram = {
    registerDsl(node, dsl) {
      return w.m_gp_register_dsl?.(node, put(dsl ?? '')) ?? 0;
    },
    registerSwipe(node, direction = 0, knee = 64, resistance = 0.2, committedTarget = null) {
      return w.m_gp_register_swipe?.(node, direction, knee, resistance, committedTarget != null ? 1 : 0, committedTarget ?? 0) ?? 0;
    },
    registerDetents(node, property = 'translate', detents = [], resistance = 0.2) {
      const propIdx = typeof property === 'number' ? property : PROPS.indexOf(property);
      if (propIdx < 0 || !detents.length || !w.m_gp_register_detents) return 0;
      const n = putF64(detents);
      return n ? w.m_gp_register_detents(node, propIdx, n, resistance) : 0;
    },
    registerPhotoTransform(node, cx = 0, cy = 0, minScale = 1, maxScale = 4) {
      return w.m_gp_register_photo_transform?.(node, cx, cy, minScale, maxScale) ?? 0;
    },
    remove(programId) {
      const status = w.m_gp_remove?.(programId) ?? 0;
      return { status, events: status & 2 ? readGpEvents() : [] };
    },
    touchAction(node) {
      return touchActionCss(w.m_gp_touch_action?.(node) ?? 0x3f);
    },
    pointer(pointerId, phase, x, y, timeS, hitChain = [], edgeLeading = Infinity, edgeTrailing = Infinity) {
      if (!w.m_gp_pointer) return { status: 0, events: [] };
      const hitLen = phase === 0 ? putF64(hitChain) : 0;
      const status = w.m_gp_pointer(pointerId, phase, x, y, timeS, edgeLeading, edgeTrailing, hitLen);
      return { status, events: status & 2 ? readGpEvents() : [] };
    },
    advance(timeS) {
      const status = w.m_gp_advance?.(timeS) ?? 0;
      return { status, events: status & 2 ? readGpEvents() : [] };
    },
    nextDeadline() {
      const d = w.m_gp_next_deadline?.() ?? -1;
      return d < 0 ? null : d;
    },
    cancelNode(node) {
      const status = w.m_gp_cancel_node?.(node) ?? 0;
      return { status, events: status & 2 ? readGpEvents() : [] };
    },
    attachProgram(el, programId, { onEvent, onPresent, onHaptic, onCommit, ancestorScrollAxes, cancelNodeOnDetach } = {}) {
      const id = viewId(el);
      if (id == null) return () => {};
      const prevTouchAction = el.style?.touchAction ?? '';
      if (el.style) el.style.touchAction = gestureProgram.touchAction(id);
      const PHASE = { pointerdown: 0, pointermove: 1, pointerup: 2, pointercancel: 3, lostpointercapture: 4 };
      const hitChainOf = (start) => {
        const chain = [];
        for (let cur = start; cur; cur = cur.parentElement) {
          const cid = viewId(cur);
          if (cid != null) chain.push(cid);
        }
        return chain.length ? chain : [id];
      };
      const edgeDistances = (e) => {
        const rtl = (typeof getComputedStyle === 'function' ? getComputedStyle(el)?.direction : el.dir) === 'rtl';
        const vw = typeof globalThis.innerWidth === 'number' && globalThis.innerWidth > 0 ? globalThis.innerWidth : 0;
        const left = Number.isFinite(e.clientX) ? Math.max(0, e.clientX) : Infinity;
        const right = vw > 0 && Number.isFinite(e.clientX) ? Math.max(0, vw - e.clientX) : Infinity;
        return rtl ? [right, left] : [left, right];
      };
      let deadlineTimer = null;
      const dispatchBatch = ({ status, events }) => {
        for (const ev of events) {
          const targetEl = views.get(ev.node) ?? (ev.node === id ? el : null);
          if (ev.type === 'lifecycle') {
            if (ev.kind === 'began') {
              if (targetEl?.style && !authored.has(ev.node)) authored.set(ev.node, targetEl.style.cssText ?? '');
              api.animate?.({ op: 'animate', id: ev.node, property: ev.property, delay: 0, duration: 0, values: [] });
            } else if (ev.kind === 'ended') {
              if (ev.committedTarget && targetEl) applyLiveProp(targetEl, ev.property, ev.committedTarget);
              authored.delete(ev.node);
            } else if (ev.kind === 'cancelled') {
              authored.delete(ev.node);
            }
            onEvent?.(ev, { ancestorScrollAxes });
          } else if (ev.type === 'present') {
            if (targetEl) applyLiveProp(targetEl, ev.property, ev.value);
            onPresent?.(ev);
          } else if (ev.type === 'haptic') {
            onHaptic?.(ev);
          } else if (ev.type === 'commit') {
            const ok = targetEl?.isConnected && !inertAncestor(targetEl) && !targetEl.closest?.('[disabled]');
            if (ok) {
              const v = ev.values;
              if (ev.wireKind === 9) targetEl.$swipe?.();
              else if (ev.wireKind === 10) targetEl.$swipeleft?.();
              else if (ev.wireKind === 11 && Number.isFinite(v[0]) && Number.isFinite(v[1])) targetEl.$detentrelease?.(v[0], v[1]);
              else if (ev.wireKind === 12 && Number.isFinite(v[0]) && Number.isFinite(v[1])) targetEl.$heightrelease?.(v[0], v[1]);
              else if (ev.wireKind === 13 && v.every(Number.isFinite) && v[2] > 0) targetEl.$trelease?.(v[0], v[1], v[2], v[3], v[4], v[5]);
              else if (ev.wireKind === 14) targetEl.$dblclick?.();
              else if (ev.wireKind === 15) targetEl.$longpress?.();
              else if (ev.wireKind === 16 && Number.isFinite(v[0]) && Number.isFinite(v[1])) targetEl.$panrelease?.(v[0], v[1]);
              onCommit?.(ev);
            }
          }
        }
        if (status & 4) applyBatch(lower());
      };
      const scheduleDeadline = (curS) => {
        if (deadlineTimer != null) { clearTimeout(deadlineTimer); deadlineTimer = null; }
        const d = gestureProgram.nextDeadline();
        if (d == null || typeof setTimeout !== 'function') return;
        const delayMs = Math.max(1, Math.ceil((d - curS) * 1000));
        deadlineTimer = setTimeout(() => {
          deadlineTimer = null;
          if (detached) return;
          dispatchBatch(gestureProgram.advance(d));
          scheduleDeadline(d);
        }, delayMs);
      };
      const onPointer = (e) => {
        if (e.type === 'lostpointercapture' && e.target && e.target !== el) return;
        const phase = PHASE[e.type];
        if (phase == null) return;
        if (phase === 0) { try { el.setPointerCapture?.(e.pointerId); } catch {} }
        const timeS = (typeof e.timeStamp === 'number' && Number.isFinite(e.timeStamp) && e.timeStamp >= 0 ? e.timeStamp : now()) / 1000;
        const [lead, trail] = phase === 0 ? edgeDistances(e) : [Infinity, Infinity];
        const chain = phase === 0 ? hitChainOf(el) : [];
        dispatchBatch(gestureProgram.pointer(e.pointerId ?? 1, phase, e.clientX ?? 0, e.clientY ?? 0, timeS, chain, lead, trail));
        scheduleDeadline(timeS);
      };
      const types = Object.keys(PHASE);
      for (const t of types) el.addEventListener?.(t, onPointer);
      let detached = false;
      const detach = () => {
        if (detached) return;
        detached = true;
        if (deadlineTimer != null) { clearTimeout(deadlineTimer); deadlineTimer = null; }
        for (const t of types) el.removeEventListener?.(t, onPointer);
        if (el.style) el.style.touchAction = prevTouchAction;
        if (cancelNodeOnDetach) gestureProgram.cancelNode(id);
        else if (programId) gestureProgram.remove(programId);
        const set = gpDetachers.get(id);
        if (set) { set.delete(detach); if (!set.size) gpDetachers.delete(id); }
      };
      let set = gpDetachers.get(id);
      if (!set) gpDetachers.set(id, set = new Set());
      set.add(detach);
      return detach;
    },
  };

  hooks.observe = observe;

  return {
    api,
    now,
    observe,
    gestureProgram,
    setVisible(id, visible) { w.m_set_visible?.(id, visible ? 1 : 0); },
    setStill(still) { w.m_set_still?.(still ? 1 : 0); },
    flush() { applyBatch(lower()); },
    height(id, v) { heights.set(id, v); observeHeight(id, v); },
    gone(id) {
      unwatchVis(id);
      gpHeightNodes.delete(id);
      const ds = gpDetachers.get(id);
      if (ds) for (const d of [...ds]) d();
      heights.delete(id);
      nodes.delete(id);
      authored.delete(id);
      w.m_remove?.(id);
      api.destroy?.(id);
    },
    gesture(el, dsl, opts) {
      if (!w.m_gp_register_dsl) return null;
      if (el.$gestureDsl === dsl && el.$gestureDetach) return el.$gestureDetach;
      if (el.$gestureDetach) { el.$gestureDetach(); el.$gestureDetach = null; el.$gestureDsl = null; }
      if (!dsl) return null;
      const id = viewId(el);
      if (id == null) return null;
      const pid = gestureProgram.registerDsl(id, dsl);
      if (!pid) return null;
      const bindsHeight = /\b(?:height-drag|detents\s*\(\s*height\b)/.test(dsl);
      if (bindsHeight) {
        gpHeightNodes.add(id);
        if (heights.has(id)) observeHeight(id, heights.get(id));
      }
      const rawDetach = gestureProgram.attachProgram(el, pid, { ...opts, cancelNodeOnDetach: true });
      const detach = () => {
        if (el.$gestureDetach === detach) { el.$gestureDetach = null; el.$gestureDsl = null; }
        if (bindsHeight) gpHeightNodes.delete(id);
        rawDetach();
      };
      el.$gestureDsl = dsl;
      el.$gestureDetach = detach;
      return detach;
    },
    swipe(el) {
      if (el.$swiping) return;
      el.$swiping = true;
      const id = viewId(el);
      if (w.m_gp_register_swipe && id != null) {
        const dir = el.$swipe && el.$swipeleft ? 2 : el.$swipeleft ? 1 : 0;
        const pid = gestureProgram.registerSwipe(id, dir, w.m_gesture(0) || 64, w.m_gesture(1) || 0.2, null);
        if (pid) gestureProgram.attachProgram(el, pid);
      }
    },
    close() {
      for (const id of [...gpDetachers.keys()]) {
        for (const d of [...(gpDetachers.get(id) ?? [])]) d();
      }
      gpDetachers.clear();
      for (const [el] of [...observedEls]) visObserver?.unobserve(el);
      observedEls.clear();
    },
  };
}

/** Attach a document's `data-exact-gesture` nodes and `data-reorderfor` handles under `root`. */
export async function mountMotion(root, options = {}) {
  const views = new Map();
  const ids = new WeakMap();
  let nextId = 1;
  const idOf = (el) => {
    if (!el) return null;
    let id = ids.get(el);
    if (!id) { id = nextId++; ids.set(el, id); views.set(id, el); }
    return id;
  };
  const mo = await engine({ views, viewId: idOf, ...options });
  const sync = () => {
    if (!root?.querySelectorAll) return;
    for (const el of root.querySelectorAll('[data-exact-gesture]')) {
      const dsl = el.getAttribute('data-exact-gesture');
      if (dsl) {
        const id = idOf(el);
        const h = parseFloat(el.style?.height);
        if (Number.isFinite(h)) mo.height(id, [h, el.style?.transition || null]);
        mo.observe(id, [el.style?.translate || '0px 0px', parseFloat(el.style?.scale) || 1, parseFloat(el.style?.rotate) || 0, parseFloat(el.style?.opacity) || 1, el.style?.transition || null, null]);
        mo.gesture(el, dsl);
      }
    }
    mo.flush();
  };
  sync();
  return { engine: mo, sync, close: () => mo.close() };
}
