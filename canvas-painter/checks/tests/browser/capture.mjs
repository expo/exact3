import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const VERSION = "158.0.8127.37";
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const version = spawnSync(chrome, ["--version"], { encoding: "utf8", timeout: 5000 });
if (version.status !== 0 || version.stdout?.trim().split(" ").at(-1) !== VERSION) {
  throw Error(`unqualified: set CHROME to Chrome ${VERSION}`);
}
if (process.argv.includes("--probe")) process.exit(0);

// The harness is imported only after the probe, so an error in it fails the run.
const { Recorder, Path2D: RecordedPath } = await import("../../../../canvas/recorder.js");
const { programs } = await import("./programs.mjs");

/** Run `program` on `ctx`. With `selected` null every call is issued and each
 * draw's compositing is noted in `draws`; otherwise only draw `selected` is
 * issued, opaque black and source-over, so its alpha is its coverage. `mode`
 * "clip" draws the clip alone over the whole bitmap; "shape" skips every
 * clip, at `scale` times the bitmap; "shadow" keeps the draw's shadow, its
 * colour opaque black, so the pixels the shape leaves uncovered are the
 * shadow's coverage. Runs in the page and under the recorder alike. */
function isolate(program, ctx, selected, mode, size, Path2D, images, flush, draws, scale = 1) {
  const drawCalls = new Set([
    "fill", "stroke", "fillRect", "strokeRect", "clearRect",
    "fillText", "strokeText", "drawImage", "putImageData",
  ]);
  let index = 0;
  // At a finer scale the author's matrix is composed with the scale.
  const base = () => target => target.setTransform(scale, 0, 0, scale, 0, 0);
  const scaled = {
    setTransform: (target, v) => (...args) => {
      const m = args.length === 1 ? new DOMMatrix(args[0]) : new DOMMatrix(args);
      base()(target);
      return target.transform(m.a, m.b, m.c, m.d, m.e, m.f);
    },
    resetTransform: target => () => base()(target),
    reset: (target, v) => () => { v.apply(target); base()(target); },
  };
  if (scale !== 1) ctx.setTransform(scale, 0, 0, scale, 0, 0);
  const proxy = new Proxy(ctx, {
    get(target, key) {
      const v = Reflect.get(target, key, target);
      if (typeof v !== "function") return v;
      if (scale !== 1 && key in scaled) return scaled[key](target, v);
      if (mode === "shape" && key === "clip") return () => {};
      if (!drawCalls.has(key)) return v.bind(target);
      return (...args) => {
        const i = index++;
        if (selected === null) {
          const op = target.globalCompositeOperation;
          const style = key.startsWith("stroke") ? target.strokeStyle : target.fillStyle;
          const opaque = typeof style === "string" && /^#[0-9a-f]{6}$/.test(style) && target.globalAlpha === 1;
          // Where this draw covers a pixel fully, what was under it no longer shows.
          draws?.push({
            put: key === "putImageData",
            sharp: key === "drawImage" && !target.imageSmoothingEnabled,
            // A shadow is drawn when its colour is not transparent and it
            // is offset or blurred.
            shadowed: key !== "clearRect" && key !== "putImageData" && !/, 0\)$/.test(target.shadowColor)
              && (target.shadowBlur > 0 || target.shadowOffsetX !== 0 || target.shadowOffsetY !== 0),
            blur: target.shadowBlur,
            copy: key !== "clearRect" && op === "copy",
            obscures: key === "clearRect" || op === "copy"
              || (opaque && (op === "source-over" || op === "destination-out")),
          });
          return v.apply(target, args);
        }
        if (i !== selected) return;
        target.fillStyle = target.strokeStyle = "black";
        target.globalAlpha = 1;
        target.globalCompositeOperation = "source-over";
        target.shadowColor = mode === "shadow" ? "black" : "transparent";
        if (mode === "clip") {
          target.setTransform(scale, 0, 0, scale, 0, 0);
          return target.fillRect(0, 0, size, size);
        }
        if (mode === "shape" && key === "drawImage") {
          // The destination's geometry alone: the same draw from an opaque
          // source of the image's size, whatever its texels and sampling.
          const opaque = images.opaque.get(args[0]);
          if (opaque === undefined) throw Error("no opaque source for a drawn image");
          return v.apply(target, [opaque, ...args.slice(1)]);
        }
        return key === "clearRect" ? target.fillRect(...args) : v.apply(target, args);
      };
    },
    set(target, key, value) {
      return Reflect.set(target, key, value, target);
    },
  });
  new Function("ctx", "Path2D", "tile", "photo", "pair", "checking", "flush", program.body)(
    proxy, Path2D, images.tile, images.photo, images.pair, selected === null, flush);
}

function browserCapture(programs, size, isolate) {
  const FINE = 4;
  const canvas = (p3, scale = 1) => {
    const c = document.createElement("canvas");
    c.width = c.height = size * scale;
    return c.getContext("2d", { willReadFrequently: true, colorSpace: p3 ? "display-p3" : "srgb" });
  };
  const tile = new OffscreenCanvas(2, 2);
  tile.getContext("2d").fillRect(0, 0, 1, 1);
  const photo = new OffscreenCanvas(PHOTO.width, PHOTO.height);
  photo.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(PHOTO.pixels), PHOTO.width), 0, 0);
  const pair = new OffscreenCanvas(PAIR.width, PAIR.height);
  pair.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(PAIR.pixels), PAIR.width), 0, 0);
  const solid = (w, h) => {
    const c = new OffscreenCanvas(w, h);
    c.getContext("2d").fillRect(0, 0, w, h);
    return c;
  };
  const opaque = new Map([[tile, solid(2, 2)], [photo, solid(PHOTO.width, PHOTO.height)], [pair, solid(2, 2)]]);
  const images = { tile, photo, pair, opaque };
  const hex = bytes => Array.from(bytes, v => v.toString(16).padStart(2, "0")).join("");
  const alpha = data => data.filter((_, i) => i % 4 === 3);
  const output = [];
  for (const program of programs) {
    const real = canvas(program.p3);
    const draws = [];
    isolate(program, real, null, false, size, Path2D, images, () => {}, draws);
    const pixels = real.getImageData(0, 0, size, size).data;
    const shapes = [], shadows = [];
    // The draw's coverage at the bitmap's scale, with its clip; and its shape
    // alone at a finer scale averaged down, whose rasterisation error is a
    // quarter (a clip multiplies coverage at the bitmap's own scale). A put
    // has no geometry to resolve: its pixels alone are compared exactly.
    const one = (i, clipOnly, put = false, sharp = false) => {
      const isolated = canvas(program.p3);
      isolate(program, isolated, i, clipOnly ? "clip" : "draw", size, Path2D, images, () => {}, null);
      const coarse = alpha(isolated.getImageData(0, 0, size, size).data);
      let down = null;
      if (!clipOnly && !put) {
        // An image drawn without smoothing has unantialiased edges, which
        // the browser decides at the scale it draws: its geometry is taken
        // at the bitmap's.
        const k = sharp ? 1 : FINE;
        const fine = canvas(program.p3, k);
        isolate(program, fine, i, "shape", size, Path2D, images, () => {}, null, k);
        const f = alpha(fine.getImageData(0, 0, size * k, size * k).data);
        down = new Uint8Array(size * size);
        for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
          let sum = 0;
          for (let v = 0; v < k; v++) for (let u = 0; u < k; u++) sum += f[(y * k + v) * size * k + x * k + u];
          down[y * size + x] = Math.round(sum / (k * k));
        }
      }
      shapes.push({ draw: i, clip: clipOnly, alpha: coarse, fine: down, exact: put });
      return coarse;
    };
    // Partial coverage still visible after the later draws composite over it.
    const partial = new Uint8Array(size * size);
    for (const [i, { copy, obscures, shadowed, blur, put, sharp }] of (program.whole ? [] : draws.entries())) {
      const shape = one(i, false, put, sharp);
      // Compared on its own; it never changes how a pixel is classed, so a
      // shadow's edges in the bitmap are exact where no shape's are partial.
      if (shadowed) {
        const c = canvas(program.p3);
        isolate(program, c, i, "shadow", size, Path2D, images, () => {}, null);
        shadows.push([i, blur, hex(alpha(c.getImageData(0, 0, size, size).data)), hex(shape)]);
      }
      const clip = copy ? one(i, true) : null;
      const cover = clip ?? shape;
      if (obscures) cover.forEach((a, p) => { if (a === 255) partial[p] = 0; });
      // Uploaded alpha is the author's, not a rasteriser's: never partial.
      for (const a of [put ? null : shape, clip]) a?.forEach((v, p) => { if (v > 0 && v < 255) partial[p] = 1; });
    }
    output.push([program.name, hex(pixels), hex(partial),
      shapes.map(s => [s.draw, s.clip, hex(s.alpha), s.fine && hex(s.fine), s.exact]), shadows]);
  }
  if (window.devicePixelRatio !== 1) throw Error(`devicePixelRatio ${window.devicePixelRatio}`);
  return output;
}

const SIZE = 64;
/** The gallery's second image, `photo`: 4 x 4 opaque colours, one translucent
 * texel, unpremultiplied RGBA as `ImageData` holds it. */
const PHOTO = { width: 4, height: 4, pixels: [
  255, 0, 0, 255, 0, 0, 255, 255, 0, 160, 0, 255, 250, 250, 40, 255,
  20, 200, 220, 255, 255, 255, 255, 255, 120, 30, 160, 255, 0, 0, 0, 255,
  200, 120, 40, 255, 60, 60, 60, 255, 255, 0, 255, 128, 10, 90, 250, 255,
  0, 255, 0, 255, 230, 20, 90, 255, 90, 200, 30, 255, 255, 160, 0, 255,
] };
/** The third, `pair`: 2 x 2 opaque black and white, so its texels share an alpha. */
const PAIR = { width: 2, height: 2, pixels: [0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255] };
const dash = process.argv.indexOf("--dash-page");
const family = dash < 0 ? null : await import("./dash-family.mjs");
const page = dash < 0 ? null : Number(process.argv[dash + 1]);
const cases = family ? family.dashPage(page) : programs(process.argv.includes("--thin"));
// Each call to `flush()` ends a callback; the lists between are one batch.
const record = (p3, body, selected = null, mode = "draw") => {
  const ctx = new Recorder();
  ctx._.env.p3 = Boolean(p3);
  ctx._.env.host = { image: request => ({ tile: [2, 2], photo: [PHOTO.width, PHOTO.height], pair: [2, 2],
    "tile-opaque": [2, 2], "photo-opaque": [PHOTO.width, PHOTO.height], "pair-opaque": [2, 2] })[JSON.parse(request).src] };
  const batches = [];
  const flush = () => batches.push(ctx._.take().map(bytes => Buffer.from(bytes).toString("hex")));
  isolate({ body }, ctx, selected, mode, SIZE, RecordedPath, { tile: "tile", photo: "photo", pair: "pair",
    opaque: new Map(["tile", "photo", "pair"].map(n => [n, n + "-opaque"])) }, flush, null);
  flush();
  return batches;
};
const target = new URL("../../target/", import.meta.url).pathname;
mkdirSync(target, { recursive: true });
const dir = mkdtempSync(join(target, "canvas-oracle-"));
try {
  const page = join(dir, "index.html");
  const input = JSON.stringify(cases.map(({ name, body, p3, whole }) => ({ name, body, p3, whole }))).replaceAll("<", "\\u003c");
  // The record is hidden, so the browser never paints its tens of megabytes
  // of text; the dumped document still holds it.
  writeFileSync(page, `<!doctype html><pre id="out" hidden></pre><script>
    try {
      const PHOTO = ${JSON.stringify(PHOTO)}, PAIR = ${JSON.stringify(PAIR)};
      out.textContent = JSON.stringify({rows:(${browserCapture})(${input}, ${SIZE}, ${isolate})});
    } catch (error) { out.textContent = JSON.stringify({error:String(error)}); }
    </script>`);
  // A browser that exits early is reported and run again, at most five times.
  let browser;
  for (let attempt = 1; ; attempt++) {
    browser = spawnSync(chrome, [
      "--headless", "--force-device-scale-factor=1", "--no-first-run",
      `--user-data-dir=${join(dir, "profile-" + attempt)}`, "--dump-dom", new URL(`file://${page}`).href,
    ], { encoding: "utf8", timeout: 120_000, maxBuffer: 256 * 1024 * 1024 });
    if (browser.status === 0) break;
    const failure = `browser capture failed: ${browser.error ?? browser.status}\n${browser.stderr.slice(-2000)}`;
    if (attempt === 5) throw Error(failure);
    console.error(`attempt ${attempt}: ${failure}`);
  }
  const encoded = browser.stdout.match(/<pre id="out" hidden="">(.*?)<\/pre>/s)?.[1];
  if (!encoded) throw Error("browser did not publish its pixel record");
  const capture = JSON.parse(encoded.replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&"));
  if (capture.error) throw Error(capture.error);
  if (capture.rows.length !== cases.length) throw Error("browser lost cases");
  const rows = cases.map(({ name, body, seed, p3 }, i) => {
    const [browserName, pixels, edges, shapes, shadows] = capture.rows[i];
    if (browserName !== name) throw Error(`browser case order changed at ${i}`);
    const isolated = (code) => shapes.map(([draw, clip, alpha, fine, exact]) => ({
      lists: record(p3, code, draw, clip ? "clip" : "draw"), alpha, exact,
      fine: fine && { lists: record(p3, code, draw, "shape"), alpha: fine },
    }));
    const shadowed = (code) => shadows.map(([draw, blur, alpha, shape]) => ({
      lists: record(p3, code, draw, "shadow"), blur, alpha, shape,
    }));
    return {
      name, pixels, edges,
      lists: record(p3, body),
      shapes: isolated(body),
      shadows: shadowed(body),
      seed: seed === undefined ? null : { lists: record(p3, seed), shapes: isolated(seed), shadows: shadowed(seed) },
    };
  });
  console.log(JSON.stringify({ size: SIZE, version: VERSION, dashPages: family?.dashPages, rows }));
} finally {
  rmSync(dir, { recursive: true, force: true });
}
