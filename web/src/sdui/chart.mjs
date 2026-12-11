// Lazy Web `<chart>` renderer (<= 2.5 KiB Br; combined Chunk 1 + 2 + chart <= 9.0 KiB Br).
// Hardened 11 core + 4 local-defs SVG DOM with SubArenaId-namespaced `<defs>` IDs,
// native HTML text axes/legends, in-place `update(points)`, and main-thread O(log P) scrubbing
// (`LLP 1210.000` D6.2, `LLP 1222.002` D2).
const SVG_NS = "http://www.w3.org/2000/svg", M = Math, S = String, N = Number, f2 = (v) => v.toFixed(2);
const err = (m) => { throw Error(m); };
const ALLOWED_TAGS = new Set("svg,g,path,rect,circle,ellipse,line,polyline,polygon,defs,linearGradient,stop,clipPath".split(","));
const ALLOWED_ATTRS = new Set("viewBox,preserveAspectRatio,d,x,y,width,height,rx,ry,cx,cy,r,x1,y1,x2,y2,fill,stroke,stroke-width,stroke-linecap,stroke-linejoin,opacity,offset,stop-color,stop-opacity,id,clip-path,aria-hidden".split(","));
const PALETTE = ["#2563eb", "#0d9488", "#d97706", "#dc2626", "#7c3aed"];

export function svgDefId(arenaId, localId) {
  const clean = S(localId).replace(/[^A-Za-z0-9_-]/g, "");
  if (!clean) err("InvalidSvgDefId");
  return `x3a-${arenaId >>> 0}-${clean}`;
}

export function svgLocalRef(arenaId, localId) {
  return `url(#${svgDefId(arenaId, localId)})`;
}

export function createSafeSvg(doc, tag, attrs = {}) {
  if (!ALLOWED_TAGS.has(tag)) err(`DisallowedSvgTag:${tag}`);
  const el = doc.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (!ALLOWED_ATTRS.has(k)) err(`DisallowedSvgAttr:${k}`);
    const s = S(v);
    if (k === "fill" || k === "stroke" || k === "clip-path") {
      const t = s.trim();
      if (/[\x00-\x1f\x7f\\]/.test(s) || (/url\s*\(|image-set\s*\(/i.test(t) && !/^url\(#x3a-[0-9]+-[A-Za-z0-9_-]+\)$/.test(t))) err("UnsafeSvgRef");
    }
    el.setAttribute(k, s);
  }
  return el;
}

export function scrubNearest(targets, x) {
  if (!targets.length || !N.isFinite(x)) return null;
  let lo = 0, hi = targets.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (targets[mid].x < x) lo = mid + 1;
    else hi = mid;
  }
  if (lo === 0) return targets[0];
  if (lo >= targets.length) return targets[targets.length - 1];
  const l = targets[lo - 1], r = targets[lo];
  return M.abs(x - l.x) <= M.abs(r.x - x) ? l : r;
}

export function mountChart(doc, host, spec) {
  const arenaId = spec.arenaId >>> 0, mark = spec.mark | 0;
  const w = M.min(M.max(N(spec.width) || 320, 40), 10000);
  const h = M.min(M.max(N(spec.height) || 160, 32), 10000);
  const pad = mark === 5 ? 2 : 8, pw = M.max(w - 2 * pad, 1), ph = M.max(h - 2 * pad, 1);
  const fmt = spec.format || S;
  const ce = (t) => doc.createElement(t), cs = (t, a) => createSafeSvg(doc, t, a), ac = (p, c) => p.appendChild(c);

  const root = ce("div");
  root.className = "exact-chart";

  const svg = cs("svg", { viewBox: `0 0 ${w} ${h}`, preserveAspectRatio: "xMidYMid meet", "aria-hidden": "true" });
  const defs = cs("defs");
  const clip = cs("clipPath", { id: svgDefId(arenaId, "plot") });
  ac(clip, cs("rect", { x: 0, y: 0, width: w, height: h }));
  ac(defs, clip);

  if (mark === 2) {
    const grad = cs("linearGradient", { id: svgDefId(arenaId, "area"), x1: "0", y1: "0", x2: "0", y2: "1" });
    for (const s of [{ offset: "0%", "stop-color": PALETTE[0], "stop-opacity": "0.35" }, { offset: "100%", "stop-color": PALETTE[0], "stop-opacity": "0.02" }]) ac(grad, cs("stop", s));
    ac(defs, grad);
  }
  ac(svg, defs);

  const g = cs("g", { "clip-path": svgLocalRef(arenaId, "plot") });
  const plot = cs("g");
  const reticle = cs("line", { x1: "0", y1: S(pad), x2: "0", y2: S(h - pad), stroke: PALETTE[0], "stroke-width": "1", opacity: "0" });
  ac(g, plot); ac(g, reticle); ac(svg, g); ac(root, svg);

  // Native HTML text nodes for axis ticks, legend, and scrub callout (zero SVG <text>).
  const callout = ce("div");
  callout.className = "exact-chart-callout";
  ac(root, callout);
  const axisSpans = [];
  if (mark !== 5) {
    const axes = ce("div");
    axes.className = "exact-chart-axes";
    for (let i = 0; i < 4; i++) axisSpans.push(ac(axes, ce("span")));
    ac(root, axes);
  }

  const targets = [];
  let lastPts = null;
  const update = (rawPts) => {
    const pts = (rawPts || []).slice(0, 120).filter((p) => N.isFinite(p.x) && N.isFinite(p.y));
    if (lastPts && lastPts.length === pts.length && !pts.some((p, i) => p.x !== lastPts[i].x || p.y !== lastPts[i].y)) return;
    lastPts = pts;
    if (plot.replaceChildren) plot.replaceChildren();
    else if (plot.children) plot.children.length = 0;
    targets.length = 0;
    reticle.setAttribute("opacity", "0");
    if (!pts.length) {
      callout.textContent = "";
      for (const sp of axisSpans) sp.textContent = "";
      return;
    }

    let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
    for (const p of pts) { minX = M.min(minX, p.x); maxX = M.max(maxX, p.x); minY = M.min(minY, p.y); maxY = M.max(maxY, p.y); }
    if (mark === 1 || mark === 2) minY = M.min(minY, 0);
    const dx = M.abs(maxX - minX) < 1e-12 ? 1 : maxX - minX;
    const dy = M.abs(maxY - minY) < 1e-12 ? 1 : maxY - minY;
    const px = (x) => pad + ((x - minX) / dx) * pw;
    const py = (y) => pad + (1 - (y - minY) / dy) * ph;

    if (mark === 0 || mark === 2 || mark === 5) {
      let d = "";
      for (let i = 0; i < pts.length; i++) {
        const x = px(pts[i].x), y = py(pts[i].y);
        d += `${i ? "L" : "M"}${f2(x)} ${f2(y)}`;
        targets.push({ x, y, i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
      }
      if (mark === 2) {
        const by = f2(py(minY));
        const areaD = `M${f2(targets[0].x)} ${by}L${d.slice(1)}L${f2(targets[targets.length - 1].x)} ${by}Z`;
        ac(plot, cs("path", { d: areaD, fill: svgLocalRef(arenaId, "area"), stroke: "none" }));
      }
      ac(plot, cs("path", { d, fill: "none", stroke: PALETTE[0], "stroke-width": mark === 5 ? "1.5" : "2", "stroke-linecap": "round", "stroke-linejoin": "round" }));
    } else if (mark === 1) {
      const sw = pw / pts.length, bw = M.max(sw * 0.72, 1), by = py(minY);
      for (let i = 0; i < pts.length; i++) {
        const cx = pad + (i + 0.5) * sw, y = py(pts[i].y);
        ac(plot, cs("rect", { x: f2(cx - bw / 2), y: f2(M.min(y, by)), width: f2(bw), height: f2(M.max(M.abs(by - y), 1)), rx: "2", fill: PALETTE[0] }));
        targets.push({ x: cx, y, i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
      }
    } else if (mark === 3) {
      for (let i = 0; i < pts.length; i++) {
        const x = px(pts[i].x), y = py(pts[i].y);
        ac(plot, cs("circle", { cx: f2(x), cy: f2(y), r: "3.5", fill: PALETTE[0] }));
        targets.push({ x, y, i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
      }
    } else if (mark === 4) {
      const tot = pts.reduce((a, p) => a + M.max(0, p.y), 0) || 1;
      const cx = w / 2, cy = h / 2, r = M.max(M.min(pw, ph) / 2, 1);
      let ang = -M.PI / 2;
      for (let i = 0; i < pts.length; i++) {
        const sw = (M.max(0, pts[i].y) / tot) * M.PI * 2;
        if (sw <= 1e-5) continue;
        const x1 = cx + r * M.cos(ang), y1 = cy + r * M.sin(ang);
        const x2 = cx + r * M.cos(ang + sw), y2 = cy + r * M.sin(ang + sw);
        const d = `M${cx} ${cy}L${f2(x1)} ${f2(y1)}A${f2(r)} ${f2(r)} 0 ${sw > M.PI ? 1 : 0} 1 ${f2(x2)} ${f2(y2)}Z`;
        ac(plot, cs("path", { d, fill: PALETTE[i % PALETTE.length] }));
        const m = ang + sw / 2;
        targets.push({ x: cx + r * 0.65 * M.cos(m), y: cy + r * 0.65 * M.sin(m), i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
        ang += sw;
      }
    }
    targets.sort((a, b) => a.x - b.x || a.i - b.i);
    if (axisSpans.length === 4) {
      const labels = [fmt(minY), fmt(maxY), S(minX), S(maxX)];
      for (let i = 0; i < 4; i++) axisSpans[i].textContent = labels[i];
    }
  };

  const scrubAt = (localX) => {
    const t = scrubNearest(targets, localX);
    if (!t) return null;
    reticle.setAttribute("x1", f2(t.x));
    reticle.setAttribute("x2", f2(t.x));
    reticle.setAttribute("opacity", "1");
    callout.textContent = t.label;
    return t;
  };
  if (svg.addEventListener) {
    const onPtr = (e) => {
      const box = svg.getBoundingClientRect ? svg.getBoundingClientRect() : { left: 0, width: w };
      scrubAt(((e.clientX - box.left) / (box.width || w)) * w);
    };
    svg.addEventListener("pointermove", onPtr);
    svg.addEventListener("pointerdown", onPtr);
  }
  update(spec.points);
  ac(host, root);
  return { root, svg, targets, scrubAt, callout, update };
}
