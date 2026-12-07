// Lazy Web `<diagram>` renderer (<= 1.2 KiB Br) over hardened 11+4 live SVG + native HTML labels.
// Zero `foreignObject`, zero `use`, zero `innerHTML`, bounded <= 64 nodes / <= 128 edges (`LLP 1210.000` S3b).
const SVG_NS = "http://www.w3.org/2000/svg";
const ALLOWED = new Set(["svg", "g", "path", "rect", "line", "defs", "clipPath"]);

function svgEl(doc, tag, attrs = {}) {
  if (!ALLOWED.has(tag)) throw new Error(`DisallowedSvgTag:${tag}`);
  const el = doc.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  return el;
}

export function mountDiagram(doc, host, spec) {
  const arenaId = spec.arenaId >>> 0;
  const nodes = (spec.nodes || []).slice(0, 64);
  const edges = (spec.edges || []).slice(0, 128);
  const w = Math.min(Math.max(Number(spec.width) || 360, 80), 10000);
  const h = Math.min(Math.max(Number(spec.height) || 220, 60), 10000);

  const root = doc.createElement("div");
  root.className = "exact-diagram";
  const clipId = `x3a-${arenaId}-diag`;
  const svg = svgEl(doc, "svg", { viewBox: `0 0 ${w} ${h}`, "aria-hidden": "true" });
  const defs = svgEl(doc, "defs");
  const clip = svgEl(doc, "clipPath", { id: clipId });
  clip.appendChild(svgEl(doc, "rect", { x: 0, y: 0, width: w, height: h }));
  defs.appendChild(clip);
  svg.appendChild(defs);

  const g = svgEl(doc, "g", { "clip-path": `url(#${clipId})` });
  for (const e of edges) {
    g.appendChild(svgEl(doc, "path", {
      d: String(e.d || ""),
      fill: "none",
      stroke: "#2563eb",
      "stroke-width": "1.5",
      "stroke-linecap": "round",
    }));
  }
  for (const n of nodes) {
    g.appendChild(svgEl(doc, "rect", {
      x: n.x, y: n.y, width: n.w, height: n.h, rx: n.r ?? 8,
      fill: "#eff6ff", stroke: "#2563eb", "stroke-width": "1.5",
    }));
  }
  svg.appendChild(g);
  root.appendChild(svg);

  // Native HTML text overlay (zero SVG <text> / <foreignObject>).
  const overlay = doc.createElement("div");
  overlay.className = "exact-diagram-labels";
  for (const lbl of (spec.labels || []).slice(0, 192)) {
    const sp = doc.createElement("span");
    sp.textContent = String(lbl.text ?? "");
    overlay.appendChild(sp);
  }
  root.appendChild(overlay);
  host.appendChild(root);
  return { root, svg, overlay };
}
