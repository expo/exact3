// What the pinned browser draws where a dashed stroke meets the end of its
// contour, pixel by pixel: the seam family. Each row is one stroke on a
// 48 × 48 bitmap, written in a small call language that the dash unit's
// test replays through the recorder and the adapter
// (`canvas-painter/dash/src/seam_tests.rs`), with the browser's alpha.
//
// A program is calls separated by `;`:
//   T a b c d e f  setTransform      t x y  translate     s x y  scale
//   r k            rotate(k * Math.PI / 2)                m a b c d e f  transform
//   D l...         setLineDash       O v    lineDashOffset
//   C cap          J join            W w    lineWidth     H x y  an opaque shadow offset by x y
//   B  M x y  L x y  Z               beginPath, moveTo, lineTo, closePath
//   q a b x y      quadraticCurveTo  c a b u v x y  bezierCurveTo
//   R x y w h      rect              Q x y w h  strokeRect
//   G kind n x y   a closed contour from (x, y), below
//   N n x y        an open path of n chords of four units from (x, y)
//   S              stroke
//
// Run: bun canvas-painter/checks/tests/browser/dash-seam.mjs [--fixture]
// (--fixture writes canvas-painter/dash/src/dash_seam.tsv).
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const VERSION = "158.0.8127.37";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const version = spawnSync(chrome, ["--version"], { encoding: "utf8", timeout: 5000 });
if (version.status !== 0 || version.stdout?.trim().split(" ").at(-1) !== VERSION) {
  throw Error(`unqualified: set CHROME to Chrome ${VERSION}`);
}

const SIZE = 48;

/** The points of a closed contour from (x, y). The four the family uses
 * leave (x, y) along x and return to it along y, so the stroke's outline at
 * the seam is whole numbers of units wherever (x, y) is. `tri`: three long
 * sides, 300, 500 and 400. `slope`: a side of 64, n unit diagonals, and two
 * sides back. `coll`: n collinear pieces of a tenth, then three sides, one
 * slanted. `trip`: three long sides and n trips of 1 + 1/512 out and back.
 * `diag`: n unit diagonals from (x, y), then back along x. */
function contour(kind, n, x, y) {
  const p = [[x, y]];
  if (kind === "tri") p.push([x + 300, y], [x, y + 400]);
  else if (kind === "slope") {
    for (let i = 0; i <= n; i++) p.push([x + 64 + i, y + i]);
    p.push([x, y + n]);
  } else if (kind === "diag") {
    for (let i = 1; i <= n; i++) p.push([x + i, y + i]);
    p.push([x + n, y]);
  } else if (kind === "coll") {
    for (let i = 1; i <= n; i++) p.push([x + i * 0.1, y]);
    p.push([x + n * 0.1 + 50, y + 120], [x, y + 120]);
  } else if (kind === "trip") {
    p.push([x + 32768, y], [x + 32768, y + 128], [x, y + 128]);
    for (let i = 0; i < n; i++) p.push([x + 1 + 1 / 512, y + 128], [x, y + 128]);
  } else throw Error(`unknown contour ${kind}`);
  return p;
}

/** Run `program` on `ctx`. Runs in the page. */
function run(ctx, program, contour) {
  for (const call of program.split(";")) {
    const [op, ...words] = call.trim().split(/\s+/);
    const v = words.map(Number);
    if (op === "T") ctx.setTransform(...v);
    else if (op === "t") ctx.translate(...v);
    else if (op === "s") ctx.scale(...v);
    else if (op === "r") ctx.rotate(v[0] * Math.PI / 2);
    else if (op === "m") ctx.transform(...v);
    else if (op === "D") ctx.setLineDash(v);
    else if (op === "O") ctx.lineDashOffset = v[0];
    else if (op === "C") ctx.lineCap = words[0];
    else if (op === "J") ctx.lineJoin = words[0];
    else if (op === "W") ctx.lineWidth = v[0];
    else if (op === "H") { ctx.shadowColor = "#000"; ctx.shadowOffsetX = v[0]; ctx.shadowOffsetY = v[1]; }
    else if (op === "B") ctx.beginPath();
    else if (op === "M") ctx.moveTo(...v);
    else if (op === "L") ctx.lineTo(...v);
    else if (op === "q") ctx.quadraticCurveTo(...v);
    else if (op === "c") ctx.bezierCurveTo(...v);
    else if (op === "Z") ctx.closePath();
    else if (op === "R") ctx.rect(...v);
    else if (op === "Q") ctx.strokeRect(...v);
    else if (op === "G") {
      const points = contour(words[0], v[1], v[2], v[3]);
      ctx.moveTo(...points[0]);
      for (const p of points.slice(1)) ctx.lineTo(...p);
      ctx.closePath();
    } else if (op === "N") {
      ctx.moveTo(v[1], v[2]);
      for (let i = 1; i <= v[0]; i++) ctx.lineTo(v[1] + 4 * i, v[2]);
    } else if (op === "S") ctx.stroke();
    else throw Error(`unknown call ${call}`);
  }
}

// The contour's length as a single-precision running sum of single-precision
// chords, which places the patterns below at the seam and a unit in the last
// place either side of it. The capture, not this sum, is the evidence.
const f = Math.fround;
function single(points) {
  let sum = 0;
  const q = points.map(p => p.map(f));
  q.push(q[0]);
  for (let i = 1; i < q.length; i++) {
    const [dx, dy] = [f(q[i][0] - q[i - 1][0]), f(q[i][1] - q[i - 1][1])];
    sum = f(sum + f(Math.sqrt(f(f(dx * dx) + f(dy * dy)))));
  }
  return sum;
}
const next = (v, up) => {
  const b = new Float32Array([v]), u = new Uint32Array(b.buffer);
  u[0] += up ? 1 : -1;
  return b[0];
};

function rows() {
  const out = [];
  const SEAM = 20;
  // Closed contours × where the third length ends × coordinates × caps.
  const contours = [["tri", 0], ["slope", 845], ["coll", 3000], ["trip", 512]];
  for (const [kind, n] of contours) {
    for (const [far, base] of [["0", 0], ["1e6", 1_000_000], ["1.6e7", 16_000_000]]) {
      const length = single(contour(kind, n, base, base));
      const third = f(length - 16);
      const patterns = [["exact", third], ["under", next(third, false)], ["over", next(third, true)], ["far", f(third - 6)]];
      for (const [miss, h] of patterns) {
        for (const cap of ["butt", "round", "square"]) {
          out.push({
            name: `seam/${kind}-${far}-${miss}-${cap}`,
            program: `t ${SEAM - base} ${SEAM - base}; D 8 8 ${h} 100000; C ${cap}; W 6; G ${kind} ${n} ${base} ${base}; S`,
          });
        }
      }
    }
  }
  // What the family's contours keep out of the bitmap: a slanted side far
  // from the origin, whose outline the browser forms in single precision.
  for (const [far, base] of [["0", 0], ["1e6", 1_000_000], ["1.6e7", 16_000_000]]) {
    const at = `t ${SEAM - base} ${SEAM - base}`;
    out.push(
      { name: `slanted/solid-${far}`, program: `${at}; W 6; G diag 845 ${base} ${base}; S` },
      { name: `slanted/dashed-${far}`, program: `${at}; D 8 8; C round; W 6; G diag 845 ${base} ${base}; S` },
    );
  }
  // Long paths, by what each is made of: a closed path of four lines, of
  // unit diagonals and of short trips, an open path of many chords, a line
  // with its shadow, and four lines under a quarter turn set as a matrix.
  const c = Math.cos(Math.PI / 2);
  out.push(
    { name: "long/four-lines-8388673", program: `t ${SEAM} ${SEAM}; D 64 64; W 8; M 0 0; L 2097152 0; L 2097152 2097184.5; L 0 2097184.5; Z; S` },
    { name: "long/845-diagonals", program: `t ${SEAM} ${SEAM}; D 5 5; W 4; G diag 845 0 0; S` },
    { name: "long/577-diagonals", program: `t ${SEAM} ${SEAM}; D 5 5; W 4; G diag 577 0 0; S` },
    { name: "long/512-trips", program: "D 8 8 66800 32; W 8; G trip 512 16 16; S" },
    { name: "long/65536-chords", program: "D 1 1; W 2; N 65536 0 16; S" },
    { name: "long/shadow-140000", program: "H 0 1; D 1 1; W 2; M 0 16; L 140000 16; S" },
    { name: "rectangle/lines-set-quarter-turn", program: `T ${c} 1 -1 ${c} 32 32; D 4096 8; W 8; M 0 0; L 64 0; L 64 32; L 0 32; Z; S` },
  );
  // Curves the browser's measure stops halving at its eighth halving, still
  // not flat: its chords there are long, and a dash lies along one by the
  // curve's parameter. `from-rest` curves leave their first point with no
  // speed, so a chord's dashes lengthen along it; the hairpin and the loop
  // turn far outside the bitmap and return to it.
  const few = n => `${Array(2 * n - 1).fill(6).join(" ")} 4000000`;
  out.push(
    { name: "curve/cubic-from-rest", program: `D ${few(4)}; W 6; M 4 24; c 4 24 1048580 24 1048580 24; S` },
    { name: "curve/cubic-from-rest-round", program: `D ${few(4)}; C round; W 6; M 4 24; c 4 24 1048580 24 1048580 24; S` },
    { name: "curve/quadratic-from-rest-scaled", program: `s 64 64; D ${Array(11).fill(0.0625).join(" ")} 100000; W 0.09375; M 0.0625 0.375; q 0.0625 0.375 32768.0625 0.375; S` },
    { name: "curve/quadratic-hairpin", program: "D 8 8; W 6; M 8 12; q 400008 24 8 36; S" },
    { name: "curve/cubic-loop", program: "D 8 8; W 6; M 8 40; c 300000 -300000 -300000 -300000 40 40; S" },
    { name: "curve/cubic-arch", program: "D 8 8; W 6; M 8 40; c 8 1000000 40 1000000 40 40; S" },
  );
  // A rectangle authored three ways under each transform, its seam at the
  // bitmap's centre; then a transform changed between authoring and stroking.
  const ways = [
    ["rect", "R 0 0 16 12; S"],
    ["strokeRect", "Q 0 0 16 12"],
    ["lines", "M 0 0; L 16 0; L 16 12; L 0 12; Z; S"],
  ];
  const frames = [
    ["identity", ""], ["turn-1", "r 1;"], ["turn-2", "r 2;"], ["turn-3", "r 3;"],
    ["reflection", "s -1 1;"], ["scale", "s 1.25 0.75;"], ["skew", "m 1 0 0.5 1 0 0;"],
  ];
  for (const [way, draw] of ways) {
    for (const [frame, calls] of frames) {
      for (const [pattern, dash] of [["whole", "4096 8"], ["cut", "5 3"]]) {
        out.push({ name: `rectangle/${way}-${frame}-${pattern}`, program: `t 24 24; ${calls} D ${dash}; W 6; ${draw}` });
      }
    }
  }
  const changes = [
    ["translate", "t 3 2"], ["scale", "s 1.25 0.75"], ["reflection", "s -1 1"], ["turn-1", "r 1"],
    ["turn-2", "r 2"], ["skew", "m 1 0 0.5 1 0 0"], ["set", "T 1 0 0 1 20 26"],
  ];
  for (const [way, path] of [["rect", "R 0 0 16 12"], ["lines", "M 0 0; L 16 0; L 16 12; L 0 12; Z"], ["rect-off-zero", "R 2 3 16 12"]]) {
    for (const [change, calls] of changes) {
      out.push({ name: `rectangle/changed-${way}-${change}`, program: `t 24 24; D 4096 8; W 6; ${path}; ${calls}; S` });
    }
  }
  return out;
}

/** The alpha of each program's bitmap, as runs: a count less one, then the
 * value, two hexadecimal digits each. Runs in the page. */
function capture(programs, size, run, contour) {
  return programs.map(program => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    run(ctx, program, contour);
    const data = ctx.getImageData(0, 0, size, size).data;
    let out = "";
    const hex = v => v.toString(16).padStart(2, "0");
    for (let i = 0; i < size * size;) {
      let n = 1;
      while (n < 256 && i + n < size * size && data[(i + n) * 4 + 3] === data[i * 4 + 3]) n++;
      out += hex(n - 1) + hex(data[i * 4 + 3]);
      i += n;
    }
    return out;
  });
}

const family = rows();
const target = new URL("../../target/", import.meta.url).pathname;
mkdirSync(target, { recursive: true });
const dir = mkdtempSync(join(target, "dash-seam-"));
try {
  const file = join(dir, "index.html");
  writeFileSync(file, `<!doctype html><pre id="out" hidden></pre><script>
    try { out.textContent = JSON.stringify((${capture})(${JSON.stringify(family.map(r => r.program))}, ${SIZE}, ${run}, ${contour})); }
    catch (error) { out.textContent = JSON.stringify({ error: String(error) }); }</script>`);
  const browser = spawnSync(chrome, ["--headless", "--force-device-scale-factor=1", "--no-first-run",
    `--user-data-dir=${join(dir, "profile")}`, "--dump-dom", new URL(`file://${file}`).href],
    { encoding: "utf8", timeout: 300_000, maxBuffer: 64 << 20 });
  const encoded = browser.stdout?.match(/<pre id="out" hidden="">(.*?)<\/pre>/s)?.[1];
  if (browser.status !== 0 || !encoded) throw Error(`browser capture failed: ${browser.status}\n${browser.stderr?.slice(-2000)}`);
  const result = JSON.parse(encoded.replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&"));
  if (result.error) throw Error(result.error);
  const text = `# case\tprogram\tthe browser's alpha, ${SIZE} x ${SIZE}, as runs (count less one, value)\n`
    + family.map((r, i) => [r.name, r.program, result[i]].join("\t")).join("\n") + "\n";
  if (process.argv.includes("--fixture")) {
    writeFileSync(new URL("../../../dash/src/dash_seam.tsv", import.meta.url).pathname, text);
  } else {
    process.stdout.write(text);
  }
  console.error(`${family.length} rows`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
