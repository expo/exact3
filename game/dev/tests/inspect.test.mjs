// Unit, W1 seeded, and end-to-end seam checks for `./game inspect` (`game/dev/inspect.mjs`).
import { afterAll, test } from 'bun:test';
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { deflateSync } from 'node:zlib';
import { analyzeImage, binaryName, decodePng, formatReport, inspect, parseInspectArgs, verifyLookReport } from '../inspect.mjs';
import { Refusal } from '../line.mjs';
import { scratch } from './games.mjs';

const root = scratch('inspect');
afterAll(root.remove);

function crc32(bytes) {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    c ^= bytes[i];
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (~c) >>> 0;
}

function pngChunk(type, data) {
  const out = new Uint8Array(12 + data.length);
  const dv = new DataView(out.buffer);
  dv.setUint32(0, data.length, false);
  for (let i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
  out.set(data, 8);
  dv.setUint32(8 + data.length, crc32(out.subarray(4, 8 + data.length)), false);
  return out;
}

function paethRef(a, b, c) {
  const p = a + b - c;
  const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

/** Encodes RGBA or RGB pixels into a PNG using the requested per-row filter and optional deflate compression. */
function encodePng(pixels, width, height, { colorType = 6, filter = 0, stored = false } = {}) {
  const bpp = colorType === 6 ? 4 : 3;
  const stride = width * bpp;
  const raw = new Uint8Array(height * (stride + 1));
  for (let y = 0; y < height; y++) {
    const f = Array.isArray(filter) ? filter[y % filter.length] : filter;
    raw[y * (stride + 1)] = f;
    for (let x = 0; x < stride; x++) {
      const cur = pixels[y * stride + x];
      const a = x >= bpp ? pixels[y * stride + x - bpp] : 0;
      const b = y > 0 ? pixels[(y - 1) * stride + x] : 0;
      const c = x >= bpp && y > 0 ? pixels[(y - 1) * stride + x - bpp] : 0;
      let enc;
      if (f === 0) enc = cur;
      else if (f === 1) enc = (cur - a) & 0xff;
      else if (f === 2) enc = (cur - b) & 0xff;
      else if (f === 3) enc = (cur - ((a + b) >> 1)) & 0xff;
      else enc = (cur - paethRef(a, b, c)) & 0xff;
      raw[y * (stride + 1) + 1 + x] = enc;
    }
  }
  let zlib;
  if (stored) {
    // Matches `game/native/src/held.rs::png` stored zlib blocks.
    const out = [0x78, 0x01];
    for (let off = 0; off < raw.length; off += 65535) {
      const end = Math.min(raw.length, off + 65535);
      const len = end - off;
      out.push(end === raw.length ? 1 : 0);
      out.push(len & 0xff, (len >> 8) & 0xff, (~len) & 0xff, ((~len) >> 8) & 0xff);
      for (let i = off; i < end; i++) out.push(raw[i]);
    }
    let a = 1, b = 0;
    for (let i = 0; i < raw.length; i++) { a = (a + raw[i]) % 65521; b = (b + a) % 65521; }
    const adler = ((b << 16) | a) >>> 0;
    out.push((adler >>> 24) & 0xff, (adler >>> 16) & 0xff, (adler >>> 8) & 0xff, adler & 0xff);
    zlib = new Uint8Array(out);
  } else {
    zlib = new Uint8Array(deflateSync(raw));
  }
  const ihdr = new Uint8Array(13);
  const dv = new DataView(ihdr.buffer);
  dv.setUint32(0, width, false);
  dv.setUint32(4, height, false);
  ihdr[8] = 8;
  ihdr[9] = colorType;
  const sig = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]);
  const chunks = [sig, pngChunk('IHDR', ihdr), pngChunk('IDAT', zlib), pngChunk('IEND', new Uint8Array(0))];
  const total = chunks.reduce((s, ch) => s + ch.length, 0);
  const png = new Uint8Array(total);
  let at = 0;
  for (const ch of chunks) { png.set(ch, at); at += ch.length; }
  return png;
}

function makeRichRgba(width, height, shift = 0) {
  const rgba = new Uint8Array(width * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const o = (y * width + x) * 4;
      rgba[o] = (20 + Math.floor((x * 200) / width) + shift) & 0xff;
      rgba[o + 1] = (40 + Math.floor((y * 160) / height)) & 0xff;
      rgba[o + 2] = (70 + Math.floor(((x + y) * 90) / (width + height))) & 0xff;
      rgba[o + 3] = 255;
    }
  }
  return rgba;
}

test('decodePng round-trips stored blocks, deflate, RGB/RGBA, and all five PNG filters', () => {
  const w = 13, h = 10;
  const rgba = makeRichRgba(w, h);
  const storedPng = encodePng(rgba, w, h, { stored: true, filter: 0 });
  const decStored = decodePng(storedPng);
  assert.equal(decStored.width, w);
  assert.equal(decStored.height, h);
  assert.deepEqual(decStored.rgba, rgba);

  const filteredPng = encodePng(rgba, w, h, { stored: false, filter: [0, 1, 2, 3, 4] });
  assert.deepEqual(decodePng(filteredPng).rgba, rgba);

  const rgb = new Uint8Array(w * h * 3);
  for (let i = 0; i < w * h; i++) {
    rgb[i * 3] = rgba[i * 4];
    rgb[i * 3 + 1] = rgba[i * 4 + 1];
    rgb[i * 3 + 2] = rgba[i * 4 + 2];
  }
  const rgbPng = encodePng(rgb, w, h, { colorType: 2, filter: 4 });
  assert.deepEqual(decodePng(rgbPng).rgba, rgba);

  assert.throws(() => decodePng(new Uint8Array([1, 2, 3, 4])), /not a valid PNG/);
  assert.throws(() => decodePng(storedPng.subarray(0, 25)), /not a valid PNG|truncated/);
});

test('analyzeImage computes objective metrics and flags unambiguous visual failures', () => {
  const w = 16, h = 16;
  const rich1 = makeRichRgba(w, h, 0);
  const rich2 = makeRichRgba(w, h, 24);
  const ok1 = analyzeImage(rich1, w, h);
  assert.deepEqual(ok1.warnings, []);
  assert(ok1.contrast > 80 && ok1.dominant_color_pct < 25 && ok1.mean_saturation > 0.2);

  // Idle identical frame without --input does NOT trigger a false warning.
  const idle = analyzeImage(rich1, w, h, { prevRgba: rich1, hadInput: false });
  assert.equal(idle.changed_pct, 0);
  assert.deepEqual(idle.warnings, []);

  // Identical frame WITH --input flags input_had_no_effect.
  const stuck = analyzeImage(rich1, w, h, { prevRgba: rich1, hadInput: true });
  assert.deepEqual(stuck.warnings, ['input_had_no_effect']);

  // Changed frame WITH --input clears warnings and reports exact delta.
  const moved = analyzeImage(rich2, w, h, { prevRgba: rich1, hadInput: true });
  assert.deepEqual(moved.warnings, []);
  assert(moved.changed_pct > 95);

  // Pitch-black render flags both blank_or_uniform and too_dark.
  const black = new Uint8Array(w * h * 4);
  for (let i = 3; i < black.length; i += 4) black[i] = 255;
  const darkStats = analyzeImage(black, w, h);
  assert(darkStats.warnings.includes('too_dark'));
  assert(darkStats.warnings.includes('blank_or_uniform'));
  assert.equal(darkStats.crushed_black_pct, 100);

  // Flat mid-gray flags blank_or_uniform only.
  const flat = new Uint8Array(w * h * 4).fill(128);
  for (let i = 3; i < flat.length; i += 4) flat[i] = 255;
  assert.deepEqual(analyzeImage(flat, w, h).warnings, ['blank_or_uniform']);

  // Overexposed half-white frame flags clipped_exposure.
  const blown = makeRichRgba(w, h);
  for (let i = 0; i < (w * h) / 2; i++) {
    blown[i * 4] = blown[i * 4 + 1] = blown[i * 4 + 2] = 255;
  }
  const clippedStats = analyzeImage(blown, w, h);
  assert(clippedStats.warnings.includes('clipped_exposure'));
  assert.equal(clippedStats.clipped_white_pct, 50);

  // W1 seeded check: removing the clipped_exposure detector would miss a blown-out frame.
  const brokenAnalyze = (rgba) => {
    const m = analyzeImage(rgba, w, h);
    return { ...m, warnings: m.warnings.filter(x => x !== 'clipped_exposure') };
  };
  assert(!brokenAnalyze(blown).warnings.includes('clipped_exposure'));
});

test('parseInspectArgs resolves defaults, scripts, explicit shots, and refuses malformed options', () => {
  const dir = join(root.dir, 'parse-game');
  mkdirSync(join(dir, 'inspect'), { recursive: true });
  const orbit = join(dir, 'inspect', 'orbit.script');
  writeFileSync(orbit, '1 key KeyD down\n10 key KeyD up\n');

  // Defaults discover `inspect/*.script`.
  const def = parseInspectArgs([], dir);
  assert.deepEqual(def.shots, [
    { name: 'start', ticks: 1, input: null },
    { name: 'settled', ticks: 45, input: null },
    { name: 'orbit', ticks: 45, input: orbit },
  ]);
  assert.equal(def.out, join(dir, 'target', 'inspect'));

  // Explicit --ticks and --input skip auto-discovered inspect/*.script.
  const custom = parseInspectArgs(['--ticks', '5,90', '--input', 'inspect/orbit.script', '--size', '640x360', '--scale', '2', '--json'], dir);
  assert.deepEqual(custom.shots, [
    { name: 't5', ticks: 5, input: null },
    { name: 't90', ticks: 90, input: orbit },
  ]);
  assert.equal(custom.size, '640x360');
  assert.equal(custom.scale, '2');
  assert.equal(custom.json, true);

  // Repeatable --shot overrides --ticks.
  const shots = parseInspectArgs(['--shot', 'hero:30', '--shot', 'turned:60:inspect/orbit.script'], dir);
  assert.deepEqual(shots.shots, [
    { name: 'hero', ticks: 30, input: null },
    { name: 'turned', ticks: 60, input: orbit },
  ]);

  // Refusals always name a fix.
  for (const bad of [
    ['--nope'],
    ['--ticks', 'abc'],
    ['--size', 'not-a-size'],
    ['--scale', '0'],
    ['--input', 'missing.script'],
    ['--shot', 'bad/name:10'],
    ['--shot', 'onlyname'],
    ['--report', '--shot', 'hero:1', '--shot', 'hero:45'],
    ['--report', '--shot', 'hero:1', '--shot', 'Hero:45'],
    ['--ticks', '1,01'],
  ]) {
    assert.throws(() => parseInspectArgs(bad, dir), err => err instanceof Refusal && /; fix: \S/.test(err.message), bad.join(' '));
  }
});

test('inspect builds once, captures multiple shots, writes report.json, and refuses missing binary or PNG', async () => {
  const dir = join(root.dir, 'run-game');
  mkdirSync(join(dir, 'src'), { recursive: true });
  writeFileSync(join(dir, 'src', 'main.rs'), 'fn main() {}\n');
  const scriptPath = join(dir, 'move.script');
  writeFileSync(scriptPath, '1 key Space down\n');

  const game = { dir, name: 'demo-game', own: false, manifest: { package: { name: 'demo-game' } } };
  assert.equal(binaryName(game), 'demo-game');

  const builds = [], calls = [], printed = [];
  const report = await inspect(
    game,
    ['--shot', 'hero:1', '--shot', 'moved:45:move.script', '--size', '320x180'],
    {
      buildBin: async (_g, binName) => {
        builds.push(binName);
        return '/fake/demo-game';
      },
      runShot: async (exe, args) => {
        calls.push([exe, ...args]);
        const outPng = args[args.indexOf('--screenshot') + 1];
        const shift = args.includes('--input') ? 32 : 0;
        writeFileSync(outPng, encodePng(makeRichRgba(16, 12, shift), 16, 12, { stored: true }));
        return { hash: shift ? '0123456789abcdef' : 'fedcba9876543210' };
      },
      print: line => printed.push(line),
    },
  );

  assert.deepEqual(builds, ['demo-game'], 'native binary builds exactly once across all shots');
  assert.equal(calls.length, 2);
  assert(calls[0].includes('--held') && calls[0].includes('--size') && calls[0].includes('320x180'));
  assert(calls[1].includes('--input') && calls[1].includes(scriptPath));
  assert.equal(report.shots.length, 2);
  assert(!calls[0].includes('--report') && !('render_workload' in report.shots[0]));
  assert.equal(report.shots[0].metrics.changed_pct, null);
  assert(report.shots[1].metrics.changed_pct > 90);
  assert.deepEqual(report.shots[1].metrics.warnings, []);
  assert(existsSync(report.reportPath));
  const onDisk = JSON.parse(readFileSync(report.reportPath, 'utf8'));
  assert.equal(onDisk.shots[1].hash, '0123456789abcdef');
  assert.match(printed[0], /inspect: demo-game \(2 shots/);
  assert.match(formatReport(report, dir), /moved \(t=45\):.*delta=/);

  // Refuses when no native binary is present.
  const libOnly = { dir: join(root.dir, 'lib-only'), name: 'lib-only', own: false, manifest: {} };
  mkdirSync(libOnly.dir, { recursive: true });
  assert.throws(() => binaryName(libOnly), err => err instanceof Refusal && /no native binary/.test(err.message));

  // Refuses when a shot succeeds without producing its PNG.
  await assert.rejects(
    inspect(game, ['--ticks', '1'], {
      buildBin: async () => '/fake/demo-game',
      runShot: async () => ({ hash: null }),
      print: () => {},
    }),
    err => err instanceof Refusal && /wrote no PNG/.test(err.message),
  );
});

const workload = { render_passes: 3, draws: 7, direct_indices: 90, direct_vertices: 12, indirect_draws: 2 };

/** Exact `game/native/src/held.rs::json` payload shape. */
function makeHeldJson({
  tick = 1,
  hash = '0123456789abcdef',
  pixels = [16, 12],
  phase = 1,
  view_id = 0,
  seen = [
    { producer: 'solids', owner: 'entity:0:1', part: 0, screen_bounds: [2, 2, 10, 10], on_screen: true },
    { producer: 'sprites', owner: 'instance:4294967295:4294967295:hud', part: 0, screen_bounds: [-20, -20, -5, -5], on_screen: false },
  ],
  total_entries = seen.length,
  truncated = false,
  render_workload = workload,
} = {}) {
  return JSON.stringify({
    tick,
    hash,
    pixels,
    phase,
    view_id,
    total_entries,
    truncated,
    render_workload,
    seen,
    frames: [{ tick, phase, digest: 'aaaaaaaaaaaaaaaa' }],
    colours: [{ rgba: [20, 40, 70, 255], drawn: pixels[0] * pixels[1] }],
    records: seen.map(s => ({ rect: s.screen_bounds, rgba: [255, 255, 255, 255], depth: 0.5 })),
  });
}

test('inspect --report fuses real held::json output on the same invocation and removes stale reports', async () => {
  const dir = join(root.dir, 'report-game');
  const outDir = join(dir, 'out');
  mkdirSync(join(dir, 'src'), { recursive: true });
  mkdirSync(outDir, { recursive: true });
  writeFileSync(join(dir, 'src', 'main.rs'), 'fn main() {}\n');
  const game = { dir, name: 'report-game', own: false, manifest: { package: { name: 'report-game' } } };

  // Pre-seed a stale report file with matching dimensions & wrong tick; inspect must delete it before spawning.
  const finalReportPath = join(outDir, 'hero.report.json');
  writeFileSync(finalReportPath, makeHeldJson({ tick: 99, hash: 'deadbeefdeadbeef' }));

  const parsed = parseInspectArgs(['--shot', 'hero:1', '--report', '--out', outDir], dir);
  assert.equal(parsed.report, true);

  const seenArgs = [];
  let staleExistedDuringRun = true;
  let printed;
  const workloads = [workload, { ...workload, draws: 3, direct_vertices: 6, indirect_draws: 0 }];
  const images = [0, 32].map(shift => encodePng(makeRichRgba(16, 12, shift), 16, 12, { stored: true }));
  const result = await inspect(game, ['--shot', 'hero:1', '--shot', 'moved:45', '--report', '--json', '--out', outDir], {
    buildBin: async () => '/fake/report-game',
    runShot: async (_exe, args) => {
      const i = seenArgs.length;
      seenArgs.push(args);
      if (!i) staleExistedDuringRun = existsSync(finalReportPath);
      const outPng = args[args.indexOf('--screenshot') + 1];
      const outJson = args[args.indexOf('--report') + 1];
      assert.notEqual(outJson, join(outDir, ['hero', 'moved'][i] + '.report.json'));
      writeFileSync(outPng, images[i]);
      writeFileSync(outJson, makeHeldJson({ tick: [1, 45][i], render_workload: workloads[i] }));
      return { hash: '0123456789abcdef' };
    },
    print: line => { printed = line; },
  });

  assert.equal(staleExistedDuringRun, false, 'preexisting stale report must be removed before native run');
  assert.equal(seenArgs.length, 2, 'one held invocation per shot');
  for (const [i, args] of seenArgs.entries()) {
    assert(args.includes('--screenshot') && args.includes('--report') && args.includes('--hash'));
    const shot = result.shots[i];
    assert.deepEqual(new Uint8Array(readFileSync(shot.png)), images[i]);
    assert.deepEqual(JSON.parse(readFileSync(shot.look_report.path, 'utf8')).render_workload, workloads[i]);
  }
  assert(existsSync(finalReportPath), 'verified report must be atomically promoted to <shot>.report.json');
  const shot = result.shots[0];
  assert.deepEqual(shot.metrics.warnings, []);
  assert.deepEqual(shot.look_report, {
    path: finalReportPath,
    tick: 1,
    phase: 1,
    view_id: 0,
    hash: '0123456789abcdef',
    total_entries: 2,
    on_screen_entries: 1,
    off_screen_entries: 1,
    truncated: false,
    producers: { solids: 1, sprites: 1 },
  });
  assert.match(formatReport(result, dir), /looks=1\/2/);
  for (const text of [printed, readFileSync(result.reportPath, 'utf8')]) {
    assert.deepEqual(JSON.parse(text).shots.map(s => s.render_workload), workloads);
  }
  assert.match(formatReport(result, dir), /render passes=3 draws=7 direct indices=90 nonindexed vertices=12 indirect draws=2 \(inputs unknown\)/);
});

test('inspect --report emits no_on_screen_looks warning and refuses mismatched pixels, tick, hash, missing, or malformed JSON', async () => {
  const dir = join(root.dir, 'report-refusals');
  mkdirSync(join(dir, 'src'), { recursive: true });
  writeFileSync(join(dir, 'src', 'main.rs'), 'fn main() {}\n');
  const game = { dir, name: 'report-refusals', own: false, manifest: { package: { name: 'report-refusals' } } };

  // 1. All looks off-screen emits `no_on_screen_looks` warning.
  const offOut = join(dir, 'offscreen');
  const offReport = await inspect(game, ['--shot', 'off:5', '--report', '--out', offOut], {
    buildBin: async () => '/fake/bin',
    runShot: async (_exe, args) => {
      writeFileSync(args[args.indexOf('--screenshot') + 1], encodePng(makeRichRgba(16, 12), 16, 12));
      writeFileSync(
        args[args.indexOf('--report') + 1],
        makeHeldJson({
          tick: 5,
          hash: '1111222233334444',
          pixels: [16, 12],
          seen: [
            { producer: 'solids', owner: 'entity:1:0', part: 0, screen_bounds: [100, 100, 120, 120], on_screen: false },
          ],
        }),
      );
      return { hash: '1111222233334444' };
    },
    print: () => {},
  });
  assert(offReport.shots[0].metrics.warnings.includes('no_on_screen_looks'));

  // Helper for seeded fail-closed refusal cases.
  const expectRefusal = async (label, outName, writeReport, pattern, returnedHash = '1111222233334444') => {
    const out = join(dir, outName);
    mkdirSync(out, { recursive: true });
    // Pre-seed a valid-looking old report file to prove it is removed and never silently reused.
    const finalFile = join(out, 's.report.json');
    writeFileSync(finalFile, makeHeldJson({ tick: 5, hash: returnedHash, pixels: [16, 12] }));
    await assert.rejects(
      inspect(game, ['--shot', 's:5', '--report', '--out', out], {
        buildBin: async () => '/fake/bin',
        runShot: async (_exe, args) => {
          writeFileSync(args[args.indexOf('--screenshot') + 1], encodePng(makeRichRgba(16, 12), 16, 12));
          writeReport(args[args.indexOf('--report') + 1]);
          return { hash: returnedHash };
        },
        print: () => {},
      }),
      err => err instanceof Refusal && pattern.test(err.message) && /; fix: \S/.test(err.message),
      label,
    );
    assert.equal(existsSync(finalFile), false, `${label}: final report must not exist after refusal`);
  };

  // 2. Mismatched pixels (report says 32x24, PNG is 16x12).
  await expectRefusal(
    'mismatched pixels',
    'bad-pixels',
    p => writeFileSync(p, makeHeldJson({ tick: 5, hash: '1111222233334444', pixels: [32, 24] })),
    /pixels \[32x24\] disagree with PNG \[16x12\]/,
  );

  // 3. Stale-but-valid JSON with matching dimensions & hash but wrong tick.
  await expectRefusal(
    'wrong tick',
    'bad-tick',
    p => writeFileSync(p, makeHeldJson({ tick: 4, hash: '1111222233334444', pixels: [16, 12] })),
    /report tick 4 does not match requested tick 5/,
  );

  // 4. Wrong hash with matching tick and pixels!
  await expectRefusal(
    'wrong hash',
    'bad-hash',
    p => writeFileSync(p, makeHeldJson({ tick: 5, hash: 'abcdef0123456789', pixels: [16, 12] })),
    /report hash abcdef0123456789 disagrees with invocation --hash 1111222233334444/,
  );

  // 5. Missing JSON (native shot wrote no report; stale file was already deleted).
  await expectRefusal('missing json', 'missing-json', () => {}, /wrote no report JSON/);

  // 6. Malformed JSON.
  await expectRefusal('malformed json', 'malformed-json', p => writeFileSync(p, '{not valid json'), /malformed report JSON/);

  await expectRefusal('missing workload', 'missing-workload', p => writeFileSync(p, makeHeldJson({
    tick: 5, hash: '1111222233334444', render_workload: null,
  })), /render_workload/);
  for (const [field, value] of Object.entries({
    render_passes: undefined, draws: -1, direct_indices: 2 ** 53, direct_vertices: 0.5, indirect_draws: 8,
  })) {
    await expectRefusal(field, field, p => writeFileSync(p, makeHeldJson({
      tick: 5, hash: '1111222233334444', render_workload: { ...workload, [field]: value },
    })), /render_workload/);
  }

  // A fresh report alone cannot identify an old PNG of the right dimensions.
  const stale = join(dir, 'stale');
  mkdirSync(stale);
  writeFileSync(join(stale, 's.png'), encodePng(makeRichRgba(16, 12), 16, 12));
  await assert.rejects(inspect(game, ['--shot', 's:1', '--report', '--out', stale], {
    buildBin: async () => '/fake/bin',
    runShot: async (_exe, args) => {
      writeFileSync(args[args.indexOf('--report') + 1], makeHeldJson());
      return { hash: '0123456789abcdef' };
    },
    print: () => {},
  }), /wrote no PNG/);

  // Direct unit check on verifyLookReport for non-finite phase & missing --hash.
  assert.throws(
    () => verifyLookReport(makeHeldJson({ tick: 5, phase: 2.0 }), { width: 16, height: 12, tick: 5, hash: '0123456789abcdef' }),
    err => err instanceof Refusal && /phase/.test(err.message),
  );
  assert.throws(
    () => verifyLookReport(makeHeldJson({ tick: 5 }), { width: 16, height: 12, tick: 5, hash: null }),
    err => err instanceof Refusal && /no valid --hash/.test(err.message),
  );
});

test('inspect locates sparse RGB changes even when the percentage rounds to zero', () => {
  const w = 100, h = 70;
  const baseline = new Uint8Array(w * h * 4);
  const frame = baseline.slice();
  frame[3] = 255; // Alpha alone is invisible in the presented RGB.
  frame[0] = 1; // Below the two-level noise floor.
  const compare = () => analyzeImage(frame, w, h, { prevRgba: baseline, hadInput: true });
  assert.equal(analyzeImage(frame, w, h).changed_pixels, null);
  assert.equal(compare().changed_pixels, 0);
  assert.equal(compare().changed_bounds, null);
  frame[4 * (w * 3 + 9) + 2] = 2;
  frame[4 * (w * h - 1)] = 255;
  const changed = compare();
  assert.equal(changed.changed_pct, 0);
  assert.equal(changed.changed_pixels, 2);
  assert.deepEqual(changed.changed_bounds, [9, 3, w, h]);
  assert(!changed.warnings.includes('input_had_no_effect'));
});

test('inspect selects an example explicitly and rejects an ambiguous target', () => {
  const args = parseInspectArgs(['--example', 'dusk'], root.dir);
  assert.equal(args.example, 'dusk');
  assert.throws(() => parseInspectArgs(['--bin', 'greybox', '--example', 'dusk'], root.dir), Refusal);
});

test('inspect renders playtest saves without advancing and refuses a different world', async () => {
  const dir = join(root.dir, 'recorded');
  mkdirSync(dir, { recursive: true });
  const game = { dir, name: 'field', own: false };
  const file = join(dir, 'steps.jsonl');
  const hash = '0123456789abcdef';
  const data = { world_hash: '0x' + hash, save_b64: 'AQID', bytes: 3 };
  const reply = data => JSON.stringify({ ok: true, tick: '86', data });
  writeFileSync(file, [reply({ accepted: true }), reply(data), reply(data)].join('\n'));
  const args = ['--example', 'dusk', '--playtest', file];
  const paths = [];
  let rendered = hash;
  const run = () => inspect(game, args, {
    print: () => {},
    buildBin: async (_game, name, _env, target) => {
      assert.deepEqual([target, name], ['--example', 'dusk']);
      return '/fake/dusk';
    },
    runShot: async (_exe, args) => {
      const value = key => args[args.indexOf(key) + 1];
      assert.equal(value('--ticks'), '0');
      paths.push(value('--load'));
      assert.deepEqual([...readFileSync(value('--load'))], [1, 2, 3]);
      writeFileSync(value('--screenshot'), encodePng(makeRichRgba(16, 12), 16, 12));
      writeFileSync(value('--report'), makeHeldJson({ tick: 86, hash: rendered }));
      return { hash: rendered };
    },
  });
  const result = await run();
  assert.deepEqual(result.shots.map(s => s.ticks), [86, 86]);
  assert.notEqual(result.shots[0].png, result.shots[1].png);
  for (const shot of result.shots) {
    assert.deepEqual(shot.render_workload, workload);
    assert(!('save' in shot) && !('expected' in shot));
  }
  assert(!JSON.stringify(result).includes(data.save_b64));
  rendered = '1111222233334444'; // A self-consistent native report for the wrong world.
  await assert.rejects(run(), err => err instanceof Refusal && /world hash/.test(err.message));
  assert(!existsSync(result.reportPath));
  assert(paths.every(path => !existsSync(path)));
  assert.throws(() => parseInspectArgs([...args, '--ticks', '10'], dir), Refusal);
  for (const bad of [{}, { ...data, bytes: 4 }, { ...data, world_hash: null }, { ...data, save_b64: 'AQID?' }]) {
    writeFileSync(file, reply(bad));
    assert.throws(() => parseInspectArgs(args, dir), Refusal);
  }
});
