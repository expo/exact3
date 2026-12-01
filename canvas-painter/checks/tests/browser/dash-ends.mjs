// Where the pinned browser ends a dash along a curve, read by area. A curve
// is stroked dashed [L, 10⁵] with butt caps, and the sub-curve that ends
// where the curve's true length reaches L (split exactly) is stroked whole:
// both begin alike and end square to the curve, so their areas differ by
// the stroke's width times how far past the true length the dash ends. A
// stroke is its user-space outline mapped by the matrix, so the difference
// over |det| is in user units under any matrix. Each reading is printed
// beside what four rules predict: the true length (0), chords halved until
// flat to half a unit over the matrix's larger column length (the adapter's
// rule, on the curves the recorder writes), chords flat to half a device
// pixel after the matrix, and chords flat to half a user unit. A closed
// square's seam is read the same way, with a dash of its perimeter and half
// a unit either side: a joined seam fills the corner's miter.
//
// A second reading needs no rasterising: the browser's own containment test
// (isPointInStroke, with the same matrix and dash) finds, to a thousandth of
// a unit, where the centreline leaves the dash. The same test reads a ring:
// a circle of radius 100 under [4, 4], as the browser's arc and as the
// recorder's four cubics, and every place the centreline enters or leaves a
// dash, so how far the two forms' dash ends lie apart is known apart from
// any coverage.
//
// Run: bun canvas-painter/checks/tests/browser/dash-ends.mjs [--fixture]
// (--fixture writes canvas-painter/dash/src/dash_ends.tsv, which the adapter's
// measure is held to).
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const VERSION = "158.0.8127.37";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const version = spawnSync(chrome, ["--version"], { encoding: "utf8", timeout: 5000 });
if (version.status !== 0 || version.stdout?.trim().split(" ").at(-1) !== VERSION) {
  throw Error(`unqualified: set CHROME to Chrome ${VERSION}`);
}

const WIDTH = 16;
const lerp = (a, b, t) => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
const dist = (a, b) => Math.hypot(b[0] - a[0], b[1] - a[1]);
const apart = (a, b) => Math.max(Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1]));
const at = (kind, p, t) => {
  if (kind === "line") return lerp(p[0], p[1], t);
  if (kind === "quad") return lerp(lerp(p[0], p[1], t), lerp(p[1], p[2], t), t);
  const [ab, bc, cd] = [lerp(p[0], p[1], t), lerp(p[1], p[2], t), lerp(p[2], p[3], t)];
  return lerp(lerp(ab, bc, t), lerp(bc, cd, t), t);
};
// Arc length of a piece from 0 to t, as a sum of 8192 chords.
const along = ([kind, p], t) => {
  if (kind === "arc") return p.r * p.sweep * t;
  let sum = 0, prev = at(kind, p, 0);
  for (let i = 1; i <= 8192; i++) {
    const q = at(kind, p, t * i / 8192);
    sum += dist(prev, q);
    prev = q;
  }
  return sum;
};
// The parameter where a piece's length from its start reaches `d`.
const reach = (piece, d) => {
  let [lo, hi] = [0, 1];
  for (let i = 0; i < 50; i++) {
    const mid = (lo + hi) / 2;
    if (along(piece, mid) < d) lo = mid; else hi = mid;
  }
  return (lo + hi) / 2;
};
// The same by a table of 2¹⁶ chords made once a piece, interpolated.
const tables = new Map();
const lookup = (piece, d) => {
  if (!tables.has(piece)) {
    const [kind, p] = piece, n = 1 << 16, ls = new Float64Array(n + 1);
    let prev = at(kind, p, 0);
    for (let i = 1; i <= n; i++) {
      const q = at(kind, p, i / n);
      ls[i] = ls[i - 1] + dist(prev, q);
      prev = q;
    }
    tables.set(piece, ls);
  }
  const ls = tables.get(piece), n = ls.length - 1;
  let [lo, hi] = [0, n];
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (ls[mid] < d) lo = mid; else hi = mid;
  }
  return (lo + Math.min(1, Math.max(0, (d - ls[lo]) / (ls[hi] - ls[lo] || 1)))) / n;
};
// Canvas calls that draw a piece from its start to parameter t.
const draw = ([kind, p], t) => {
  if (kind === "line") return `ctx.lineTo(${at(kind, p, t)});`;
  if (kind === "arc") return `ctx.arc(${p.c},${p.r},${p.start},${p.start + p.sweep * t});`;
  if (kind === "quad") {
    const a = lerp(p[0], p[1], t);
    return `ctx.quadraticCurveTo(${a},${at(kind, p, t)});`;
  }
  const [a, b] = [lerp(p[0], p[1], t), lerp(lerp(p[0], p[1], t), lerp(p[1], p[2], t), t)];
  return `ctx.bezierCurveTo(${a},${b},${at(kind, p, t)});`;
};

// Chords halved in the parameter until flat, as the adapter measures: the
// true length at the end of a dash of measured length L. `map` takes a point
// to the space whose flatness is tested.
const ONE = 0x3FFFFFFF, SPAN = 1 << 10;
function ruled(pieces, tol, L, map = q => q) {
  let length = 0;
  for (const [index, [kind, p]] of pieces.entries()) {
    const f = t => at(kind, p, t);
    const curvy = (t0, t1) => {
      if (kind === "line") return false;
      const [a, b] = [f(t0 / ONE), f(t1 / ONE)];
      if (kind === "quad") return apart(map(f((t0 + t1) / 2 / ONE)), map(lerp(a, b, 0.5))) > tol;
      const h = (t1 - t0) / ONE, d = t => {
        const s = 1 - t, k = [3 * s * s, 6 * s * t, 3 * t * t];
        return [0, 1].map(i => k[0] * (p[1][i] - p[0][i]) + k[1] * (p[2][i] - p[1][i]) + k[2] * (p[3][i] - p[2][i]));
      };
      const [d0, d1] = [d(t0 / ONE), d(t1 / ONE)];
      const c1 = [a[0] + d0[0] * h / 3, a[1] + d0[1] * h / 3], c2 = [b[0] - d1[0] * h / 3, b[1] - d1[1] * h / 3];
      return apart(map(c1), map(lerp(a, b, 1 / 3))) > tol || apart(map(c2), map(lerp(a, b, 2 / 3))) > tol;
    };
    let found = null;
    const halve = (t0, t1) => {
      if (found !== null) return;
      if (t1 - t0 >= SPAN && curvy(t0, t1)) {
        const m = t0 + Math.floor((t1 - t0) / 2);
        halve(t0, m);
        halve(m, t1);
        return;
      }
      const chord = dist(f(t0 / ONE), f(t1 / ONE));
      if (length + chord >= L) found = (t0 + (t1 - t0) * (L - length) / chord) / ONE;
      else length += chord;
    };
    halve(0, ONE);
    if (found !== null) {
      return pieces.slice(0, index).reduce((s, q) => s + along(q, 1), 0) + along([kind, p], found);
    }
  }
  return pieces.reduce((s, q) => s + along(q, 1), 0);
}

// The browser's pieces, and the recorder's (a circle is four cubics).
const K = 0.5522847498;
const quarterCubics = (cx, cy, r) => [[1, 0], [0, 1], [-1, 0], [0, -1]].map(([x, y], i, a) => {
  const [nx, ny] = a[(i + 1) % 4];
  return ["cubic", [[cx + r * x, cy + r * y], [cx + r * (x + K * nx), cy + r * (y + K * ny)],
    [cx + r * (nx + K * x), cy + r * (ny + K * y)], [cx + r * nx, cy + r * ny]]];
});
const CURVES = {
  quadratic: [["quad", [[10, 110], [60, -40], [110, 110]]]],
  cubic: [["cubic", [[10, 100], [30, -50], [90, 170], [110, 10]]]],
  // Consecutive segments of one subpath: a line, a quadratic and a cubic.
  segments: [["line", [[10, 110], [10, 60]]], ["quad", [[10, 60], [10, 10], [60, 10]]],
    ["cubic", [[60, 10], [130, 10], [60, 110], [110, 110]]]],
  circle: [["arc", { c: "60,60", r: 45, start: 0, sweep: 2 * Math.PI }]],
};
const RECORDED = { circle: quarterCubics(60, 60, 45) };
const start = pieces => pieces[0][0] === "arc" ? "" : `ctx.moveTo(${pieces[0][1][0]});`;
const RING = { r: 100, dash: 4 };
const whole = pieces => start(pieces) + pieces.map(q => draw(q, 1)).join("");
const RINGS = {
  arc: whole([["arc", { c: "110,110", r: RING.r, start: 0, sweep: 2 * Math.PI }]]),
  cubics: whole(quarterCubics(110, 110, RING.r)),
};
const MATRICES = { "scale 1": [1, 0, 0, 1], "scale 2": [2, 0, 0, 2], "scale 4": [4, 0, 0, 4], shear: [1, 0, 0.9, 1] };
const FRACTIONS = [0.15, 0.3, 0.45, 0.6, 0.75, 0.9];

const configs = [];
for (const [name, pieces] of Object.entries(CURVES)) {
  const total = pieces.reduce((s, q) => s + along(q, 1), 0);
  for (const [frame, m] of Object.entries(MATRICES)) {
    const scale = Math.max(Math.hypot(m[0], m[1]), Math.hypot(m[2], m[3]));
    const device = q => [m[0] * q[0] + m[2] * q[1], m[1] * q[0] + m[3] * q[1]];
    for (const k of FRACTIONS) {
      const L = k * total;
      // The sub-curve whose true length is L.
      let before = 0, i = 0;
      while (before + along(pieces[i], 1) < L) before += along(pieces[i++], 1);
      const t = reach(pieces[i], L - before);
      const sub = start(pieces) + pieces.slice(0, i).map(q => draw(q, 1)).join("") + draw(pieces[i], t);
      const whole = start(pieces) + pieces.map(q => draw(q, 1)).join("");
      const recorded = RECORDED[name] ?? pieces;
      // Device points on the centreline every thousandth of a unit of true
      // length within two units of L, for the containment probe.
      const probes = [];
      for (let k = -2000; k <= 2000; k++) {
        const d = L + k / 1000;
        let b = 0, j = 0;
        while (j < pieces.length - 1 && b + along(pieces[j], 1) < d) b += along(pieces[j++], 1);
        const [kind, p] = pieces[j];
        const q = kind === "arc"
          ? (([cx, cy], a) => [cx + p.r * Math.cos(a), cy + p.r * Math.sin(a)])(p.c.split(",").map(Number), (d - b) / p.r)
          : at(kind, p, lookup(pieces[j], d - b));
        probes.push([m[0] * q[0] + m[2] * q[1] + 20, m[1] * q[0] + m[3] * q[1] + 20]);
      }
      configs.push({ name, frame, m, L, whole, sub, probes, rules: [
        ruled(recorded, 0.5 / scale, L) - L,
        ruled(recorded, 0.5, L, device) - L,
        ruled(recorded, 0.5, L) - L,
      ] });
    }
  }
}

function page(configs, width, ring, rings) {
  // Every distance along the true circle, to a thousandth of a unit, where
  // its centreline enters or leaves a dash of the ring.
  const ringEnds = body => {
    const ctx = document.createElement("canvas").getContext("2d");
    ctx.lineWidth = 2;
    ctx.lineCap = "butt";
    ctx.setLineDash([ring.dash, ring.dash]);
    const path = new Path2D();
    new Function("ctx", body)(path);
    const on = d => ctx.isPointInStroke(path, 110 + ring.r * Math.cos(d / ring.r), 110 + ring.r * Math.sin(d / ring.r));
    const ends = [], step = ring.dash / 8, last = 2 * Math.PI * ring.r - step;
    for (let d = step / 2; d + step < last; d += step) {
      if (on(d) === on(d + step)) continue;
      let [lo, hi] = [d, d + step];
      while (hi - lo > 1 / 1024) {
        const mid = (lo + hi) / 2;
        if (on(mid) === on(lo)) lo = mid; else hi = mid;
      }
      ends.push((lo + hi) / 2);
    }
    return ends;
  };
  const area = (m, body, dash) => {
    const size = 520;
    const c = document.createElement("canvas");
    c.width = c.height = size;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    ctx.setTransform(m[0], m[1], m[2], m[3], 20, 20);
    ctx.lineWidth = width;
    ctx.lineCap = "butt";
    ctx.lineJoin = "miter";
    if (dash) ctx.setLineDash(dash);
    ctx.beginPath();
    new Function("ctx", body)(ctx);
    ctx.stroke();
    const d = ctx.getImageData(0, 0, size, size).data;
    let sum = 0;
    for (let i = 3; i < d.length; i += 4) sum += d[i];
    return sum / 255 / Math.abs(m[0] * m[3] - m[1] * m[2]);
  };
  const ends = configs.map(c => (area(c.m, c.whole, [c.L, 1e5]) - area(c.m, c.sub, null)) / width);
  // Where the centreline leaves the dash, by the browser's own containment
  // test: the last probe inside, in thousandths of a unit past L.
  const contained = configs.map(c => {
    const ctx = document.createElement("canvas").getContext("2d");
    ctx.setTransform(c.m[0], c.m[1], c.m[2], c.m[3], 20, 20);
    ctx.lineWidth = width;
    ctx.lineCap = "butt";
    ctx.setLineDash([c.L, 1e5]);
    const path = new Path2D();
    new Function("ctx", c.whole)(path);
    const inside = i => ctx.isPointInStroke(path, c.probes[i][0], c.probes[i][1]);
    if (!inside(0) || inside(c.probes.length - 1)) return null;
    let [lo, hi] = [0, c.probes.length - 1];
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1;
      if (inside(mid)) lo = mid; else hi = mid;
    }
    return (lo - 2000) / 1000;
  });
  // A closed square of side 100: its perimeter, short and past by half a unit.
  const square = "ctx.moveTo(30,30); ctx.lineTo(130,30); ctx.lineTo(130,130); ctx.lineTo(30,130); ctx.closePath();";
  const closed = area([1, 0, 0, 1], square, null);
  // The whole perimeter on; and an interval that ends at the seam after a
  // gap (100 on, 50 off, 250 on), each a little short, exact and past.
  const seam = [[0, 0], [100, 50]].flatMap(([on, off]) => [-0.5, -1e-4, 0, 1e-4, 0.5].map(d =>
    [on, off, d, area([1, 0, 0, 1], square, on ? [on, off, 400 - on - off + d, 1e5] : [400 + d, 1e5]) - closed]));
  // The seam's corner, pixel by pixel: rect(12.5,14,38,34) dashed [9, 6]
  // ends its last dash exactly at the seam. Within eight pixels of the
  // corner it is compared with the two dashes there drawn undashed: joined,
  // apart, and each with a zero-length subpath at the seam.
  const corner = (m, cap, joinStyle, body, dash) => {
    const c = document.createElement("canvas");
    c.width = c.height = 120;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    ctx.setTransform(m[0], m[1], m[2], m[3], 20, 20);
    ctx.lineWidth = 6;
    ctx.lineCap = cap;
    ctx.lineJoin = joinStyle;
    if (dash) ctx.setLineDash(dash);
    ctx.beginPath();
    new Function("ctx", body)(ctx);
    ctx.stroke();
    return ctx.getImageData(0, 0, 120, 120).data;
  };
  const joined = "ctx.moveTo(12.5,23); ctx.lineTo(12.5,14); ctx.lineTo(21.5,14);";
  const apart = "ctx.moveTo(12.5,23); ctx.lineTo(12.5,14); ctx.moveTo(12.5,14); ctx.lineTo(21.5,14);";
  const dot = "ctx.moveTo(12.5,14); ctx.lineTo(12.5,14);";
  const corners = [];
  for (const [frame, m] of [["identity", [1, 0, 0, 1]], ["shear", [1, 0.35, -0.25, 1]]]) {
    const [cx, cy] = [m[0] * 12.5 + m[2] * 14 + 20, m[1] * 12.5 + m[3] * 14 + 20];
    for (const [cap, joinStyle] of [["butt", "bevel"], ["square", "bevel"], ["square", "miter"], ["round", "bevel"]]) {
      const dashed = corner(m, cap, joinStyle, "ctx.rect(12.5,14,38,34);", [9, 6]);
      const sums = [joined, apart, joined + dot, apart + dot].map(body => {
        const ref = corner(m, cap, joinStyle, body, null);
        let sum = 0;
        for (let y = Math.floor(cy - 8); y <= cy + 8; y++) {
          for (let x = Math.floor(cx - 8); x <= cx + 8; x++) sum += Math.abs(dashed[(y * 120 + x) * 4 + 3] - ref[(y * 120 + x) * 4 + 3]);
        }
        return sum;
      });
      corners.push([frame, cap, joinStyle, ...sums]);
    }
  }
  return { ends, contained, seam, corners, ring: Object.entries(rings).map(([form, body]) => [form, ringEnds(body)]) };
}

const target = new URL("../../target/", import.meta.url).pathname;
mkdirSync(target, { recursive: true });
const dir = mkdtempSync(join(target, "dash-ends-"));
try {
  const file = join(dir, "index.html");
  const input = JSON.stringify(configs.map(({ m, L, whole, sub, probes }) => ({ m, L, whole, sub, probes })));
  writeFileSync(file, `<!doctype html><pre id="out" hidden></pre><script>
    try { out.textContent = JSON.stringify((${page})(${input}, ${WIDTH}, ${JSON.stringify(RING)}, ${JSON.stringify(RINGS)})); }
    catch (error) { out.textContent = JSON.stringify({ error: String(error) }); }</script>`);
  const run = spawnSync(chrome, ["--headless", "--force-device-scale-factor=1", "--no-first-run",
    `--user-data-dir=${join(dir, "profile")}`, "--dump-dom", new URL(`file://${file}`).href],
    { encoding: "utf8", timeout: 120_000, maxBuffer: 64 << 20 });
  const encoded = run.stdout?.match(/<pre id="out" hidden="">(.*?)<\/pre>/s)?.[1];
  if (run.status !== 0 || !encoded) throw Error(`browser capture failed: ${run.status}\n${run.stderr?.slice(-2000)}`);
  const result = JSON.parse(encoded.replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&"));
  if (result.error) throw Error(result.error);
  const RULES = ["adapter's rule", "device flatness", "user flatness"];
  console.log(`# curve\tmatrix\tL\tobserved\ttrue length\t${RULES.join("\t")}\tcontained\t(the end's distance along the curve past L, user units)`);
  const worst = new Map();
  configs.forEach((c, i) => {
    const observed = result.ends[i];
    const row = [observed, 0, ...c.rules];
    c.contained = result.contained[i];
    console.log([c.name, c.frame, c.L.toFixed(3), ...row.map(v => v.toFixed(3)), c.contained ?? "-"].join("\t"));
    const key = `${c.name}\t${c.frame}`;
    const w = worst.get(key) ?? [0, 0, 0, 0, 0];
    row.slice(1).forEach((r, k) => { w[k] = Math.max(w[k], Math.abs(observed - r)); });
    if (c.contained !== null) w[4] = Math.max(w[4], Math.abs(c.contained - c.rules[0]));
    worst.set(key, w);
  });
  console.log(`# worst |observed - rule| by curve and matrix: true length, ${RULES.join(", ")}; then |contained - adapter's rule|`);
  for (const [key, w] of worst) console.log(`# ${key}\t${w.map(v => v.toFixed(3)).join("\t")}`);
  console.log("# closed square, perimeter 400, miter corner 64: the dash before the last, how far the last ends past the seam, area beyond the undashed square's");
  for (const [on, off, d, extra] of result.seam) console.log(`# seam\t${on ? `[${on}, ${off}] then` : "whole"}\t${d}\t${extra.toFixed(3)}`);
  console.log("# seam corner, summed alpha difference within 8 pixels: matrix, cap, join, then against joined, apart, joined with a dot, apart with a dot");
  for (const row of result.corners) console.log(`# corner\t${row.join("\t")}`);
  console.log(`# ring of radius ${RING.r} under [${RING.dash}, ${RING.dash}], by isPointInStroke: form, dash ends found, the farthest from its multiple of ${RING.dash}, and the farthest from the same end of the arc`);
  const off = d => Math.abs(d - RING.dash * Math.round(d / RING.dash));
  const arc = result.ring[0][1];
  for (const [form, ends] of result.ring) {
    const apart = ends.length === arc.length ? Math.max(...ends.map((d, i) => Math.abs(d - arc[i]))).toFixed(3) : "-";
    console.log(`# ring\t${form}\t${ends.length}\t${Math.max(...ends.map(off)).toFixed(3)}\t${apart}`);
  }
  // The fixture the adapter's measure is held to: authored curves only (a
  // circle reaches the adapter as the recorder's cubics).
  if (process.argv.includes("--fixture")) {
    const rows = configs.filter(c => c.name !== "circle" && c.contained !== null)
      .map(c => [c.name, c.frame, c.L, c.contained].join("\t"));
    const fixture = new URL("../../../dash/src/dash_ends.tsv", import.meta.url).pathname;
    writeFileSync(fixture, "# curve\tmatrix\tL\tthe browser's dash end past the true length L, by isPointInStroke, to 0.001\n"
      + rows.join("\n") + "\n");
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
