// Chunk 1: Opt-in Exact SDUI Web Host Core (LLP 1210.000 D5.2, target <= 4.5 KiB Br).
// Disjoint X3RS/X3WD binary frame decoder, CSSOM style writer, text-only DOM patcher
// preserving IME composition and focus, and gesture-gated <= 4 KiB WidgetEvent port.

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
    frame = { tag, skeletonId, version, cells, tables, calcs, series, nodes, styleIr };
  } else if (tag === 3) {
    const skeletonId = r.u64(), seq = r.u64(), pc = r.u16(), patches = [];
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

export function patchWidgetDom(root, skeleton, graph, onEvent, leaves) {
  const els = root._x3els || (root._x3els = []);
  const nodes = skeleton.nodes;
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    let el = els[i];
    if (!el) {
      el = document.createElement(TAGS[n.kind] || "div");
      if (n.kind === 7) el.type = "range";
      else if (n.kind === 8) el.type = "checkbox";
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

export function patchRemoteDom(root, skeleton, islands, onAction) {
  const pool = root._x3islands || (root._x3islands = new Map());
  const next = new Map();
  const els = [];
  const doc = root.ownerDocument || document;
  const frag = doc.createDocumentFragment();
  for (let i = 0; i < skeleton.nodes.length; i++) {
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
      for (const a of n.attrs) {
        if (a.at === 0 && a.expr?.t === 0 && (a.sink === 0 || a.sink === 1)) {
          el.textContent = String(a.expr.v.v ?? "");
        }
      }
      if (n.action?.kind === 2 && onAction) {
        el.addEventListener("click", () => onAction(n.action.name, n.action.digest));
      }
    }
    els[i] = el;
    const p = n.parent === 0xffff ? null : els[n.parent];
    const target = p ? (p.querySelector?.("[data-exact-island-slot]") || p) : frag;
    target.appendChild(el);
  }
  root._x3islands = next;
  root.replaceChildren(frag);
}
