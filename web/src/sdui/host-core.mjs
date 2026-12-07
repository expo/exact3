// Chunk 1: Opt-in Exact SDUI Web Host Core (LLP 1210.000 D5.2, LLP 1219.000/1219.001, <= 4.5 KiB Br).
// Disjoint X3RS/X3WD binary frame decoder, closed SPT1 Forma style presets, in-place SlotDelta
// patching preserving focus/IME/islands, and gesture-gated <= 4 KiB WidgetEvent port.

export const MAGIC_X3RS = 0x53523358; // "X3RS" LE
export const MAGIC_X3WD = 0x44573358; // "X3WD" LE
export const WIRE_VERSION = 1;
export const MAX_EVENT_BYTES = 4096;

const CSS_BAD = /[\\;{}<>]|[\x00-\x1f\x7f]|url\(|image-set\(|@import|expression\(|javascript:|data:|\/\*/i;
const STYLE_PROPS = [
  "display", "flex-direction", "gap", "padding", "margin",
  "background-color", "color", "border-radius", "border-width",
  "font-size", "font-weight", "text-align", "width", "max-height", "overflow",
];
const TAGS = [
  "div", "div", "section", "div", "p", "div", "button", "input",
  "input", "input", "select", "div", "table", "div", "div", "div", "div", "article",
];
const SURF_BG = [
  "", "var(--x3-card,#fff)", "var(--x3-subtle,#f1f5f9)", "var(--x3-accent-soft,#eff6ff)",
  "var(--x3-danger-soft,#fef2f2)", "var(--x3-success-soft,#f0fdf4)", "transparent", "var(--x3-card,#fff)",
];
const TONE_FG = ["", "#64748b", "#2563eb", "#15803d", "#b45309", "#dc2626", "#ffffff"];
const SPACE_PX = ["", "4px", "8px", "12px", "16px", "24px"];
const ALIGN_CSS = ["", "flex-start", "center", "flex-end", "space-between"];
const EMPH = [
  null, ["20px", "700"], ["15px", "600"], ["12px", "400"],
  ["24px", "700"], ["13px", "500", "ui-monospace,monospace"], ["14px", "600"],
];

class BinReader {
  constructor(buf, maxBytes) {
    if (buf.byteLength > maxBytes) throw new Error("BudgetExceeded");
    this.u8 = buf instanceof Uint8Array ? buf : new Uint8Array(buf);
    this.dv = new DataView(this.u8.buffer, this.u8.byteOffset, this.u8.byteLength);
    this.at = 0;
    this.td = new TextDecoder("utf-8", { fatal: true });
  }
  need(n) {
    if (this.at + n > this.u8.byteLength) throw new Error("Truncated");
  }
  u8r() { this.need(1); return this.u8[this.at++]; }
  u16() { this.need(2); const v = this.dv.getUint16(this.at, true); this.at += 2; return v; }
  u32() { this.need(4); const v = this.dv.getUint32(this.at, true); this.at += 4; return v; }
  u64() { this.need(8); const v = this.dv.getBigUint64(this.at, true); this.at += 8; return v; }
  f64() { this.need(8); const v = this.dv.getFloat64(this.at, true); this.at += 8; return v === 0 ? 0 : v; }
  str(max) {
    const n = this.u16();
    if (n > max) throw new Error("BudgetExceeded");
    this.need(n);
    const s = this.td.decode(this.u8.subarray(this.at, this.at + n));
    this.at += n;
    return s;
  }
  bytes(max) {
    const n = this.u32();
    if (n > max) throw new Error("BudgetExceeded");
    this.need(n);
    const out = this.u8.subarray(this.at, this.at + n);
    this.at += n;
    return out;
  }
  scalar() {
    const t = this.u8r();
    if (t === 0) return { k: 0, v: this.f64() };
    if (t === 1) return { k: 1, v: this.u8r() !== 0 };
    if (t === 2) return { k: 2, v: this.str(1024) };
    throw new Error("InvalidTag");
  }
  expr(d = 0) {
    if (d > 16) throw new Error("DepthExceeded");
    const t = this.u8r();
    if (t === 0) return { t, v: this.scalar() };
    if (t === 1 || t === 2) return { t, i: this.u16() };
    if (t === 3) return { t };
    if (t === 4) return { t, op: this.u8r(), a: this.expr(d + 1) };
    if (t === 5) return { t, op: this.u8r(), a: this.expr(d + 1), b: this.expr(d + 1) };
    if (t === 6) return { t, c: this.expr(d + 1), a: this.expr(d + 1), b: this.expr(d + 1) };
    if (t === 7) {
      const fn = this.u8r(), n = this.u8r();
      if (n > 3) throw new Error("InvalidTag");
      const args = [];
      for (let i = 0; i < n; i++) args.push(this.expr(d + 1));
      return { t, fn, args };
    }
    if (t === 8) return { t, fmt: this.u8r(), a: this.expr(d + 1) };
    if (t === 9) {
      const n = this.u8r(), parts = [];
      if (n > 32) throw new Error("BudgetExceeded");
      for (let i = 0; i < n; i++) {
        const pk = this.u8r();
        parts.push(pk === 0 ? { lit: this.str(256) } : { expr: this.expr(d + 1) });
      }
      return { t, parts };
    }
    if (t === 10) return { t, tbl: this.u16(), col: this.u16(), row: this.expr(d + 1) };
    if (t === 11) return { t, tbl: this.u16(), col: this.u16(), op: this.u8r(), rhs: this.expr(d + 1) };
    throw new Error("InvalidTag");
  }
  node(sandboxed) {
    const parent = this.u16(), kind = this.u8r(), templateId = this.u32(), styleRule = this.u16();
    if (sandboxed && kind >= 128) throw new Error("ProfileMismatch");
    const ac = this.u8r(), attrs = [];
    if (ac > 16) throw new Error("BudgetExceeded");
    for (let i = 0; i < ac; i++) {
      const at = this.u8r();
      if (at === 0) {
        const sink = this.u8r();
        if (sink > 5) throw new Error("NonTextStringSink");
        attrs.push({ at, sink, expr: this.expr() });
      } else if (at === 1) {
        const prop = this.u8r(), value = this.f64();
        if (!Number.isFinite(value)) throw new Error("InvalidTag");
        attrs.push({ at, prop, value });
      } else if (at === 2 || at === 5) attrs.push({ at, id: this.u16() });
      else if (at === 3) attrs.push({ at, fmt: this.u8r() });
      else if (at === 4) attrs.push({ at, mark: this.u8r(), series: this.u16() });
      else if (at === 6) attrs.push({ at, expr: this.expr() });
      else if (at === 7) {
        if (sandboxed) throw new Error("ProfileMismatch");
        attrs.push({ at, cid: this.str(64), slot: this.str(64), fb: this.u16() });
      } else if (at === 8) { this.str(64); throw new Error("NonTextStringSink"); }
      else if (at === 9 || at === 10 || at === 11) attrs.push({ at, bytes: this.bytes(65536) });
      else throw new Error("InvalidTag");
    }
    const actTag = this.u8r();
    let action = null;
    if (actTag === 1) {
      const n = this.u8r(), assignments = [];
      if (n > 4) throw new Error("BudgetExceeded");
      const seen = new Set();
      for (let i = 0; i < n; i++) {
        const target = this.u16();
        if (seen.has(target)) throw new Error("DuplicateAssignTarget");
        seen.add(target);
        assignments.push({ target, expr: this.expr() });
      }
      let emit = null;
      if (this.u8r() !== 0) {
        const name = this.str(64), fc = this.u8r(), fields = [];
        for (let i = 0; i < fc; i++) fields.push([this.str(64), this.expr()]);
        emit = { name, fields };
      }
      action = { kind: 1, assignments, emit };
    } else if (actTag === 2) {
      if (sandboxed) throw new Error("ProfileMismatch");
      action = { kind: 2, name: this.str(64), digest: this.u64() };
    }
    return { parent, kind, templateId, styleRule, attrs, action };
  }
}

function decodeSpt1(bytes, sandboxed) {
  if (!bytes.byteLength) return [];
  if (bytes.byteLength >= 4 && bytes[0] === 83 && bytes[1] === 80 && bytes[2] === 84 && bytes[3] === 49) {
    if (bytes.byteLength < 5) throw new Error("Truncated");
    const cnt = bytes[4];
    if (cnt > 64) throw new Error("BudgetExceeded");
    if (bytes.byteLength !== 5 + cnt * 4) throw new Error("InvalidTag");
    const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const out = [];
    for (let i = 0; i < cnt; i++) {
      const w = dv.getUint32(5 + i * 4, true);
      if ((w >>> 24) || (w & 15) > 7 || ((w >>> 4) & 15) > 6 || ((w >>> 8) & 15) > 6
        || ((w >>> 12) & 15) > 5 || ((w >>> 16) & 15) > 5 || ((w >>> 20) & 15) > 4) {
        throw new Error("InvalidTag");
      }
      out.push(w);
    }
    return out;
  }
  if (sandboxed) throw new Error("ProfileMismatch");
  return null;
}

export function decodeFrame(buf, expectedMagic) {
  const sandboxed = expectedMagic === MAGIC_X3WD;
  const r = new BinReader(buf, sandboxed ? 131072 : 1048576);
  if (r.u32() !== expectedMagic) throw new Error("ProfileMismatch");
  if (r.u8r() !== WIRE_VERSION) throw new Error("BadVersion");
  const tag = r.u8r();
  let frame;
  if (tag === 1) frame = { tag, id: r.str(64), title: r.str(256), digest: r.u64() };
  else if (tag === 2) {
    const skeletonId = r.u64(), version = r.u32();
    const cc = r.u16(), cells = [];
    if (cc > 32) throw new Error("BudgetExceeded");
    for (let i = 0; i < cc; i++) cells.push({ name: r.str(64), init: r.scalar() });
    const tc = r.u16(), tables = [];
    if (tc > 4) throw new Error("BudgetExceeded");
    let rowsTotal = 0;
    for (let i = 0; i < tc; i++) {
      const name = r.str(64), colc = r.u16(), cols = [];
      for (let c = 0; c < colc; c++) cols.push(r.str(64));
      const rc = r.u16(), rows = [];
      rowsTotal += rc;
      if (rowsTotal > 256) throw new Error("BudgetExceeded");
      for (let k = 0; k < rc; k++) {
        const row = [];
        for (let c = 0; c < colc; c++) row.push(r.scalar());
        rows.push(row);
      }
      tables.push({ name, cols, rows });
    }
    const kc = r.u16(), calcs = [];
    if (kc > 64) throw new Error("BudgetExceeded");
    for (let i = 0; i < kc; i++) calcs.push({ name: r.str(64), expr: r.expr() });
    const sc = r.u16(), series = [];
    if (sc > 4) throw new Error("BudgetExceeded");
    for (let i = 0; i < sc; i++) {
      series.push({
        name: r.str(64), from: r.expr(), to: r.expr(),
        max: r.u16(), x: r.expr(), y: r.expr(),
      });
    }
    const nc = r.u16(), nodes = [], depths = [];
    if (nc > (sandboxed ? 512 : 4096)) throw new Error("BudgetExceeded");
    const maxD = sandboxed ? 16 : 32;
    for (let i = 0; i < nc; i++) {
      const n = r.node(sandboxed);
      const d = n.parent === 0xffff ? 0 : (n.parent >= i ? -1 : depths[n.parent] + 1);
      if (d < 0) throw new Error("CyclicParent");
      if (d > maxD) throw new Error("DepthExceeded");
      depths.push(d);
      nodes.push(n);
    }
    const styleIr = r.bytes(sandboxed ? 16384 : 65536);
    const stylePresets = decodeSpt1(styleIr, sandboxed);
    if (stylePresets !== null) {
      for (const n of nodes) {
        if (n.styleRule > stylePresets.length) throw new Error("InvalidTag");
      }
    }
    frame = { tag, skeletonId, version, cells, tables, calcs, series, nodes, styleIr, stylePresets: stylePresets || [] };
  } else if (tag === 3) {
    const skeletonId = r.u64(), seq = r.u64(), pc = r.u16(), patches = [];
    if (pc > 64) throw new Error("BudgetExceeded");
    for (let i = 0; i < pc; i++) patches.push([r.u16(), r.scalar()]);
    frame = { tag, skeletonId, seq, patches };
  } else if (tag === 7) frame = { tag, skeletonId: r.u64() };
  else throw new Error("InvalidTag");
  if (r.at !== r.u8.byteLength) throw new Error("TrailingBytes");
  return frame;
}

export function setSafeStyle(el, propId, value) {
  const name = STYLE_PROPS[propId];
  if (!name || typeof value !== "string" || value.length > 256 || CSS_BAD.test(value)) {
    throw new Error("UnsafeCssValue");
  }
  el.style.setProperty(name, value);
}

function applySpt1(el, w, kind) {
  if (!w || !el?.style) return;
  const s = w & 15, t = (w >>> 4) & 15, e = (w >>> 8) & 15;
  const p = (w >>> 12) & 15, g = (w >>> 16) & 15, a = (w >>> 20) & 15;
  if (s) {
    el.style.setProperty("background-color", SURF_BG[s]);
    el.style.setProperty("border-radius", "10px");
    if (s === 1 || s === 6 || s === 7) el.style.setProperty("border", "1px solid var(--x3-border,#cbd5e1)");
    if (s === 7) el.style.setProperty("box-shadow", "0 4px 12px rgba(15,23,42,.08)");
  }
  if (t) el.style.setProperty("color", TONE_FG[t]);
  if (e && EMPH[e]) {
    el.style.setProperty("font-size", EMPH[e][0]);
    el.style.setProperty("font-weight", EMPH[e][1]);
    if (EMPH[e][2]) el.style.setProperty("font-family", EMPH[e][2]);
  }
  if (p) el.style.setProperty("padding", SPACE_PX[p]);
  if (g || a || kind <= 2) {
    if (kind <= 2) {
      el.style.setProperty("display", "flex");
      el.style.setProperty("flex-direction", kind === 1 ? "row" : "column");
      if (kind === 1) el.style.setProperty("flex-wrap", "wrap");
    }
    if (g) el.style.setProperty("gap", SPACE_PX[g]);
    if (a) el.style.setProperty(a === 4 ? "justify-content" : "align-items", ALIGN_CSS[a]);
  }
}

export function verifyServerAction(action, opts) {
  if (!action || action.kind !== 2) throw new Error("InvalidTag");
  if (opts?.envelopeDigest != null && action.digest !== BigInt(opts.envelopeDigest)) {
    throw new Error("ProfileMismatch");
  }
  if (opts?.allowedActions && !opts.allowedActions.includes(action.name)) {
    throw new Error("ProfileMismatch");
  }
}

export function patchWidgetDom(root, skeleton, graph, onEvent, leaves) {
  const els = root._x3els || (root._x3els = []);
  const nodes = skeleton.nodes;
  const presets = skeleton.stylePresets || [];
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    let el = els[i];
    if (!el) {
      el = document.createElement(TAGS[n.kind] || "div");
      if (n.kind === 7) el.type = "range";
      else if (n.kind === 8) el.type = "checkbox";
      if (n.styleRule) applySpt1(el, presets[n.styleRule - 1] || 0, n.kind);
      els[i] = el;
      const parent = n.parent === 0xffff ? root : els[n.parent] || root;
      parent.appendChild(el);
    }
    let visible = true;
    for (const a of n.attrs) {
      if (a.at === 6) visible = graph.evalBool(a.expr);
    }
    el.hidden = !visible;
    if (!visible) continue;
    let chartSpec = null, fmtHint = 0, boundId = -1;
    for (const a of n.attrs) {
      if (a.at === 0) {
        const text = graph.evalDisplay(a.expr);
        if (a.sink === 0 || a.sink === 1) { if (el.textContent !== text) el.textContent = text; }
        else if (a.sink === 2 && !el._composing) {
          if (el.tagName === "INPUT") { if (el.value !== text) el.value = text; }
          else if (el.textContent !== text) el.textContent = text;
        } else if (a.sink === 3) el.placeholder = text;
        else if (a.sink === 4) el.setAttribute("aria-label", text);
        else if (a.sink === 5) el.title = text;
      } else if (a.at === 1 && n.kind === 7) {
        if (a.prop === 0) el.min = String(a.value);
        else if (a.prop === 1) el.max = String(a.value);
        else if (a.prop === 2) el.step = String(a.value);
      } else if (a.at === 2) {
        boundId = a.id;
        if (!el._bound) {
          el._bound = true;
          el.addEventListener("compositionstart", () => { el._composing = true; });
          el.addEventListener("compositionend", () => { el._composing = false; });
          el.addEventListener("input", () => {
            if (el._composing) return;
            const val = n.kind === 8 ? { k: 1, v: el.checked }
              : n.kind === 7 ? { k: 0, v: Number(el.value) } : { k: 2, v: el.value };
            graph.setCell(a.id, val);
            patchWidgetDom(root, skeleton, graph, onEvent, leaves);
          });
        }
      } else if (a.at === 3) fmtHint = a.fmt;
      else if (a.at === 4) chartSpec = a;
    }
    if (boundId >= 0 && !el._composing) {
      const cur = graph.vals[boundId];
      if (cur) {
        if (n.kind === 8) el.checked = !!cur.v;
        else if (n.kind === 7 && el.value !== String(cur.v)) el.value = String(cur.v);
      }
    }
    if (n.kind === 14 && chartSpec && leaves?.mountChart) {
      const rawPts = graph.seriesVals[chartSpec.series] || [];
      const points = rawPts.map(([x, y]) => ({ x, y }));
      el.replaceChildren();
      el._chart = leaves.mountChart(document, el, {
        arenaId: (root._x3arena || 1) + i,
        mark: chartSpec.mark,
        points,
        format: (v) => (leaves.formatNumber ? leaves.formatNumber(v, fmtHint) : String(v)),
      });
    }
    if (n.action && n.action.kind === 1 && !el._act) {
      el._act = true;
      el.addEventListener("click", (ev) => {
        if (n.action.assignments.length) graph.applyAssignments(n.action.assignments);
        if (n.action.emit && ev.isTrusted && onEvent) {
          const payload = {};
          for (const [k, expr] of n.action.emit.fields) payload[k] = graph.evalRaw(expr);
          const json = JSON.stringify(payload);
          if (json.length <= MAX_EVENT_BYTES) onEvent(n.action.emit.name, json);
        }
        patchWidgetDom(root, skeleton, graph, onEvent, leaves);
      });
    }
  }
}

export function patchRemoteDom(root, skeleton, islands, onAction, opts) {
  const prev = root._x3state;
  if (prev?.hasSkeleton && prev.skeletonId === skeleton.skeletonId && skeleton.version < prev.version) {
    throw new Error("InvalidTag");
  }
  const pool = root._x3islands || (root._x3islands = new Map());
  const next = new Map();
  const nodeMap = new Map();
  const els = [];
  const doc = root.ownerDocument || document;
  const frag = doc.createDocumentFragment();
  const presets = skeleton.stylePresets || [];
  const hiddenFb = new Set();
  for (const n of skeleton.nodes) {
    if (n.kind === 128) {
      const ref = n.attrs.find((a) => a.at === 7);
      if (ref && ref.fb !== 0xffff && islands?.[ref.cid]) hiddenFb.add(ref.fb);
    }
  }
  for (let i = 0; i < skeleton.nodes.length; i++) {
    if (hiddenFb.has(i)) continue;
    const n = skeleton.nodes[i];
    let el = null;
    if (n.kind === 128) {
      const ref = n.attrs.find((a) => a.at === 7);
      if (ref && islands?.[ref.cid]) {
        const key = `${ref.cid}:${ref.slot}`;
        el = pool.get(key);
        if (!el) {
          el = doc.createElement("div");
          el.setAttribute("data-exact-island-host", ref.cid);
          islands[ref.cid](el, ref.slot);
        }
        next.set(key, el);
        const slotHost = el.querySelector("[data-exact-island-slot]");
        if (slotHost) slotHost.replaceChildren();
      }
    }
    if (!el) {
      el = doc.createElement(TAGS[n.kind] || "div");
      if (n.styleRule) applySpt1(el, presets[n.styleRule - 1] || 0, n.kind);
      for (const a of n.attrs) {
        if (a.at === 0 && a.expr?.t === 0 && (a.sink === 0 || a.sink === 1)) {
          el.textContent = String(a.expr.v.v ?? "");
        }
      }
      if (n.action?.kind === 2 && onAction) {
        el.addEventListener("click", () => {
          verifyServerAction(n.action, opts);
          onAction(n.action.name, n.action.digest, el);
        });
      }
    }
    els[i] = el;
    nodeMap.set(i, { el, kind: n.kind });
    const p = n.parent === 0xffff ? null : els[n.parent];
    const target = p ? (p.querySelector?.("[data-exact-island-slot]") || p) : frag;
    target.appendChild(el);
  }
  root._x3islands = next;
  root._x3state = {
    hasSkeleton: true,
    skeletonId: skeleton.skeletonId,
    version: skeleton.version,
    lastSeq: prev?.skeletonId === skeleton.skeletonId ? prev.lastSeq : 0n,
    digest: opts?.envelopeDigest ?? prev?.digest ?? null,
    nodes: nodeMap,
  };
  root.replaceChildren(frag);
}

export function applyRemoteSlotDelta(root, delta) {
  const st = root._x3state;
  if (!st?.hasSkeleton || st.skeletonId !== delta.skeletonId) throw new Error("InvalidTag");
  if (delta.patches.length > 64) throw new Error("BudgetExceeded");
  if (delta.seq <= st.lastSeq) return false;
  for (const [idx] of delta.patches) {
    const entry = st.nodes.get(idx);
    if (!entry || (entry.kind !== 4 && entry.kind !== 5 && entry.kind !== 6 && entry.kind !== 129)) {
      throw new Error("InvalidTag");
    }
  }
  st.lastSeq = delta.seq;
  for (const [idx, val] of delta.patches) {
    const entry = st.nodes.get(idx);
    const txt = String(val?.v ?? "");
    if (entry.el.textContent !== txt) entry.el.textContent = txt;
  }
  return true;
}
