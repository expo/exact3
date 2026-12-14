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
  wasmUrl = new URL('motion.wasm', import.meta.url),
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
    /*photo{*/registerPhotoDrag(node) { return w.m_gp_register_photo_drag(node); },
    cancelPointer(id) { w.m_gp_cancel_pointer(id); },/*}else{*//*}photo*/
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
    attachProgram(el, programId, { onEvent, onPresent, onHaptic, onCommit, ancestorScrollAxes, cancelNodeOnDetach, handleBinding } = {}) {
      const id = handleBinding?.node ?? viewId(el);
      if (id == null) return () => {};
      const prevTouchAction = el.style?.touchAction ?? '';
      if (!handleBinding && el.style) el.style.touchAction = gestureProgram.touchAction(id);
      const PHASE = { pointerdown: 0, pointermove: 1, pointerup: 2, pointercancel: 3, lostpointercapture: 4 };
      const hitChainOf = (start) => {
        const chain = [];
        for (let cur = start; cur; cur = cur.parentElement) {
          const cid = cur === el ? id : viewId(cur);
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
              else if (ev.wireKind === 13 && v.every(Number.isFinite) && v[2] > 0) {
                const receiver = ev.node === id && handleBinding ? handleBinding.receiver() : targetEl;
                receiver?.$trelease?.(...v);
              }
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
        const point = handleBinding ? handleBinding.sample(e, phase) : e;
        if (!point) return;
        if (phase === 0) { try { el.setPointerCapture?.(e.pointerId); } catch {} }
        const timeS = (typeof e.timeStamp === 'number' && Number.isFinite(e.timeStamp) && e.timeStamp >= 0 ? e.timeStamp : now()) / 1000;
        const [lead, trail] = phase === 0 ? edgeDistances(e) : [Infinity, Infinity];
        const chain = phase === 0 ? hitChainOf(el) : [];
        dispatchBatch(gestureProgram.pointer(e.pointerId ?? 1, phase, point.clientX ?? 0, point.clientY ?? 0, timeS, chain, lead, trail));
        handleBinding?.afterSample(e, phase);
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
        if (!handleBinding && el.style) el.style.touchAction = prevTouchAction;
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

/*photo{*/
// The photo's border box and the clip's padding box are both measured before transforms.
function observePhotoGeometry(handle, target, clip, changed) {
  let last, port, image;
  function send() {
    if (!port || !image || !handle.isConnected || !handle.$tgeometry) return;
    const size = [...port, ...image];
    if (last?.every((n, i) => n === size[i])) return;
    if (last) changed();
    last = size;
    handle.$tgeometry(...size);
  }
  if (typeof ResizeObserver !== 'function') {
    port = [clip.clientWidth, clip.clientHeight];
    image = [target.offsetWidth, target.offsetHeight];
    let live = true;
    queueMicrotask(() => { if (live) send(); });
    return () => { live = false; };
  }
  function measure(entries) {
    for (const entry of entries) {
      const style = getComputedStyle(entry.target);
      if (entry.target === clip) {
        port = [entry.contentRect.width + parseFloat(style.paddingLeft) + parseFloat(style.paddingRight),
          entry.contentRect.height + parseFloat(style.paddingTop) + parseFloat(style.paddingBottom)];
      } else {
        const box = entry.borderBoxSize[0];
        image = style.writingMode.startsWith('horizontal') ? [box.inlineSize, box.blockSize] : [box.blockSize, box.inlineSize];
      }
    }
    send();
  }
  // The clip's padding box can change through its content or its outer border.
  const borders = new ResizeObserver(measure), content = new ResizeObserver(measure);
  borders.observe(target, {box: 'border-box'});
  borders.observe(clip, {box: 'border-box'});
  content.observe(clip);
  return () => { borders.disconnect(); content.disconnect(); };
}

function bindPhotoHandle(motion, node, handle, target, clip, owners, isCurrent) {
  const gestures = motion.gestureProgram;
  const pointers = new Set(), saved = new Map(), painted = new Map();
  let detach, center;
  function restore() {
    for (const [prop, value] of painted) {
      if (target.style.getPropertyValue(prop) !== value) continue;
      const [authored, priority] = saved.get(prop);
      target.style.setProperty(prop, authored, priority);
    }
    painted.clear();
  }
  function stop() {
    if (!detach) return;
    for (const id of pointers) {
      gestures.cancelPointer(id);
      if (handle.hasPointerCapture(id)) handle.releasePointerCapture(id);
    }
    pointers.clear();
    restore();
    saved.clear();
    owners.delete(target);
    detach();
    detach = null;
  }
  const disconnect = observePhotoGeometry(handle, target, clip, stop);
  function current() {
    return isCurrent() && handle.isConnected && target.parentElement === clip && !handle.closest('[inert],[disabled],[hidden]');
  }
  function takes(event) {
    return event.button === 0 && event.target.closest('[data-transformdragfor]') === handle &&
      !event.target.closest('button,a,input,textarea,select,[contenteditable],[role="button"],[data-exact-gesture]');
  }
  function sample(event, phase) {
    if (!current() || [...painted].some(([key, value]) => target.style.getPropertyValue(key) !== value)) { stop(); return; }
    if (phase === 0) {
      if (pointers.size >= 2 || !takes(event)) return;
      pointers.add(event.pointerId);
    } else if (!pointers.has(event.pointerId)) return;
    return {clientX: event.clientX - center[0], clientY: event.clientY - center[1]};
  }
  function start(event) {
    if (detach || owners.has(target) || !event.isPrimary || !current() || !takes(event)) return;
    const program = gestures.registerPhotoDrag(node);
    if (!program) throw Error('photo gesture registration refused');
    const style = getComputedStyle(target), rect = target.getBoundingClientRect();
    const scale = parseFloat(style.scale) || 1;
    const shift = style.translate.split(/\s+/);
    const offset = (value, length) => (parseFloat(value) || 0) * (value?.endsWith('%') ? length / scale / 100 : 1);
    center = [rect.left + rect.width / 2 - offset(shift[0], rect.width), rect.top + rect.height / 2 - offset(shift[1], rect.height)];
    for (const prop of ['translate', 'scale']) saved.set(prop, [target.style.getPropertyValue(prop), target.style.getPropertyPriority(prop)]);
    motion.observe(node, [style.translate, style.scale, 0, 1, null, null]);
    motion.flush();
    owners.set(target, handle);
    detach = gestures.attachProgram(handle, program, {
      handleBinding: {
        node, sample,
        receiver() { restore(); return current() ? handle : null; },
        afterSample(e, phase) {
          if (phase >= 2) pointers.delete(e.pointerId);
          if (phase >= 3 || !pointers.size) stop();
        },
      },
      onPresent(e) {
        if (e.node === node && saved.has(e.property)) painted.set(e.property, target.style.getPropertyValue(e.property));
      },
    });
  }
  handle.addEventListener('pointerdown', start, true);
  return () => { disconnect(); handle.removeEventListener('pointerdown', start, true); stop(); };
}
/*}else{*//*}photo*/

/** Keep gesture programs attached to their mounted DOM elements. */
export async function mountMotion(root, options = {}) {
  const selector = '[data-exact-gesture]' /*photo{*/ + ',[data-transformdragfor]' /*}else{*//*}photo*/;
  const views = new Map(), records = new Map();
  const mo = await engine({views, viewId: el => records.get(el)?.id, ...options});
  /*photo{*/const owners = new WeakMap();/*}else{*//*}photo*/
  let nextId = 1, closed = false;
  function retire(el) {
    const record = records.get(el);
    if (!record) return;
    /*photo{*/record.disconnect?.();/*}else{*//*}photo*/
    el.$gestureDetach?.();
    mo.gone(record.id);
    records.delete(el);
    views.delete(record.id);
  }
  function register(el, target, dsl, key) {
    const record = {id:nextId++, dsl, key};
    records.set(el, record);
    views.set(record.id, target);
    return record;
  }
  /*photo{*/function updatePhoto(el, name, key, previous) {
    let target = el.parentElement;
    while (target && target !== root && target.id !== name) target = target.parentElement;
    const clip = target && target !== root && target.parentElement;
    const targetKey = clip && target.getAttribute('data-k'), clipKey = clip && clip.getAttribute('data-k');
    if (previous && previous.target === target && previous.clip === clip && previous.key === key &&
        previous.targetKey === targetKey && previous.clipKey === clipKey) return;
    if (previous) retire(el);
    if (!clip) return;
    const record = register(el, target, null, key);
    Object.assign(record, {target, clip, targetKey, clipKey});
    record.disconnect = bindPhotoHandle(mo, record.id, el, target, clip, owners, () =>
      records.get(el) === record && el.getAttribute('data-k') === key && el.getAttribute('data-transformdragfor') === target.id &&
      target.contains(el) && target.getAttribute('data-k') === targetKey && clip.getAttribute('data-k') === clipKey);
  }/*}else{*//*}photo*/
  function update(el) {
    const dsl = el.getAttribute('data-exact-gesture'), key = el.getAttribute('data-k');
    let record = records.get(el);
    /*photo{*/const name = el.getAttribute('data-transformdragfor');
    if (name) { updatePhoto(el, name, key, record); return; }
    /*}else{*//*}photo*/
    if (record && (dsl !== record.dsl || key !== record.key /*photo{*/ || record.target /*}else{*//*}photo*/)) {
      retire(el);
      record = undefined;
    }
    if (!dsl) return;
    if (!record) record = register(el, el, dsl, key);
    const h = parseFloat(el.style?.height);
    if (Number.isFinite(h)) mo.height(record.id, [h, el.style?.transition || null]);
    mo.observe(record.id, [el.style?.translate || '0px 0px', parseFloat(el.style?.scale) || 1, parseFloat(el.style?.rotate) || 0, parseFloat(el.style?.opacity) || 1, el.style?.transition || null, null]);
    mo.gesture(el, dsl);
  }
  function sync() {
    if (closed || !root?.querySelectorAll) return;
    const current = new Set(root.querySelectorAll(selector));
    for (const el of records.keys()) if (!current.has(el)) retire(el);
    for (const el of current) update(el);
    mo.flush();
  }
  function collect(node, query, into) {
    if (node.nodeType !== 1) return;
    if (query === '*' || node.matches(query)) into.add(node);
    for (const el of node.querySelectorAll(query)) into.add(el);
  }
  function changed(mutations) {
    if (closed) return;
    const removed = new Set(), touched = new Set();
    for (const mutation of mutations) {
      if (mutation.type === 'attributes') {
        if (records.has(mutation.target) || mutation.target.matches(selector)) touched.add(mutation.target);
        /*photo{*/if (mutation.attributeName === 'id' || mutation.attributeName === 'data-k') {
          for (const el of mutation.target.querySelectorAll('[data-transformdragfor]')) touched.add(el);
        }/*}else{*//*}photo*/
      } else {
        for (const node of mutation.removedNodes) collect(node, '*', removed);
        for (const node of mutation.addedNodes) collect(node, selector, touched);
      }
    }
    for (const el of removed) if (records.has(el) && !root.contains(el)) retire(el);
    for (const el of touched) if (root.contains(el)) update(el);
    if (touched.size) mo.flush();
  }
  const observer = typeof MutationObserver === 'function' && root?.nodeType ? new MutationObserver(changed) : null;
  observer?.observe(root, {subtree:true, childList:true, attributes:true, attributeFilter:['data-exact-gesture','data-k' /*photo{*/, 'data-transformdragfor', 'id' /*}else{*//*}photo*/]});
  sync();
  return {engine:mo, sync, close() {
    if (closed) return;
    closed = true;
    observer?.disconnect();
    for (const el of records.keys()) retire(el);
    mo.close();
  }};
}
