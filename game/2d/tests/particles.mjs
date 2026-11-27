// The installed particle evaluator, read back against Rust in a WebGPU page.
import assert from 'node:assert/strict';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { chromium as choose } from '../../../tools/browser/launch.mjs';
import { chromium } from 'playwright-core';
import { optimizeWasm } from '../../scripts/optimizer.mjs';
import { brotliCompressSync } from 'node:zlib';
import { ledger, stripNames } from '../../web/build-ledger.mjs';

const dir = resolve('game/target/particle-page');
const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run(args, more = {}) {
  const p = Bun.spawn(args, { env: { ...env, ...more }, stdout: 'inherit', stderr: 'inherit' });
  assert.equal(await p.exited, 0, args.join(' '));
}
await mkdir(`${dir}/shared`, { recursive: true });
await run(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-2d', '--test', 'particle_readback', 'shader_means_the_table_on_device'], { PARTICLE_RECORD: dir });
const ringTarget = resolve('gpu/target/ring-development');
await run(['cargo', 'build', '--manifest-path', 'gpu/Cargo.toml', '-p', 'exact-gpu-ring-fixture', '--release', '--target', 'wasm32-unknown-unknown', '--locked'], { CARGO_TARGET_DIR: ringTarget, CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: 'true' });
await copyFile(`${ringTarget}/wasm32-unknown-unknown/release/exact_gpu_ring_fixture.wasm`, `${dir}/fixture.wasm`);
for (const file of ['command-reader.mjs', 'reply-schema.mjs', 'page.mjs']) await copyFile(`gpu/ring/${file}`, `${dir}/${file}`);
await copyFile('gpu/web/shared/replies.mjs', `${dir}/shared/replies.mjs`);
const build = ['cargo', 'build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-2d', '--example', 'particles_wasm', '--target', 'wasm32-unknown-unknown'];
const modulePath = 'game/target/wasm32-unknown-unknown/release/examples/particles_wasm.wasm';
await run(build);
const installed = await optimizeWasm(modulePath, false);
await writeFile(`${dir}/particles.wasm`, installed);
await run(build, { RUSTFLAGS: '--cfg exact_particles_unused' });
const absent = await optimizeWasm(modulePath, false);
for (const [name, module] of [['installed', installed], ['absent', absent]]) {
  const accounting = ledger(module), shipped = stripNames(module);
  await writeFile(`${dir}/${name}-ledger.json`, JSON.stringify(accounting));
  console.log(JSON.stringify({ name, raw: shipped.length, brotli: brotliCompressSync(shipped).length, rows: accounting.rows }));
}
function unused(module) {
  assert(!module.includes(Buffer.from('time: vec4u')), 'unused displayed-time writer');
  assert(!ledger(module).functions.some(f => f.name.includes('displayed_tick')), 'unused displayed-time writer');
}
unused(absent);
assert.throws(() => unused(installed), /unused displayed-time writer/);
await run(build, { RUSTFLAGS: '--cfg exact_particles_sparse' });
await writeFile(`${dir}/sparse.wasm`, await optimizeWasm(modulePath, false));
assert(!Buffer.from(absent).includes(Buffer.from('fn fx_slot')), 'a page without the kind retains its shader');
assert(Buffer.from(installed).includes(Buffer.from('fn fx_slot')), 'the installed kind has no particle shader');
console.log(JSON.stringify({ particleModule: { raw: installed.length, brotli: brotliCompressSync(installed).length }, addedByKind: { raw: installed.length - absent.length, brotli: brotliCompressSync(installed).length - brotliCompressSync(absent).length } }));
const ring = await readFile('gpu/ring/ring.mjs', 'utf8');
const seeds = [
  ['', ''],
  ['2146121005u', '2146121007u'],
  ['time.x, time.y, time.z', 'time.x, 0u, time.z'],
  ['(draw >> 16u) < density', 'f32(draw) / 4294967296.0 < f32(density) / 65536.0'],
  ['if length != 0u', 'if false'],
  ['let seconds = ticks / f32(fx_word(e, 4u));', 'let seconds = ticks / f32(fx_word(e, 4u)) * fx_float(g, 10u);'],
  ['fx_frame(fx_word(e, 28u), fx_word(e, 29u), fraction)', '0u'],
  ['* particle.size *', '* (particle.size * 2.0) *'],
];
const marker = 'code:text(c.source)';
assert(ring.includes(marker));
await writeFile(`${dir}/ring.mjs`, ring.replace(marker, `code:globalThis.particleMutation(text(c.source))`));
await writeFile(`${dir}/index.html`, '<!doctype html><meta charset="utf-8"><canvas id="target" width="12" height="64"></canvas>');
await writeFile(`${dir}/check.mjs`, `import { make, decodeReplies } from './page.mjs';
export async function read(caseIndex, seed) {
  globalThis.particleMutation = text => seed[0] ? text.replaceAll(seed[0], seed[1]) : text;
  const binary = new Uint8Array(await (await fetch('./frames.bin')).arrayBuffer());
  const data = new DataView(binary.buffer), frames = [];
  for (let at = 0; at < binary.length;) { const n = data.getUint32(at, true); frames.push(binary.slice(at+4, at+4+n)); at += 4+n; }
  const device = await make(document.querySelector('canvas'));
  let pixels;
  for (let index = 0; index < 2; index++) {
    const id = BigInt(index + 1);
    device.submit(id, frames[caseIndex * 2 + index]);
    const deadline = performance.now() + 60000;
    let committed = false, read = false;
    while (!(committed && (index === 0 || read))) {
      if (performance.now() > deadline) throw Error('device watchdog');
      await new Promise(requestAnimationFrame);
      for (const reply of decodeReplies(device.poll())) {
        if (reply.submission !== id) continue;
        const b = reply.body;
        if (b.name === 'Fault' || b.name === 'Refused') throw Error(JSON.stringify(b));
        if (b.name === 'Committed') committed = true;
        if (b.name === 'Readback') { pixels = [...b.bytes]; read = true; }
      }
    }
  }
  return pixels;
}
export async function measure(slots, sparse) {
  globalThis.particleMutation = text => text;
  const { instance } = await WebAssembly.instantiate(await (await fetch(sparse ? './sparse.wasm' : './particles.wasm')).arrayBuffer(), {});
  const start = performance.now();
  const at = instance.exports.particle_frames(slots, 10000);
  const cpu = (performance.now() - start) / 10000;
  const data = new DataView(instance.exports.memory.buffer), end = at + 4 + data.getUint32(at, true), frames = [];
  for (let p = at + 4; p < end;) { const n = data.getUint32(p, true); frames.push(new Uint8Array(data.buffer, p+4, n).slice()); p += 4+n; }
  const device = await make(document.querySelector('canvas'));
  async function submit(bytes, id) {
    device.submit(BigInt(id), bytes);
    const deadline = performance.now() + 60000;
    while (performance.now() < deadline) {
      await new Promise(requestAnimationFrame);
      for (const reply of decodeReplies(device.poll())) {
        if (reply.submission !== BigInt(id)) continue;
        const b = reply.body;
        if (b.name === 'Fault' || b.name === 'Refused') throw Error(JSON.stringify(b));
        if (b.name === 'Committed') return;
      }
    }
    throw Error('device watchdog');
  }
  await submit(frames[0], 1); await submit(frames[1], 2);
  const gpu = performance.now();
  for (let i = 0; i < 30; i++) await submit(frames[2], i+3);
  return { slots, alive: sparse ? 100 : slots, verticalSync: false, cpuMsIncludingSetup: cpu, submittedFrameMsIncludingAnimationFrame: (performance.now()-gpu)/30, gpuTimestamp: null };
}`);
const expected = JSON.parse(await readFile(`${dir}/expected.json`, 'utf8'));
const float = word => new DataView(Uint32Array.of(word).buffer).getFloat32(0, true);
function compare(bytes, expected) {
  if (expected.quad) {
    assert.equal(bytes.length, 64 * 64 * 4);
    const [left, top, right, bottom] = expected.quad;
    for (let y = 0; y < 64; y++) for (let x = 0; x < 64; x++) {
      const pixel = bytes.slice((y * 64 + x) * 4, (y * 64 + x + 1) * 4);
      assert.equal(pixel.join(',') === '255,0,0,255', left <= x && x < right && top <= y && y < bottom, `quad corners at ${x},${y}`);
    }
    return;
  }
  assert.equal(bytes.length, expected.words.length * 48);
  const data = new DataView(Uint8Array.from(bytes).buffer);
  for (const [slot, want] of expected.words.entries()) {
    const got = Array.from({ length: 12 }, (_, i) => data.getUint32(slot * 48 + i * 4, true));
    assert.equal(got[0], want[0], `slot ${slot} admission`);
    if (!want[0]) continue;
    assert.deepEqual(got.slice(1, 3), want.slice(1, 3), `slot ${slot} birth/frame`);
    for (const i of [3, 4, 5, 6, 8, 9, 10, 11]) {
      const a = float(got[i]), b = float(want[i]);
      const bound = i >= 4 && i <= 6 ? expected.reach / 1024 : (i === 3 ? Math.abs(b) : Math.max(Math.abs(b), 1)) / 256;
      assert(Number.isFinite(a) && Math.abs(a - b) <= bound, `slot ${slot} float ${i}: ${a} vs ${b}`);
    }
    for (let c = 0; c < 4; c++) assert(Math.abs(((got[7] >>> (c * 8)) & 255) - ((want[7] >>> (c * 8)) & 255)) <= 1, `slot ${slot} colour`);
  }
}
const server = Bun.serve({ port: 0, hostname: '127.0.0.1', fetch(request) {
  const path = new URL(request.url).pathname;
  if (path === '/favicon.ico') return new Response(null, { status: 204 });
  const file = resolve(dir, '.' + (path === '/' ? '/index.html' : path));
  if (!file.startsWith(dir + '/')) return new Response('', { status: 404 });
  return new Response(Bun.file(file));
} });
const selected = choose({ needs: ['gpu'] });
assert(!selected.unavailable, selected.unavailable);
const browser = await chromium.launch({ executablePath: selected.executable, headless: true, args: ['--enable-unsafe-webgpu', '--disable-gpu-vsync', '--disable-frame-rate-limit'] });
try {
  for (const [seed, mutation] of seeds.entries()) {
    let refused;
    for (let c = 0; c < expected.length; c++) {
      const page = await browser.newPage();
      try {
        await page.goto(`http://127.0.0.1:${server.port}/`);
        const bytes = await page.evaluate(async ({ c, mutation }) => (await import('./check.mjs')).read(c, mutation), { c, mutation });
        try { compare(bytes, expected[c]); } catch (error) { refused = error.message; break; }
      } finally { await page.close(); }
    }
    if (seed === 0) { assert(!refused, refused); console.log(JSON.stringify({ particles: 'PASS', cases: expected.length, chromium: browser.version() })); }
    else { assert(refused, `seed ${seed} escaped the comparator`); console.log(JSON.stringify({ seed, refused })); }
  }
  for (const [slots, sparse] of [[2880, false], [16384, false], [16384, true]]) {
    const page = await browser.newPage();
    try {
      await page.goto(`http://127.0.0.1:${server.port}/`);
      console.log(JSON.stringify(await page.evaluate(async ({ slots, sparse }) => (await import('./check.mjs')).measure(slots, sparse), { slots, sparse })));
    } finally { await page.close(); }
  }
} finally { await browser.close(); server.stop(true); }
