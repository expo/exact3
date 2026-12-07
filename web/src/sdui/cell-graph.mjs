// Chunk 2: Reactive WidgetCellGraph (LLP 1210.000 D3, D5.2, <= 1.8 KiB Br).
const M = Math, { floor: fl, abs, min, max } = M, { isFinite: F, isNaN: N } = Number;
const EM = "\u2014", BE = "BudgetExceeded";
const fail = (m) => { throw Error(m); };
const cn = (v) => (v === 0 ? 0 : v);
const nm = (s) => (s.k ? (s.k === 1 ? +s.v : NaN) : cn(s.v));
const bl = (s) => (s.k === 1 ? s.v : s.k ? !!s.v.length : F(s.v) && !!s.v);
const eq = (a, b) => a.k === b.k && (a.k ? a.v === b.v : (N(a.v) && N(b.v)) || cn(a.v) === cn(b.v));
const V = (k, v) => ({ k, v: k ? v : F(v) ? cn(v) : NaN });

const fx = (v, d = 0, grp = 0, pre = "") => {
  const sc = 10 ** d, s = min(fl(abs(v) * sc + 0.5 + 1e-12), 1e30);
  const w = fl(s / sc), f = M.round(s - w * sc);
  const sg = v < 0 && (w || f) ? "-" : "";
  const ip = grp ? String(w).replace(/\B(?=(\d{3})+(?!\d))/g, ",") : w;
  return d ? `${sg}${pre}${ip}.${String(f).padStart(d, "0")}` : `${sg}${pre}${ip}`;
};

export function formatNumber(raw, fmt) {
  const v = cn(raw);
  if (!F(v)) return EM;
  if (!fmt) {
    if (abs(v) < 1e15 && abs(v - M.trunc(v)) < 1e-12) return fx(v);
    let s = fx(v, 2);
    while (s.endsWith("0")) s = s.slice(0, -1);
    return s.endsWith(".") ? s.slice(0, -1) : s;
  }
  if (fmt < 4) return fx(v, fmt - 1);
  if (fmt < 6) return fx(v, fmt === 4 ? 2 : 0, 1, "$");
  if (fmt < 9) return fx(v * 100, fmt - 6) + "%";
  const a = abs(v);
  for (const [l, u] of [[1e9, "B"], [1e6, "M"], [1e3, "K"]]) if (a >= l) return fx(v / l, 1) + u;
  return fx(v);
}

const disp = (s) => (s.k ? String(s.v) : formatNumber(s.v, 0));
const MATH = [
  abs, min, max, (a, b, c) => (b > c ? NaN : min(max(a, b), c)),
  fl, M.ceil, (a) => (F(a) ? fl(a + 0.5) : NaN), M.pow,
  (a) => (a >= 0 ? M.sqrt(a) : NaN), (a) => (a > 0 ? M.log(a) : NaN), M.exp,
  (a, b) => (b && F(a) && F(b) ? a % b : NaN),
];
const bin = (op, a, b) => {
  if (op === 4 || op === 5) return V(1, (op === 4) === eq(a, b));
  if (op > 9) return V(1, op === 10 ? bl(a) && bl(b) : bl(a) || bl(b));
  const x = nm(a), y = nm(b);
  return op < 4
    ? V(0, [x + y, x - y, x * y, y && F(y) ? x / y : NaN][op])
    : V(1, [x < y, x <= y, x > y, x >= y][op - 6]);
};

export class WidgetCellGraph {
  constructor(sk) {
    this.vals = sk.cells.map((c) => c.init);
    this.sk = sk;
    this.calcVals = [];
    this.seriesVals = [];
    this.recompute();
  }
  _ev(e, cs, lv) {
    if (--this._o < 0) fail("OpLimitExceeded");
    const ev = (x) => this._ev(x, cs, lv), t = e.t;
    if (t < 4) return [e.v, this.vals[e.i], cs[e.i], V(0, lv)][t];
    if (t === 4) { const a = ev(e.a); return e.op ? V(1, !bl(a)) : V(0, -nm(a)); }
    if (t === 5) {
      const a = ev(e.a);
      return (e.op === 10 && !bl(a)) || (e.op === 11 && bl(a)) ? V(1, e.op === 11) : bin(e.op, a, ev(e.b));
    }
    if (t === 6) return ev(bl(ev(e.c)) ? e.a : e.b);
    if (t === 7) { const xs = e.args.map((a) => nm(ev(a))); return V(0, xs.some(N) ? NaN : MATH[e.fn](...xs)); }
    if (t === 8) return V(2, formatNumber(nm(ev(e.a)), e.fmt));
    if (t === 9) {
      let o = "";
      for (const p of e.parts) if ((o += p.lit ?? disp(ev(p.expr))).length > 256) fail(BE);
      return V(2, o);
    }
    const tbl = this.sk.tables[e.tbl];
    if (t === 10) {
      const r = nm(ev(e.row));
      return tbl.rows.length ? tbl.rows[N(r) || r < 0 ? 0 : min(fl(r), tbl.rows.length - 1)][e.col] : V(2, EM);
    }
    const rhs = ev(e.rhs);
    let cnt = 0;
    for (const row of tbl.rows) if (--this._o < 0 ? fail("OpLimitExceeded") : bl(bin(e.op, row[e.col], rhs))) cnt++;
    return V(0, cnt);
  }
  recompute(keep) {
    if (!keep) this._o = 4096;
    const nc = [], ns = [], ev = (x, l = 0) => this._ev(x, nc, l);
    for (const c of this.sk.calcs) nc.push(ev(c.expr));
    let tot = 0;
    for (const s of this.sk.series) {
      const lo = nm(ev(s.from)), hi = nm(ev(s.to)), pts = [];
      if (F(lo) && F(hi) && hi >= lo) {
        const n = min(fl(hi - lo) + 1, s.max, 120);
        for (let k = 0; k < n; k++) {
          if (++tot > 240) fail(BE);
          pts.push([nm(ev(s.x, lo + k)), nm(ev(s.y, lo + k))]);
        }
      }
      ns.push(pts);
    }
    this.calcVals = nc;
    this.seriesVals = ns;
  }
  setCell(i, v) {
    if (v.k === 2 && v.v.length > 1024) fail(BE);
    if (!eq(this.vals[i], v)) { this.vals[i] = v; this.recompute(); }
  }
  applyAssignments(ops) {
    if (ops.length > 4) fail(BE);
    const seen = new Set(), st = [];
    this._o = 4096;
    for (const op of ops) {
      if (seen.has(op.target)) fail("DuplicateAssignTarget");
      seen.add(op.target);
      const r = this._ev(op.expr, this.calcVals, 0), tk = this.vals[op.target].k;
      const v = V(tk, tk ? (tk === 1 ? bl(r) : disp(r)) : nm(r));
      if (v.k === 2 && v.v.length > 1024) fail(BE);
      st.push([op.target, v]);
    }
    for (const [i, v] of st) this.vals[i] = v;
    this.recompute(1);
  }
  _q(e) { this._o = 4096; return this._ev(e, this.calcVals, 0); }
  evalBool(e) { return bl(this._q(e)); }
  evalDisplay(e) { return disp(this._q(e)); }
  evalRaw(e) { return this._q(e).v; }
}
