// The JS target's motion capability (LLP 1071 §7): springs, holds, swipes
// and a pan's release velocity. A chunk fetched after the first painted
// frame by a plan that uses motion, as the wasm host's motion piece is:
// the engine is `motion.wasm` (host/web-js/motion, the one `exact_motion`
// Engine), the page's half is the web host's own `motion-glue.js`, unchanged,
// and this file is the runner's half between them: the kernel's motion seam
// (each registered node's targets and `transition` at every commit, rt.js
// `mo`), the holds `motion-glue.js` asks for, and the actions they end in.
import { inertAncestor } from './navigation.js';
import { motionController } from './motion-glue.js';
import { transformDrags } from './transform.js';
import { arrangeDrags } from './arrange.js';
import { dragTarget } from './drag-target.js';

export async function engine({ clock, wall, views, viewId, hooks, say, inflight }) {
  const bytes = globalThis.__files ? globalThis.__files('motion.wasm') : await fetch(new URL('motion.wasm', document.baseURI)).then(r => r.arrayBuffer());
  const made = await WebAssembly.instantiate(bytes, {}), w = (made.instance ?? made).exports;
  const enc = new TextEncoder();
  const put = text => { const b = enc.encode(text), p = w.m_in(b.length); new Uint8Array(w.memory.buffer, p, b.length).set(b); return b.length; };
  // The page's clock: the driver's under the agent, else the runtime's wall.
  const now = () => clock.agent ? clock.now : Math.max(clock.now, wall());
  const PROPS = ['translate', 'scale', 'rotate', 'opacity', 'height'];
  // The engine's lowered ops (Motion::lower's numbers) as the wasm host's
  // batch writes them: a spring's frames (`animate` with `at`, ms), or a cancel.
  const lower = () => {
    const n = w.m_lower(now() / 1000), f = new Float64Array(w.memory.buffer, w.m_out(), n), out = [];
    for (let i = 0; i < n;) {
      const [kind, id, p] = [f[i], f[i + 1], PROPS[f[i + 2]]];
      if (kind === 2) { out.push({ op: 'animate', id, property: p, delay: 0, duration: 0, values: [] }); i += 3; continue; }
      const k = f[i + 6], values = [];
      // Four numbers a frame: translate's lengths, then its percentages.
      for (let j = 0, at = i + 7; j < k; j++, at += 4) values.push(p === 'translate' ? (f[at + 2] || f[at + 3] ? [f[at], f[at + 1], f[at + 2], f[at + 3]] : [f[at], f[at + 1]]) : f[at]);
      out.push({ op: 'animate', id, property: p, at: f[i + 3] * 1000, delay: f[i + 4] * 1000, duration: f[i + 5] * 1000, values });
      i += 7 + 4 * k;
    }
    return out;
  };
  // Each registered node's last facts: its transition text and targets, and
  // the authored inline style while motion-glue holds it (`authored`).
  const nodes = new Map(), authored = new Map(), holds = new Map(), observedEls = new Map(), gpDetachers = new Map();
  const visObserver = typeof IntersectionObserver === 'function' && w.m_set_visible
    ? new IntersectionObserver(entries => {
        for (const e of entries) {
          const id = observedEls.get(e.target);
          if (id != null) w.m_set_visible(id, e.isIntersecting ? 1 : 0);
        }
      })
    : null;
  const watchVis = id => {
    if (!visObserver) return;
    const el = views.get(id);
    if (!el || observedEls.has(el)) return;
    observedEls.set(el, id);
    visObserver.observe(el);
  };
  const unwatchVis = id => {
    if (!visObserver) return;
    const el = views.get(id);
    if (el && observedEls.delete(el)) visObserver.unobserve(el);
    else for (const [k, v] of observedEls) if (v === id) { observedEls.delete(k); visObserver.unobserve(k); }
  };
  const held = view => [...holds.values()].includes(view);
  const ended = serial => { const view = holds.get(serial); holds.delete(serial); if (!held(view)) authored.delete(view); };
  // `[translate, scale, rotate, opacity, transition, velocity]` as the plan binds them:
  // translate is one or two lengths in px or percentages of the box (kernel
  // `space::translate`), rotate degrees; a value the row refuses is the
  // row's initial one.
  const num = (v, d) => { const n = typeof v === 'number' ? v : parseFloat(v); return Number.isFinite(n) ? n : d; };
  const observe = (id, [tr, scale, rotate, opacity, transition, velocity], cause) => {
    let n = nodes.get(id);
    if (!n) { nodes.set(id, n = {}); watchVis(id); }
    const parts = typeof tr === 'string' ? tr.trim().split(/\s+/) : [];
    const axis = p => p.endsWith('%') ? [0, num(p.slice(0, -1), 0)] : [num(p, 0), 0];
    const [[x, px], [y, py]] = [axis(parts[0] ?? '0'), axis(parts[1] ?? '0')];
    if (n.transition !== transition) { n.transition = transition; if (!w.m_transitions(id, put(transition ?? '')) && transition) say(`motion: transition ${JSON.stringify(transition)} refused`); }
    const speed = typeof velocity === 'string' ? velocity.trim().split(/\s+/).map(v => /^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(v) ? Math.fround(Number(v)) : NaN) : [];
    const supplied = speed.length === 2 && speed.every(Number.isFinite);
    const cleared = velocity == null || typeof velocity === 'string' && (!velocity.trim() || velocity.trim().toLowerCase() === 'unset');
    if (!cleared && !supplied && n.velocity !== velocity) say(`motion: -exact-translate-velocity ${JSON.stringify(velocity)} refused`);
    n.velocity = velocity;
    const ok = cause === 'environment' && w.m_observe_cause
      ? w.m_observe_cause(id, x, y, px, py, num(scale, 1), num(rotate, 0), num(opacity, 1), supplied ? 1 : 0, supplied ? speed[0] : 0, supplied ? speed[1] : 0, 1, now() / 1000)
      : w.m_observe(id, x, y, px, py, num(scale, 1), num(rotate, 0), num(opacity, 1), supplied ? 1 : 0, supplied ? speed[0] : 0, supplied ? speed[1] : 0, now() / 1000);
    if (!ok) say(`motion: targets for #${id} refused`);
  };
  const ops = list => ({ ops: list, timers: false });
  const applyBatch = batch => {
    for (const op of batch?.ops ?? []) {
      if (op.op === 'animate') api.animate(op);
      else if (op.op === 'retire-motion') api.retire(op.id, op.property, op.token, op.runtime);
      else if (op.op === 'reorder-state') A.controller.state(op);
    }
  };
  const serial = token => Number(token ?? 0);
  const replyEnd = (facts, mode) => {
    const r = w.m_end(serial(facts.token), facts.x ?? 0, facts.y ?? 0, mode, facts.now / 1000);
    if (r === 2) return { error: 'invalid release' };
    if (r !== 2) { ended(serial(facts.token)); T.ended(serial(facts.token)); }
    return { accepted: r === 1, batch: ops(lower()) };
  };
  // What `motion-glue.js` asks (`host/web/src/abi.rs` `motion`, answered here).
  const request = facts => {
    switch (facts.op) {
      case 'gesture': return { knee: w.m_gesture(0), resistance: w.m_gesture(1), edge: w.m_gesture(2), slop: w.m_gesture(3) };
      case 'begin': {
        const p = PROPS.indexOf(facts.property), el = views.get(facts.view);
        if (el && !authored.has(facts.view)) authored.set(facts.view, el.style.cssText);
        const s = w.m_begin(facts.view, p, facts.x, facts.y, facts.now / 1000);
        if (!s) { if (!held(facts.view)) authored.delete(facts.view); return { accepted: false }; }
        holds.set(s, facts.view);
        // Taking over cancels whatever played the property (Host::begin_hold).
        return { token: String(s), value: [w.m_scratch(0), w.m_scratch(1)], batch: ops([...lower(), { op: 'animate', id: facts.view, property: facts.property, delay: 0, duration: 0, values: [] }]) };
      }
      case 'move': return w.m_update(serial(facts.token), facts.x, facts.y, facts.now / 1000) ? { accepted: true, batch: ops(lower()) } : { accepted: false };
      case 'track': return { accepted: !!w.m_track(serial(facts.token), facts.x, facts.y, facts.now / 1000) };
      case 'live': return { accepted: w.m_held(serial(facts.token)) > 0 };
      case 'release': return replyEnd(facts, 0);
      case 'cancel': return replyEnd(facts, 1);
      case 'release-measured': return replyEnd(facts, 2);
      // A swipe past the knee: the held node's `swiperight`, or `swipeleft`
      // for an offset `x` to the left, while its hold still owns the
      // presentation (Host::dispatch_held).
      case 'action': {
        const node = w.m_held(serial(facts.token));
        if (!node || w.m_scratch(0) !== 0 || !(facts.now >= 0)) return { accepted: false };
        const swipe = facts.x > 0 ? views.get(node)?.$swipe : facts.x < 0 ? views.get(node)?.$swipeleft : null;
        if (!swipe) return { accepted: false };
        swipe();
        return { accepted: true, committed: true, batch: ops(lower()) };
      }
      // A height drag (host/web/src/height_drag.rs): the handle's binding
      // names the owner it holds; its action runs at the height shown and
      // the engine's velocity over the heights shown (LLP 1057.001 §3).
      case 'height-begin': {
        const b = handles.get(facts.view);
        if (!b || b.target == null || b.target !== owner) return { accepted: false };
        const el = views.get(b.target);
        if (el && !authored.has(b.target)) authored.set(b.target, el.style.cssText);
        const s = w.m_begin(b.target, 4, facts.x, 0, facts.now / 1000);
        if (!s) { if (!held(b.target)) authored.delete(b.target); return { accepted: false }; }
        holds.set(s, b.target);
        return { token: String(s), target: b.target, value: [w.m_scratch(0), w.m_scratch(1)], batch: ops([...lower(), { op: 'animate', id: b.target, property: 'height', delay: 0, duration: 0, values: [] }]) };
      }
      case 'height-action': {
        const b = handles.get(facts.view), s = serial(facts.token);
        if (!b || w.m_held(s) !== b.target || w.m_scratch(0) !== 4 || !b.el.$heightrelease) return { accepted: false };
        if (!w.m_update(s, facts.x, 0, facts.now / 1000)) return { accepted: false };
        w.m_measured(s, facts.now / 1000);
        b.el.$heightrelease(facts.x, w.m_scratch(0));
        return { accepted: true, batch: ops(lower()) };
      }
      case 'height-owner': case 'clear-height-owner': return { accepted: false };
      case 'transform-geometry': case 'transform-invalidate': case 'transform-begin': case 'transform-move': case 'transform-action': return T.request(facts);
      case 'reorder-begin': case 'reorder-preview': case 'reorder-terminal': case 'reorder-cancel': case 'reorder-rebase': case 'reorder-finish': return A.request(facts);
      case 'pan-sample': w.m_pan_sample(facts.view, facts.token ? 1 : 0, facts.x, facts.y, facts.now); return { accepted: true };
      case 'pan-velocity': w.m_pan_release(facts.view, facts.now); return { vx: w.m_scratch(0), vy: w.m_scratch(1) };
      default: return { error: `${facts.op} is not in the JS target's motion` };
    }
  };
  // Height drags: each handle and the owner its `heightDragFor` names, and
  // the one owner the engine follows (Host::reconcile_height_drags: the
  // first valid target, never stolen by a second).
  const handles = new Map(), heights = new Map(), gpHeightNodes = new Set();
  let owner = null;
  const eligible = el => el?.isConnected && !inertAncestor(el) && !el.closest('[disabled]') && el.getClientRects().length > 0;
  function reconcileHeights() {
    for (const b of handles.values()) {
      const target = dragTarget(b.el, 'heightdragfor');
      b.target = target ? viewId(target) : null;
    }
    const valid = t => heights.has(t) && typeof heights.get(t)[0] === 'number' && eligible(views.get(t)) && getComputedStyle(views.get(t)).boxSizing === 'border-box';
    const targets = [...handles.values()].filter(b => eligible(b.el)).map(b => b.target).filter(t => t != null && valid(t));
    const next = owner != null && targets.includes(owner) ? owner : targets[0] ?? null;
    if (next !== owner) {
      if (owner != null && w.m_unheight(owner)) api.retire(owner, 'height');
      owner = next;
      if (owner != null) observeHeight(owner, heights.get(owner));
    }
    for (const [id, b] of handles) {
      const target = b.target != null && b.target === owner && eligible(b.el) ? b.target : null;
      if (b.published !== target) { b.published = target; api.heightBinding({ id, target, handleKey: id, targetKey: target }); }
    }
  }
  function observeHeight(id, [h, transition] = []) {
    if ((id !== owner && !gpHeightNodes.has(id)) || typeof h !== 'number') return;
    let n = nodes.get(id);
    if (!n) nodes.set(id, n = {});
    if (n.transition !== transition) { n.transition = transition; w.m_transitions(id, put(transition ?? '')); }
    w.m_height(id, h, now() / 1000);
  }
  const api = motionController({ views, now, generation: () => 0, request, applyBatch, inert: inertAncestor });
  const T = transformDrags({ w, views, viewId, api, lower, ops, now, authored, holds, held, eligible, inflight, say });
  const A = arrangeDrags({ w, views, viewId, api, lower, ops, now, applyBatch, authored, holds, held, hooks, After: globalThis.exact.After });
  // A list's wrappers during a preview are motion nodes too (list.js).
  hooks.observe = observe;
  // A dynamic style row on a held node goes to the authored text the hold
  // restores, as the wasm host's `style` op does (motion-glue `style`).
  hooks.style = (e, prop, v) => {
    const id = viewId(e);
    if (!authored.has(id)) return false;
    const s = document.createElement('div').style;
    s.cssText = authored.get(id);
    s.removeProperty(prop); if (v != null) s.setProperty(prop, v);
    authored.set(id, s.cssText);
    api.style(id, s.cssText);
    return true;
  };
  globalThis.exact.settleAt = () => { const t = w.m_settle(); return t < 0 ? null : t * 1000; };
  globalThis.exact.synced = () => api.followTimelines();
  // The tree this piece arrives after is followed now, not at the next
  // commit: a scroll or view timeline's name is handed to the browser
  // (LLP 1057.003 D5), a drag timeline's consumer held where its source is.
  api.followTimelines();
  const putF64 = arr => {
    if (!w.m_in_f64) return 0;
    const p = w.m_in_f64(arr.length);
    if (!p && arr.length > 0) return 0;
    if (arr.length > 0) new Float64Array(w.memory.buffer, p, arr.length).set(arr);
    return arr.length;
  };
  const touchActionCss = mask => {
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
  };
  const GP_KINDS = ['began', 'changed', 'ended', 'cancelled'];
  const GP_HAPTICS = ['selection', 'impact-light', 'impact-medium', 'commit'];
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
      const hitChainOf = start => {
        const chain = [];
        for (let cur = start; cur; cur = cur.parentElement) {
          const cid = viewId(cur);
          if (cid != null) chain.push(cid);
        }
        return chain.length ? chain : [id];
      };
      const edgeDistances = e => {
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
              api.animate({ op: 'animate', id: ev.node, property: ev.property, delay: 0, duration: 0, values: [] });
            } else if (ev.kind === 'ended') {
              // Persist committed detent target inline BEFORE applyBatch(ops(lower())) so fill:'backwards' settles cleanly!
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
        if (status & 4) applyBatch(ops(lower()));
      };
      const scheduleDeadline = curS => {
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
      const onPointer = e => {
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
  return {
    api, request, now,
    observe,
    gestureProgram,
    setVisible(id, visible) { w.m_set_visible?.(id, visible ? 1 : 0); },
    setStill(still) { w.m_set_still?.(still ? 1 : 0); },
    // After each commit's tree: lower what it changed, then retire what no
    // longer qualifies (glue.js `applyBatch`'s tail).
    flush() { A.before(); reconcileHeights(); applyBatch(ops([...T.reconcile(), ...lower()])); api.commit(); api.followTimelines(); A.reconcile(); },
    reorderHandle(el) { A.handle(el); A.reconcile(); },
    transformDrag(el) { T.attach(el); T.reconcile(); },
    height(id, v) { heights.set(id, v); observeHeight(id, v); },
    heightDrag(el) {
      const id = viewId(el);
      handles.set(id, { el, target: null, published: undefined });
      api.attachHeightDrag(el, id, (t, g) => el.addEventListener(t, g));
      reconcileHeights();
    },
    gone(id) { unwatchVis(id); gpHeightNodes.delete(id); const ds = gpDetachers.get(id); if (ds) for (const d of [...ds]) d(); T.gone(id); A.gone(id); if (handles.delete(id) | heights.delete(id)) reconcileHeights(); nodes.delete(id); authored.delete(id); for (const [k, v] of holds) if (v === id) holds.delete(k); w.m_remove(id); api.destroy(id); },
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
        if (pid) {
          gestureProgram.attachProgram(el, pid);
          return;
        }
      }
      api.attachSwipe(el, id, (t, g) => el.addEventListener(t, g));
    },
    pan: { sample: (id, x, y, t, first) => w.m_pan_sample(id, first ? 1 : 0, x, y, t), velocity: (id, t) => (w.m_pan_release(id, t), [w.m_scratch(0), w.m_scratch(1)]) },
  };
}
