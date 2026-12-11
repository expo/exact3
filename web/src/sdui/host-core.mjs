// Chunk 1: Opt-in Exact SDUI Web Host Core (LLP 1210.000 D5.2, LLP 1222.000/1222.002, <= 4.5 KiB Br).
// Disjoint X3RS/X3WD binary frame decoder, closed SPT1 Forma style presets, in-place SlotDelta
// patching preserving focus/IME/islands, and gesture-gated <= 4 KiB WidgetEvent port.

export const MAGIC_X3RS = 0x53523358;
export const MAGIC_X3WD = 0x44573358;
export const WIRE_VERSION = 1;
export const MAX_EVENT_BYTES = 4096;

const E = (m) => { throw Error(m); };
const TD = new TextDecoder("utf-8", { fatal: 1 });
const CSS_BAD = /[\\;{}<>]|[\x00-\x1f\x7f]|url\(|image-set\(|@import|expression\(|javascript:|data:|\/\*/i;
const SP = "display,flex-direction,gap,padding,margin,background-color,color,border-radius,border-width,font-size,font-weight,text-align,width,max-height,overflow".split(",");
const SURF = "|card,#fff|subtle,#f1f5f9|accent-soft,#eff6ff|danger-soft,#fef2f2|success-soft,#f0fdf4".split("|");
const TONE = ",#64748b,#2563eb,#15803d,#b45309,#dc2626,#fff".split(",");
const ALIGN = ",flex-start,center,flex-end,space-between".split(",");
const ISL = "[data-exact-island-slot]";
const rep = (n, fn) => { const a = []; for (let i = 0; i < n; i++) a.push(fn(i)); return a; };
const cap = (v, m) => (v > m ? E("BudgetExceeded") : v);
const lim = (v, m) => (v > m ? E("InvalidTag") : v);

export function decodeFrame(bf, mg) {
  const sb = mg === MAGIC_X3WD;
  cap(bf.byteLength, sb ? 1 << 17 : 1 << 20);
  const u = bf instanceof Uint8Array ? bf : new Uint8Array(bf);
  const dv = new DataView(u.buffer, u.byteOffset, u.length);
  let p = 0, cc = 0, kc = 0, tb = [], tcc = 0;
  const rd = (k) => (p += k) > u.length ? E("Truncated") : p - k;
  const b = () => u[rd(1)];
  const w = () => dv.getUint16(rd(2), 1);
  const l = () => dv.getUint32(rd(4), 1);
  const q = () => dv.getBigUint64(rd(8), 1);
  const fl = () => dv.getFloat64(rd(8), 1) + 0;
  const z = (k) => u.subarray(rd(k), p);
  const s = (m = 64) => TD.decode(z(cap(w(), m)));
  const y = (m) => z(cap(l(), m));
  const sc = () => { const k = b(); return { k, v: k === 0 ? fl() : k === 1 ? b() !== 0 : k === 2 ? s(1024) : E("InvalidTag") }; };
  const ex = (d, mk, ns) => {
    if (d > 16) E("DepthExceeded");
    const t = b(), sub = () => ex(d + 1, mk, ns);
    if (t === 0) return { t, v: sc() };
    if (t === 1) return { t, i: lim(w(), cc - 1) };
    if (t === 2) { const i = w(); if (i >= mk) E(i < kc ? "CyclicFormula" : "InvalidTag"); return { t, i }; }
    if (t === 3) return ns ? { t } : E("InvalidTag");
    if (t === 4) return { t, op: lim(b(), 1), a: sub() };
    if (t === 5) return { t, op: lim(b(), 11), a: sub(), b: sub() };
    if (t === 6) return { t, c: sub(), a: sub(), b: sub() };
    if (t === 7) { const fn = lim(b(), 11), k = b(); if (k !== +"122311121112"[fn]) E("InvalidTag"); return { t, fn, args: rep(k, sub) }; }
    if (t === 8) return { t, fmt: lim(b(), 9), a: sub() };
    if (t === 9) return { t, parts: rep(cap(b(), 32), () => { const k = b(); return k === 0 ? { lit: s(256) } : k === 1 ? { expr: sub() } : E("InvalidTag"); }) };
    if (t > 9 && t < 12) {
      const tbl = w(), col = w();
      if (!tb[tbl] || col >= tb[tbl].cols.length) E("InvalidTag");
      if (t === 10) return { t, tbl, col, row: sub() };
      const op = lim(b(), 11);
      if (ns) E("NestedTableScan");
      cap(++tcc, 8);
      return { t, tbl, col, op, rhs: sub() };
    }
    E("InvalidTag");
  };
  const e0 = () => (tcc = 0, ex(0, kc, 0));

  if (l() !== mg) E("ProfileMismatch");
  if (b() !== WIRE_VERSION) E("BadVersion");
  const tag = b();
  let f;
  if (tag === 1) f = { tag, id: s(), title: s(256), digest: q() };
  else if (tag === 2) {
    const sid = q(), ver = l(), cells = rep(cc = cap(w(), 32), () => ({ name: s(), init: sc() }));
    const tn = cap(w(), 4);
    let rt = 0;
    tb = rep(tn, () => {
      const name = s(), cn = cap(w(), 8), cols = rep(cn, () => s()), rc = w();
      cap(rt += rc, 256);
      return { name, cols, rows: rep(rc, () => rep(cn, sc)) };
    });
    const calcs = rep(kc = cap(w(), 64), (i) => ({ name: s(), expr: ex(0, i, 0) }));
    const sn = cap(w(), 4);
    const series = rep(sn, () => ({ name: s(), from: ex(0, kc, 0), to: ex(0, kc, 0), max: w(), x: ex(0, kc, 1), y: ex(0, kc, 1) }));
    const ds = [], md = sb ? 16 : 32;
    const nodes = rep(cap(w(), sb ? 1 << 9 : 1 << 12), (i) => {
      const parent = w(), kind = b(), templateId = l(), styleRule = w();
      if (kind > 17 ? (kind & 254) !== 128 : kind > 9 && kind < 14) E("UnsupportedNodeKind");
      if (sb && kind >= 128) E("ProfileMismatch");
      const d = parent === 0xffff ? 0 : parent >= i ? E("CyclicParent") : ds[parent] + 1;
      if (d > md) E("DepthExceeded");
      ds.push(d);
      const attrs = rep(cap(b(), 16), () => {
        const at = b();
        if (at === 0) { const sink = b(); if (sink > 5) E("NonTextStringSink"); return { at, sink, expr: e0() }; }
        if (at === 1) { const prop = b(), value = fl(); if (!Number.isFinite(value)) E("InvalidTag"); return { at, prop, value }; }
        if (at === 2 || at === 5) return { at, id: lim(w(), (at === 2 ? cc : tn) - 1) };
        if (at === 3) return { at, fmt: lim(b(), 9) };
        if (at === 4) return { at, mark: lim(b(), 5), series: lim(w(), sn - 1) };
        if (at === 6) return { at, expr: e0() };
        if (at === 7) { if (sb) E("ProfileMismatch"); return { at, cid: s(), slot: s(), fb: w() }; }
        if (at === 8) { s(); E("NonTextStringSink"); }
        if (at >= 9 && at <= 11) return { at, bytes: y(at < 11 ? 1 << 14 : 1 << 16) };
        E("InvalidTag");
      });
      const at = b();
      let action = null;
      if (at === 1) {
        const seen = new Set();
        const assignments = rep(cap(b(), 4), () => {
          const target = lim(w(), cc - 1);
          if (seen.has(target)) E("DuplicateAssignTarget");
          seen.add(target);
          return { target, expr: e0() };
        });
        let emit = null;
        if (b()) {
          const name = s(), ek = new Set();
          emit = { name, fields: rep(cap(b(), 16), () => { const fk = s(); if (ek.has(fk)) E("InvalidTag"); ek.add(fk); return [fk, e0()]; }) };
        }
        action = { kind: 1, assignments, emit };
      } else if (at === 2) { if (sb) E("ProfileMismatch"); action = { kind: 2, name: s(), digest: q() }; }
      else if (at) E("InvalidTag");
      return { parent, kind, templateId, styleRule, attrs, action };
    });
    const ir = y(sb ? 1 << 14 : 1 << 16), sl = ir.length, so = p - sl;
    let ps = [];
    if (sl) {
      if (sl >= 4 && dv.getUint32(so) === 0x53505431) {
        const c = cap(sl < 5 ? E("Truncated") : ir[4], 64);
        if (sl !== 5 + c * 4) E("InvalidTag");
        ps = rep(c, (i) => {
          const sw = dv.getUint32(so + 5 + i * 4, 1);
          if ((sw >>> 24) || [7, 6, 6, 5, 5, 4].some((m, j) => ((sw >>> (j * 4)) & 15) > m)) E("InvalidTag");
          return sw;
        });
        for (const n of nodes) lim(n.styleRule, c);
      } else if (sb) E("ProfileMismatch");
    }
    f = { tag, skeletonId: sid, version: ver, cells, tables: tb, calcs, series, nodes, styleIr: ir, stylePresets: ps };
  } else if (tag === 3) {
    f = { tag, skeletonId: q(), seq: q(), patches: rep(cap(w(), 64), () => [w(), sc()]) };
  } else if (tag === 7) f = { tag, skeletonId: q() };
  else E("InvalidTag");
  if (p !== u.length) E("TrailingBytes");
  return f;
}

export function setSafeStyle(el, pi, vl) {
  const nm = SP[pi];
  if (!nm || typeof vl !== "string" || vl.length > 256 || CSS_BAD.test(vl)) E("UnsafeCssValue");
  el.style.setProperty(nm, vl);
}

function mkEl(doc, n, ps) {
  const k = n.kind, w = ps[n.styleRule - 1] || 0, ct = k > 6 && k < 10, fl = k < 4 || k === 5 || ct;
  const el = doc.createElement(ct ? "label" : ({ 2: "section", 4: "p", 6: "button", 17: "article" })[k] || "div");
  el._k = k; el._d = fl ? "flex" : "";
  if (fl && k > 3) {
    const mk = (t) => el.appendChild(doc.createElement(t));
    el._l = mk("span");
    if (k === 5) el._v = mk("b");
    else { el._i = mk("input"); if (k < 9) el._i.type = k === 7 ? "range" : "checkbox"; }
  }
  if (!el.style) return el;
  const st = (i, v) => el.style.setProperty(SP[i] || i, v);
  if (fl) {
    st(0, "flex");
    st(1, k === 1 || k === 8 ? "row" : "column");
    if (k === 1) st("flex-wrap", "wrap");
    if (k > 3) st(2, k === 5 ? "2px" : "4px");
  }
  if (!w) return el;
  const [s, t, e, p, g, a] = rep(6, (i) => (w >>> (i * 4)) & 15);
  if (s) {
    st(5, s === 6 ? "transparent" : `var(--x3-${SURF[s === 7 ? 1 : s]})`);
    st(7, "10px");
    if (s === 1 || s > 5) st("border", "1px solid var(--x3-border,#cbd5e1)");
    if (s === 7) st("box-shadow", "0 4px 12px #0f172a14");
  }
  if (t) st(6, TONE[t]);
  if (e) {
    st(9, [20, 15, 12, 24, 13, 14][e - 1] + "px");
    st(10, "764756"[e - 1] + "00");
    if (e === 5) st("font-family", "monospace");
  }
  const sp = (i) => (i > 4 ? 24 : i * 4) + "px";
  if (p) st(3, sp(p));
  if (g) st(2, sp(g));
  if (a) st(a === 4 ? "justify-content" : "align-items", ALIGN[a]);
  return el;
}

function setTxt(el, sk, x) {
  const i = el._i, t = sk === 1 || i ? el._l || el : el._v || el;
  if (sk < 2 || (sk === 2 && !i)) { if (t.textContent !== x) t.textContent = x; }
  else if (sk === 2 && !i._cp && i.value !== x) i.value = x;
  else if (sk === 3) (i || el).placeholder = x;
  else if (sk === 4) (i || el).setAttribute("aria-label", x);
  else if (sk === 5) el.title = x;
}
const fmtS = (s) => s?.k ? String(s.v ?? "") : isFinite(s?.v) ? String(+s.v.toFixed(2) || 0) : "\u2014";

export function verifyServerAction(a, op) {
  if (!a || a.kind !== 2) E("InvalidTag");
  if (op?.envelopeDigest == null || !Array.isArray(op.allowedActions)
    || a.digest !== BigInt(op.envelopeDigest) || !op.allowedActions.includes(a.name)) E("ProfileMismatch");
}

export function patchWidgetDom(rt, sk, g, oe, lv) {
  const doc = rt.ownerDocument || document, els = rt._x3els || (rt._x3els = []);
  const ns = sk.nodes, ps = sk.stylePresets || [], vis = [];
  if (els.some((e, i) => e._k !== ns[i]?.kind)) { els.length = 0; rt.replaceChildren(); }
  for (let i = 0; i < ns.length; i++) {
    const n = ns[i], rp = n.parent === 0xffff;
    let el = els[i];
    if (!el) (els[n.parent] || rt).appendChild(el = els[i] = mkEl(doc, n, ps));
    let v = rp || vis[n.parent];
    if (v) for (const a of n.attrs) if (a.at === 6) v = g.evalBool(a.expr);
    vis[i] = v;
    el.hidden = !v;
    if (el.style) el.style.display = v ? el._d : "none";
    if (!v) continue;
    const inp = el._i || el;
    let cs = null, fmt = 0, bid = -1;
    for (const a of n.attrs) {
      if (a.at === 0) setTxt(el, a.sink, g.evalDisplay(a.expr));
      else if (a.at === 1 && n.kind === 7 && a.prop < 3) inp[["min", "max", "step"][a.prop]] = String(a.value);
      else if (a.at === 2) {
        bid = a.id;
        if (!inp._bd) {
          inp._bd = 1;
          for (const j of [0, 1]) inp.addEventListener("composition" + (j ? "end" : "start"), () => inp._cp = 1 - j);
          inp.addEventListener("input", () => {
            if (inp._cp) return;
            try { g.setCell(a.id, n.kind === 8 ? { k: 1, v: inp.checked } : n.kind === 7 ? { k: 0, v: +inp.value } : { k: 2, v: inp.value }); } catch {}
            patchWidgetDom(rt, sk, g, oe, lv);
          });
        }
      } else if (a.at === 3) fmt = a.fmt;
      else if (a.at === 4) cs = a;
    }
    if (bid >= 0 && !inp._cp) {
      const c = g.vals[bid];
      if (c) n.kind === 8 ? (inp.checked = !!c.v) : (inp.value !== String(c.v) && (inp.value = String(c.v)));
    }
    if (n.kind === 14 && cs && lv?.mountChart) {
      const pt = (g.seriesVals[cs.series] || []).map(([x, y]) => ({ x, y }));
      if (el._ch?.update) el._ch.update(pt);
      else el._ch = lv.mountChart(doc, el, { arenaId: (rt._x3arena || 1) + i, mark: cs.mark, points: pt, format: lv.formatNumber ? (x) => lv.formatNumber(x, fmt) : String });
    }
    if (n.action?.kind === 1 && !el._ac) {
      el._ac = 1;
      el.addEventListener("click", (ev) => {
        const em = n.action.emit;
        if (em && !ev.isTrusted) return;
        const pv = g.vals.slice();
        try {
          if (n.action.assignments.length) g.applyAssignments(n.action.assignments);
          if (em) {
            const pl = "{" + em.fields.map(([k, e]) => `${JSON.stringify(k)}:${JSON.stringify(g.evalRaw(e))}`).join(",") + "}";
            cap(new TextEncoder().encode(pl).length, MAX_EVENT_BYTES);
            oe?.(em.name, pl);
          }
        } catch {
          g.vals = pv;
          g.recompute();
          return;
        }
        patchWidgetDom(rt, sk, g, oe, lv);
      });
    }
  }
}

export function patchRemoteDom(rt, sk, is = {}, oa, op) {
  const pv = rt._x3state, sid = sk.skeletonId;
  if (pv?.hasSkeleton && pv.skeletonId === sid && sk.version < pv.version) E("InvalidTag");
  const pl = rt._x3islands || (rt._x3islands = new Map()), nx = new Map(), nm = new Map(), els = [];
  const doc = rt.ownerDocument || document, fg = doc.createDocumentFragment(), ps = sk.stylePresets || [], hf = new Set();
  const ir = (n) => n.kind === 128 && n.attrs.find((a) => a.at === 7);
  for (const n of sk.nodes) {
    const r = ir(n);
    if (r && r.fb !== 0xffff && Object.hasOwn(is, r.cid) && typeof is[r.cid] === "function") hf.add(r.fb);
  }
  for (let i = 0; i < sk.nodes.length; i++) {
    const n = sk.nodes[i];
    if (hf.has(i) || hf.has(n.parent)) {
      hf.add(i);
      nm.set(i, { kind: n.kind });
      continue;
    }
    const r = ir(n);
    let el = null;
    if (r && Object.hasOwn(is, r.cid) && typeof is[r.cid] === "function") {
      const k = `${r.cid}:${r.slot}`;
      if (!(el = pl.get(k))) {
        el = doc.createElement("div");
        el.setAttribute("data-exact-island-host", r.cid);
        is[r.cid](el, r.slot);
      }
      nx.set(k, el);
      el.querySelector(ISL)?.replaceChildren();
    }
    if (!el) {
      el = mkEl(doc, n, ps);
      for (const a of n.attrs) if (a.at === 0 && a.expr?.t === 0) setTxt(el, a.sink, fmtS(a.expr.v));
      if (n.action?.kind === 2 && oa) el.addEventListener("click", () => { verifyServerAction(n.action, op); oa(n.action.name, n.action.digest, el); });
    }
    els[i] = el;
    nm.set(i, { el, kind: n.kind });
    const p = els[n.parent];
    (p?.querySelector?.(ISL) || p || fg).appendChild(el);
  }
  rt._x3islands = nx;
  rt._x3state = { hasSkeleton: true, skeletonId: sid, version: sk.version, lastSeq: 0n, pushEpoch: pv?.pushEpoch ?? 0n, digest: op?.envelopeDigest ?? pv?.digest ?? null, nodes: nm };
  rt.replaceChildren(fg);
}

export function applyRemoteSlotDelta(rt, dl) {
  const st = rt._x3state;
  if (!st?.hasSkeleton || st.skeletonId !== dl.skeletonId) E("InvalidTag");
  cap(dl.patches.length, 64);
  if (dl.seq <= st.lastSeq) return false;
  const tg = dl.patches.map(([i, v]) => {
    const e = st.nodes.get(i);
    if (!e || ![4, 5, 6, 129].includes(e.kind)) E("InvalidTag");
    return e.el ? [e.el._v || e.el, fmtS(v)] : 0;
  });
  st.lastSeq = dl.seq;
  for (const r of tg) if (r && r[0].textContent !== r[1]) r[0].textContent = r[1];
  return true;
}
