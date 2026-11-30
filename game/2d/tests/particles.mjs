import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// The installed particle evaluator, read back against Rust in a WebGPU page.
import assert from 'node:assert/strict';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
const { chromium: choose } = await import('../../../tools/browser/launch.mjs');
import { chromium } from 'playwright-core';
import { optimizeWasm, sourcePathFlags } from '../../web/build.mjs';
import { execFileSync } from 'node:child_process';
import { brotliCompressSync } from 'node:zlib';
import { ledger, stripNames } from '../../web/build-ledger.mjs';
import { canvasPixels } from '../../web/tests/page.mjs';
import { cargoArtifact } from '../../scripts/artifact.mjs';

const pathFlags = sourcePathFlags(execFileSync('rustc', ['--print', 'sysroot'], { encoding: 'utf8' }).trim());
const dir = resolve('game/target/particle-page');
const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run(args, more = {}) {
  const p = Bun.spawn(args, { env: { ...env, ...more }, stdout: 'inherit', stderr: 'inherit' });
  assert.equal(await p.exited, 0, args.join(' '));
}
await mkdir(`${dir}/shared`, { recursive: true });
await run(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-2d', '--test', 'particle_readback', 'shader_means_the_table_on_device'], { PARTICLE_RECORD: dir });
const ringTarget = resolve('gpu/target/ring-development');
const ringModule = await cargoArtifact(['build', '--manifest-path', 'gpu/Cargo.toml', '-p', 'exact-gpu-ring-fixture', '--release', '--target', 'wasm32-unknown-unknown', '--locked'], { name: 'exact_gpu_ring_fixture', kind: 'cdylib', extension: 'wasm' }, { env: { ...env, CARGO_TARGET_DIR: ringTarget, CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: 'true' } });
await copyFile(ringModule, `${dir}/fixture.wasm`);
for (const file of ['command-reader.mjs', 'reply-schema.mjs', 'page.mjs']) await copyFile(`gpu/ring/${file}`, `${dir}/${file}`);
await copyFile('gpu/web/shared/replies.mjs', `${dir}/shared/replies.mjs`);
const build = ['build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-2d', '--example', 'particles_wasm', '--target', 'wasm32-unknown-unknown'];
// Each reading is of the module Cargo reports for its own build, made with a delivery's source-path remapping.
const buildModule = cfg => cargoArtifact(build, { name: 'particles_wasm', kind: 'example', extension: 'wasm' }, { env: { ...env, CARGO_ENCODED_RUSTFLAGS: [...pathFlags, ...(cfg ? ['--cfg', cfg] : [])].join('\x1f') } });
let modulePath = await buildModule();
const installed = await optimizeWasm(modulePath, false);
await writeFile(`${dir}/particles.wasm`, installed);
modulePath = await buildModule('exact_particles_unused');
const absent = await optimizeWasm(modulePath, false);
const size = module => {
  const shipped = stripNames(module);
  return { raw: shipped.length, brotli: brotliCompressSync(shipped).length };
};
const difference = (a, b) => ({ raw: a.raw - b.raw, brotli: a.brotli - b.brotli });
const kindBytes = difference(size(installed), size(absent));
function ceiling(value, maximum, label, unit = 'raw') {
  assert(value <= maximum, `${label} is ${value} ${unit} bytes; ceiling ${maximum}`);
}
function kind(cost, maximum, label) {
  ceiling(cost.raw, maximum.raw, label);
  ceiling(cost.brotli, maximum.brotli + maximum.allowance, label, 'compressed');
  console.log(JSON.stringify({ kind: label, ...cost, ceiling: maximum }));
}
// Brotli allows measured checkout-path variation because remapped builds can reorder equal-length code and source-location data.
const ceilings = {
  general: { raw: 47_719, brotli: 16_302, allowance: 288 },
  regions: { raw: 50_658, brotli: 17_472, allowance: 239 },
};
const regionExtraCeiling = 1_200, regionExtraAllowance = 49;
for (const [label, maximum] of Object.entries(ceilings)) {
  assert.throws(() => kind({ ...maximum, raw: maximum.raw + 1 }, maximum, label), /raw bytes; ceiling/);
  assert.throws(() => kind({ ...maximum, brotli: maximum.brotli + maximum.allowance + 1 }, maximum, label), /compressed bytes; ceiling/);
  console.log(`PASS ${label} raw one-byte excess and compressed excess beyond allowance refused`);
}
assert.throws(() => ceiling(regionExtraCeiling + regionExtraAllowance + 1, regionExtraCeiling + regionExtraAllowance, 'region overhead', 'compressed'), /compressed bytes; ceiling/);
kind(kindBytes, ceilings.general, 'general');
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
modulePath = await buildModule('exact_particles_regions');
const regions = await optimizeWasm(modulePath, false);
const generalRegionKind = difference(size(regions), size(absent));
kind(generalRegionKind, ceilings.regions, 'regions');
const overhead = difference(size(regions), size(installed));
ceiling(overhead.brotli, regionExtraCeiling + regionExtraAllowance, 'region overhead', 'compressed');
console.log(JSON.stringify({ generalKind: kindBytes, generalRegionKind, regionOverhead: overhead, ceiling: regionExtraCeiling, allowance: regionExtraAllowance }));
modulePath = await buildModule('exact_particles_sparse');
await writeFile(`${dir}/sparse.wasm`, await optimizeWasm(modulePath, false));
modulePath = await buildModule('exact_particles_arrival');
await writeFile(`${dir}/arrival.wasm`, await optimizeWasm(modulePath, false));
assert(!Buffer.from(absent).includes(Buffer.from('fn fx_slot')), 'a page without the kind retains its shader');
assert(Buffer.from(installed).includes(Buffer.from('fn fx_slot')), 'the installed kind has no particle shader');
console.log(JSON.stringify({ particleModule: size(installed), addedByKind: kindBytes }));
const ring = await readFile('gpu/ring/ring.mjs', 'utf8');
const seeds = [
  ['', ''],
  ['fx_word(record.word0, 35u) != 0u', 'false'],
  ['+ particle.frame', '+ 0u'],
  ['out.meta_word = fx_word(f, 11u);', 'out.meta_word = 15u;'],
  ['if out.meta_word == 13u', 'if out.meta_word == 99u'],
  ['2146121005u', '2146121007u'],
  ['time.x,time.y,time.z', 'time.x,0u,time.z'],
  ['(draw>>16u)<density', '(f32(draw) / 4294967296.0 < f32(density) / 65536.0)'],
  ['if length!=0u', 'if false'],
  ['let seconds=ticks/f32(fx_word(e,4u));', 'let seconds = ticks / f32(fx_word(e, 4u)) * fx_float(g, 10u);'],
  ['fx_frame(fx_word(e,28u),fx_word(e,29u),fraction)', '0u'],
  ['*particle.size*', '* (particle.size * 2.0) *'],
  ['smoothstep(0.35,1.0', 'smoothstep(0.0, 1.0'],
  ['particle.frame%columns', '0u'],
  ['fn particle_picture(in:VertexOut)->vec4f{return textureSampleLevel(sprite_atlas_kept, sprite_sampler, in.uv_or_local, 0, 0.0)', 'fn particle_picture(in:VertexOut)->vec4f{return textureSampleLevel(sprite_atlas, sprite_sampler, in.uv_or_local, 0.0)'],
];
const marker = 'code:text(c.source)';
assert(ring.includes(marker));
await writeFile(`${dir}/ring.mjs`, ring.replace(marker, `code:globalThis.particleMutation(text(c.source))`));
await writeFile(`${dir}/index.html`, '<!doctype html><meta charset="utf-8"><canvas id="target" width="12" height="64"></canvas>');
await writeFile(`${dir}/check.mjs`, `import { make, decodeReplies } from './page.mjs';
import { RingDevice } from './ring.mjs';
class TimedDevice extends RingDevice { constructor(raw, options) { super(raw, options); this.raw = raw; } }
export async function read(caseIndex, seed, arrival = false) {
  globalThis.particleMutation = text => seed[0] ? text.replaceAll(seed[0], seed[1]) : text;
  let binary;
  if (arrival) {
    const { instance } = await WebAssembly.instantiate(await (await fetch('./arrival.wasm')).arrayBuffer(), {});
    const at = instance.exports.particle_arrivals(), memory = new DataView(instance.exports.memory.buffer);
    binary = new Uint8Array(memory.buffer, at + 4, memory.getUint32(at, true)).slice();
  } else {
    binary = new Uint8Array(await (await fetch('./frames.bin')).arrayBuffer());
  }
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
      await new Promise(resolve => { const c = new MessageChannel(); c.port1.onmessage = () => { c.port1.close(); c.port2.close(); resolve(); }; c.port2.postMessage(0); });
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
  const device = await make(document.querySelector('canvas'), TimedDevice);
  const raw = device.raw, canvas = document.querySelector('canvas'), context = canvas.getContext('webgpu');
  canvas.width = canvas.height = 256; document.body.style.margin = '0';
  const format = navigator.gpu.getPreferredCanvasFormat();
  context.configure({ device: raw, format, alphaMode: 'opaque' });
  let target, show;
  const createTexture = raw.createTexture.bind(raw);
  raw.createTexture = descriptor => { const texture = createTexture(descriptor); target ??= texture; return texture; };
  const adapter = await navigator.gpu.requestAdapter(), info = adapter.info;
  async function submit(bytes, id) {
    device.submit(BigInt(id), bytes);
    const deadline = performance.now() + 60000;
    while (performance.now() < deadline) {
      await new Promise(resolve => { const c = new MessageChannel(); c.port1.onmessage = () => { c.port1.close(); c.port2.close(); resolve(); }; c.port2.postMessage(0); });
      for (const reply of decodeReplies(device.poll())) {
        if (reply.submission !== BigInt(id)) continue;
        const b = reply.body;
        if (b.name === 'Fault' || b.name === 'Refused') throw Error(JSON.stringify(b));
        if (b.name === 'Committed') { if (show) show(); await raw.queue.onSubmittedWorkDone(); return; }
      }
    }
    throw Error('device watchdog');
  }
  // The first packet creates only the measured target. Present it with the same copy pass in every case.
  await submit(frames[0], 1); raw.createTexture = createTexture;
  const module = raw.createShaderModule({ code: [
    '@group(0) @binding(0) var source: texture_2d<f32>;',
    '@vertex fn show_vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {',
    'let p = array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3)); return vec4f(p[i],0,1); }',
    '@fragment fn show_fragment(@builtin(position) p: vec4f) -> @location(0) vec4f { return textureLoad(source,vec2i(p.xy),0); }',
  ].join(' ') });
  const pipeline = raw.createRenderPipeline({ layout: 'auto', vertex: { module, entryPoint: 'show_vertex' }, fragment: { module, entryPoint: 'show_fragment', targets: [{ format }] } });
  const group = raw.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries: [{ binding: 0, resource: target.createView() }] });
  show = () => {
    const encoder = raw.createCommandEncoder(), pass = encoder.beginRenderPass({ colorAttachments: [{ view: context.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store' }] });
    pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.draw(3); pass.end(); raw.queue.submit([encoder.finish()]);
  };
  await submit(frames[1], 2);
  const gpu = performance.now();
  for (let i = 0; i < 30; i++) await submit(frames[2], i+3);
  return { slots, alive: sparse ? 100 : slots, adapter: { vendor: info.vendor, architecture: info.architecture, device: info.device, description: info.description }, verticalSync: false, cpuMsIncludingSetup: cpu, submittedAndCompletedFrameMs: (performance.now()-gpu)/30, gpuTimestamp: null };
}`);
const expected = JSON.parse(await readFile(`${dir}/expected.json`, 'utf8'));
const float = word => new DataView(Uint32Array.of(word).buffer).getFloat32(0, true);
function compare(bytes, expected) {
  if (expected.pixels) {
    assert.equal(bytes.length, expected.pixels.length);
    for (let i = 0; i < bytes.length; i++) assert(Math.abs(bytes[i] - expected.pixels[i]) <= 2, `particle surface byte ${i}`);
    return;
  }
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
const browser = await chromium.launch({ executablePath: selected.executable, headless: process.env.PARTICLE_HEADED !== '1', args: ['--enable-unsafe-webgpu', '--disable-gpu-vsync', '--disable-frame-rate-limit'] });
try {
  for (const [seed, mutation] of (process.env.PARTICLE_MEASURE_ONLY ? [] : seeds.entries())) {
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
  for (let c = 0; c < 4; c++) {
    const page = await browser.newPage();
    try {
      await page.goto(`http://127.0.0.1:${server.port}/`);
      const bytes = await page.evaluate(async c => (await import('./check.mjs')).read(c, ['', ''], true), c);
      compare(bytes, expected[expected.length - 8 + c]);
    } finally { await page.close(); }
  }
  console.log(JSON.stringify({ stationaryArrivalInWasm: 'PASS', cases: 4, tick: 0, changedLooks: 0, changedPoses: 0 }));
  let emptyPicture;
  const visible = (picture, empty) => assert(picture.some((value, i) => value !== empty[i]), 'live slots were never presented');
  for (const [slots, sparse] of [[0, false], [16384, false], [16384, true]]) {
    const page = await browser.newPage();
    try {
      await page.goto(`http://127.0.0.1:${server.port}/`);
      const reading = await page.evaluate(async ({ slots, sparse }) => (await import('./check.mjs')).measure(slots, sparse), { slots, sparse });
      const shown = await canvasPixels(page, { x: 0, y: 0, width: 256, height: 256 });
      if (slots === 0) emptyPicture = shown.pixels;
      else { visible(shown.pixels, emptyPicture); assert.throws(() => visible(emptyPicture, emptyPicture), /never presented/); }
      console.log(JSON.stringify({ ...reading, presented: true, missingPresentation: slots ? 'refused' : null }));
    } finally { await page.close(); }
  }
} finally { await browser.close(); server.stop(true); }
