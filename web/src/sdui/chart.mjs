// Lazy Web `<chart>` renderer (<= 2.5 KiB Br; combined Chunk 1 + 2 + chart <= 9.0 KiB Br).
// Hardened 11 core + 4 local-defs SVG DOM with SubArenaId-namespaced `<defs>` IDs,
// native HTML text axes/legends, and main-thread O(log P) scrubbing (`LLP 1210.000` D6.2, S3a).
const SVG_NS = "http://www.w3.org/2000/svg";
const ALLOWED_TAGS = new Set([
  "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon",
  "defs", "linearGradient", "stop", "clipPath",
]);
const ALLOWED_ATTRS = new Set([
  "viewBox", "preserveAspectRatio", "d", "x", "y", "width", "height", "rx", "ry",
  "cx", "cy", "r", "x1", "y1", "x2", "y2", "fill", "stroke", "stroke-width",
  "stroke-linecap", "stroke-linejoin", "opacity", "offset", "stop-color",
  "stop-opacity", "id", "clip-path", "aria-hidden",
]);
const MAX_STOPS = 8;
const MAX_CLIP_CHILDREN = 4;
const PALETTE = ["#2563eb", "#0d9488", "#d97706", "#dc2626", "#7c3aed"];

export function svgDefId(arenaId, localId) {
  const clean = String(localId).replace(/[^A-Za-z0-9_-]/g, "");
  if (!clean) throw new Error("InvalidSvgDefId");
  return `x3a-${arenaId >>> 0}-${clean}`;
}

export function svgLocalRef(arenaId, localId) {
  return `url(#${svgDefId(arenaId, localId)})`;
}

export function createSafeSvg(doc, tag, attrs = {}) {
  if (!ALLOWED_TAGS.has(tag)) throw new Error(`DisallowedSvgTag:${tag}`);
  const el = doc.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (!ALLOWED_ATTRS.has(k)) throw new Error(`DisallowedSvgAttr:${k}`);
    const s = String(v);
    if ((k === "fill" || k === "stroke" || k === "clip-path") && s.startsWith("url(")) {
      if (!/^url\(#x3a-[0-9]+-[A-Za-z0-9_-]+\)$/.test(s)) throw new Error("UnsafeSvgRef");
    }
    el.setAttribute(k, s);
  }
  return el;
}

export function scrubNearest(targets, x) {
  if (!targets.length || !Number.isFinite(x)) return null;
  let lo = 0, hi = targets.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (targets[mid].x < x) lo = mid + 1;
    else hi = mid;
  }
  if (lo === 0) return targets[0];
  if (lo >= targets.length) return targets[targets.length - 1];
  const l = targets[lo - 1], r = targets[lo];
  return Math.abs(x - l.x) <= Math.abs(r.x - x) ? l : r;
}

export function mountChart(doc, host, spec) {
  const arenaId = spec.arenaId >>> 0;
  const mark = spec.mark | 0;
  const pts = (spec.points || []).slice(0, 120).filter((p) => Number.isFinite(p.x) && Number.isFinite(p.y));
  const w = Math.min(Math.max(Number(spec.width) || 320, 40), 10000);
  const h = Math.min(Math.max(Number(spec.height) || 160, 32), 10000);
  const pad = mark === 5 ? 2 : 8;
  const pw = Math.max(w - 2 * pad, 1), ph = Math.max(h - 2 * pad, 1);

  const root = doc.createElement("div");
  root.className = "exact-chart";
  if (!pts.length) {
    host.appendChild(root);
    return { root, targets: [], scrubAt: () => null };
  }

  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
  for (const p of pts) {
    if (p.x < minX) minX = p.x;
    if (p.x > maxX) maxX = p.x;
    if (p.y < minY) minY = p.y;
    if (p.y > maxY) maxY = p.y;
  }
  if (mark === 1 || mark === 2) minY = Math.min(minY, 0);
  const dx = Math.abs(maxX - minX) < 1e-12 ? 1 : maxX - minX;
  const dy = Math.abs(maxY - minY) < 1e-12 ? 1 : maxY - minY;
  const px = (x) => pad + ((x - minX) / dx) * pw;
  const py = (y) => pad + (1 - (y - minY) / dy) * ph;

  const svg = createSafeSvg(doc, "svg", {
    viewBox: `0 0 ${w} ${h}`,
    preserveAspectRatio: "xMidYMid meet",
    "aria-hidden": "true",
  });
  const defs = createSafeSvg(doc, "defs");
  const clip = createSafeSvg(doc, "clipPath", { id: svgDefId(arenaId, "plot") });
  const clipRects = [createSafeSvg(doc, "rect", { x: 0, y: 0, width: w, height: h })].slice(0, MAX_CLIP_CHILDREN);
  for (const r of clipRects) clip.appendChild(r);
  defs.appendChild(clip);

  if (mark === 2) {
    const grad = createSafeSvg(doc, "linearGradient", {
      id: svgDefId(arenaId, "area"), x1: "0", y1: "0", x2: "0", y2: "1",
    });
    const stops = [
      { offset: "0%", "stop-color": PALETTE[0], "stop-opacity": "0.35" },
      { offset: "100%", "stop-color": PALETTE[0], "stop-opacity": "0.02" },
    ].slice(0, MAX_STOPS);
    for (const s of stops) grad.appendChild(createSafeSvg(doc, "stop", s));
    defs.appendChild(grad);
  }
  svg.appendChild(defs);

  const g = createSafeSvg(doc, "g", { "clip-path": svgLocalRef(arenaId, "plot") });
  const fmt = spec.format || ((v) => String(v));
  const targets = [];

  if (mark === 0 || mark === 2 || mark === 5) {
    let d = "";
    for (let i = 0; i < pts.length; i++) {
      const x = px(pts[i].x), y = py(pts[i].y);
      d += `${i ? "L" : "M"}${x.toFixed(2)} ${y.toFixed(2)}`;
      targets.push({ x, y, i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
    }
    if (mark === 2) {
      const by = py(minY).toFixed(2);
      const areaD = `M${targets[0].x.toFixed(2)} ${by}L${d.slice(1)}L${targets[targets.length - 1].x.toFixed(2)} ${by}Z`;
      g.appendChild(createSafeSvg(doc, "path", { d: areaD, fill: svgLocalRef(arenaId, "area"), stroke: "none" }));
    }
    g.appendChild(createSafeSvg(doc, "path", {
      d, fill: "none", stroke: PALETTE[0], "stroke-width": mark === 5 ? "1.5" : "2",
      "stroke-linecap": "round", "stroke-linejoin": "round",
    }));
  } else if (mark === 1) {
    const sw = pw / pts.length, bw = Math.max(sw * 0.72, 1), by = py(minY);
    for (let i = 0; i < pts.length; i++) {
      const cx = pad + (i + 0.5) * sw, y = py(pts[i].y);
      g.appendChild(createSafeSvg(doc, "rect", {
        x: (cx - bw / 2).toFixed(2), y: Math.min(y, by).toFixed(2),
        width: bw.toFixed(2), height: Math.max(Math.abs(by - y), 1).toFixed(2),
        rx: "2", fill: PALETTE[0],
      }));
      targets.push({ x: cx, y, i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
    }
  } else if (mark === 3) {
    for (let i = 0; i < pts.length; i++) {
      const x = px(pts[i].x), y = py(pts[i].y);
      g.appendChild(createSafeSvg(doc, "circle", { cx: x.toFixed(2), cy: y.toFixed(2), r: "3.5", fill: PALETTE[0] }));
      targets.push({ x, y, i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
    }
  } else if (mark === 4) {
    const tot = pts.reduce((a, p) => a + Math.max(0, p.y), 0) || 1;
    const cx = w / 2, cy = h / 2, r = Math.max(Math.min(pw, ph) / 2, 1);
    let ang = -Math.PI / 2;
    for (let i = 0; i < pts.length; i++) {
      const sw = (Math.max(0, pts[i].y) / tot) * Math.PI * 2;
      if (sw <= 1e-5) continue;
      const x1 = cx + r * Math.cos(ang), y1 = cy + r * Math.sin(ang);
      const x2 = cx + r * Math.cos(ang + sw), y2 = cy + r * Math.sin(ang + sw);
      const d = `M${cx} ${cy}L${x1.toFixed(2)} ${y1.toFixed(2)}A${r.toFixed(2)} ${r.toFixed(2)} 0 ${sw > Math.PI ? 1 : 0} 1 ${x2.toFixed(2)} ${y2.toFixed(2)}Z`;
      g.appendChild(createSafeSvg(doc, "path", { d, fill: PALETTE[i % PALETTE.length] }));
      const m = ang + sw / 2;
      targets.push({ x: cx + r * 0.65 * Math.cos(m), y: cy + r * 0.65 * Math.sin(m), i, label: `${pts[i].x}: ${fmt(pts[i].y)}` });
      ang += sw;
    }
  }
  targets.sort((a, b) => a.x - b.x || a.i - b.i);

  const reticle = createSafeSvg(doc, "line", {
    x1: "0", y1: String(pad), x2: "0", y2: String(h - pad),
    stroke: PALETTE[0], "stroke-width": "1", opacity: "0",
  });
  g.appendChild(reticle);
  svg.appendChild(g);
  root.appendChild(svg);

  // Native HTML text nodes for axis ticks, legend, and scrub callout (zero SVG <text>).
  const callout = doc.createElement("div");
  callout.className = "exact-chart-callout";
  root.appendChild(callout);
  if (mark !== 5) {
    const axes = doc.createElement("div");
    axes.className = "exact-chart-axes";
    for (const txt of [fmt(minY), fmt(maxY), String(minX), String(maxX)]) {
      const sp = doc.createElement("span");
      sp.textContent = txt;
      axes.appendChild(sp);
    }
    root.appendChild(axes);
  }

  const scrubAt = (localX) => {
    const t = scrubNearest(targets, localX);
    if (!t) return null;
    reticle.setAttribute("x1", t.x.toFixed(2));
    reticle.setAttribute("x2", t.x.toFixed(2));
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
  host.appendChild(root);
  return { root, svg, targets, scrubAt, callout };
}
