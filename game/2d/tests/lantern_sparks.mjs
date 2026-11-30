import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// The game's encoded frames and presented pixels, against the native reading.
import { cargoArtifact } from '../../scripts/artifact.mjs';
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
const { chromium: choose } = await import('../../../tools/browser/launch.mjs');
import { chromium } from 'playwright-core';
import { NIGHTLY, NIGHTLY_CARGO, NIGHTLY_RUSTC, optimizeWasm, serve } from '../../web/build.mjs';
import { canvasPixels } from '../../web/tests/page.mjs';

const dir = resolve('game/target/particle-page');
const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run(args, extra = {}) {
  const p = Bun.spawn(args, { env: { ...env, ...extra }, stdout: 'inherit', stderr: 'inherit' });
  assert.equal(await p.exited, 0, args.join(' '));
}
await run(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-2d', '--test', 'lantern_sparks'], { PARTICLE_RECORD: dir });
await writeFile(`${dir}/lantern.html`, '<!doctype html><meta charset="utf-8"><style>body{margin:0}canvas{display:block}</style><canvas width="640" height="360"></canvas>');
await writeFile(`${dir}/lantern-check.mjs`, `import { make, decodeReplies } from './page.mjs';
let device, frames;
export async function start(seed = false) {
  globalThis.particleMutation = text => seed ? text.replace(/(@fragment\\s+fn particle_fragment\\([^]*?->\\s*@location\\(0\\)\\s*vec4f\\s*\\{)/, '$1if true { return vec4f(0.0); }') : text;
  const { instance } = await WebAssembly.instantiate(await (await fetch('./lantern.wasm')).arrayBuffer(), {});
  const pins = [41, 50, 64].map(tick => BigInt.asUintN(64, instance.exports.lantern_report(tick)).toString());
  const expectedPins = await (await fetch('./lantern-reports.json')).json();
  if (JSON.stringify(pins) !== JSON.stringify(expectedPins)) throw Error('native and page particle reports differ');
  const at = instance.exports.lantern_frames(), data = new DataView(instance.exports.memory.buffer);
  const packet = new Uint8Array(data.buffer, at + 4, data.getUint32(at, true)).slice();
  const cpu = [];
  for (const tick of [50, 80]) {
    const reading = instance.exports.lantern_prepare(tick), start = performance.now();
    instance.exports.lantern_measure(reading, 10000);
    cpu.push({ tick, frameMs: (performance.now() - start) / 10000 });
  }
  const native = new Uint8Array(await (await fetch('./lantern-frames.bin')).arrayBuffer());
  if (packet.length !== native.length || packet.some((v, i) => v !== native[i])) throw Error('native and page frame bytes differ');
  const words = new DataView(packet.buffer); frames = [];
  for (let p = 0; p < packet.length;) { const n = words.getUint32(p, true); frames.push(packet.slice(p + 4, p + 4 + n)); p += 4 + n; }
  device = await make(document.querySelector('canvas'));
  await submit(new Uint8Array(await (await fetch('./lantern-target.bin')).arrayBuffer()), 1, false);
  return { frames: frames.length, bytes: packet.length, cpu, reportPins: pins };
}
async function submit(bytes, id, read) {
  device.submit(BigInt(id), bytes);
  const deadline = performance.now() + 60000;
  let pixels, committed = false;
  while (performance.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 0));
    for (const { body: b } of decodeReplies(device.poll())) {
      if (b.name === 'Fault' || b.name === 'Refused') throw Error(JSON.stringify(b));
      if (b.name === 'Readback') pixels = [...b.bytes];
      if (b.name === 'Committed') committed = true;
    }
    if (committed && (!read || pixels)) return pixels;
  }
  throw Error('device watchdog');
}
export async function draw(i) { return submit(frames[i], i + 2, true); }
`);
function pixels(actual, expected, mask) {
  assert.equal(actual.length, expected.length);
  let bad = 0, count = 0;
  for (let i = 0; i < expected.length; i += 4) {
    if (mask && !mask[i / 4]) continue;
    count++;
    if ([0, 1, 2].some(c => Math.abs(actual[i + c] - expected[i + c]) > 3)) bad++;
  }
  assert(bad <= count * 0.01, `${bad} pixels exceed three levels; band is one percent`);
  return bad;
}
const server = serve(0, dir), selected = choose({ needs: ['gpu'] });
assert(!selected.unavailable, selected.unavailable);
const browser = await chromium.launch({ executablePath: selected.executable, headless: false, args: ['--enable-unsafe-webgpu'] });
try {
  for (const nightly of [false, true]) {
    const target = resolve(`game/target/lantern-${nightly ? 'nightly' : 'stable'}`);
    const path = await cargoArtifact(['build', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-2d', '--example', 'lantern_sparks_wasm', '--release', '--target', 'wasm32-unknown-unknown', ...(nightly ? NIGHTLY_CARGO : [])],
      { name: 'lantern_sparks_wasm', kind: 'example', extension: 'wasm' },
      { env: { CARGO_TARGET_DIR: target, ...(nightly ? { RUSTUP_TOOLCHAIN: NIGHTLY, CARGO_ENCODED_RUSTFLAGS: NIGHTLY_RUSTC.join('\x1f') } : {}) } });
    await writeFile(`${dir}/lantern.wasm`, await optimizeWasm(path, false));
    const page = await browser.newPage({ viewport: { width: 640, height: 360 }, deviceScaleFactor: 1 });
    try {
      await page.goto(`http://127.0.0.1:${server.port}/lantern.html`);
      const frames = await page.evaluate(async () => (await import('./lantern-check.mjs')).start());
      const misses = [];
      for (let i = 0; i < 6; i++) {
        const got = await page.evaluate(async i => (await import('./lantern-check.mjs')).draw(i), i);
        const reference = await readFile(`${dir}/lantern-${i}.rgba`);
        const mask = await readFile(`${dir}/lantern-${i}.mask`);
        const readback = pixels(got, reference);
        const sparks = pixels(got, reference, mask);
        const shown = await canvasPixels(page, { x: 0, y: 0, width: 640, height: 360 });
        misses.push({ readback, sparks, sparkPixels: mask.reduce((a, b) => a + b, 0), presented: pixels(shown.pixels, reference), presentedSparks: pixels(shown.pixels, reference, mask) });
        if (i === 3 && process.env.PARTICLE_EVIDENCE) await page.locator('canvas').screenshot({ path: `${process.env.PARTICLE_EVIDENCE}/lantern-sparks-${nightly ? 'nightly' : 'stable'}.png` });
      }
      const reference = await readFile(`${dir}/lantern-3.rgba`);
      await page.reload();
      await page.evaluate(async () => (await import('./lantern-check.mjs')).start(true));
      let missing;
      for (let i = 0; i <= 3; i++) missing = await page.evaluate(async i => (await import('./lantern-check.mjs')).draw(i), i);
      const mask = await readFile(`${dir}/lantern-3.mask`);
      assert(mask.some(v => v !== 0), 'the spark region is empty');
      const transparentWholeFrameMisses = pixels(missing, reference);
      assert.throws(() => pixels(missing, reference, mask), /band/, 'transparent particle fragments escaped the spark comparison');
      console.log(JSON.stringify({ lanternSparks: 'PASS', toolchain: nightly ? NIGHTLY : 'stable', ...frames, misses, transparentWholeFrameMisses, transparentParticles: 'refused' }));
    } finally { await page.close(); }
  }
} finally { await browser.close(); server.stop(true); }
