// The example's frames, with no shadow and then with the sun's, built natively
// and in a page under both toolchains, drawn by the browser's ring: equal encoded
// frames, digest for digest, and pictures within LLP 1183 D14's band of the
// native ones and of the kept pictures.
// `--seed host-constant` builds the pages with a shader constant of their own,
// which the check must refuse.
import assert from 'node:assert/strict';
import { copyFile, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { resolve } from 'node:path';
import { chromium as choose } from '../../../tools/browser/launch.mjs';
import { NIGHTLY, NIGHTLY_CARGO, NIGHTLY_RUSTC, assertNoRefusalSentences } from '../../web/build.mjs';

const seed = process.argv.includes('--seed') ? process.argv[process.argv.indexOf('--seed') + 1] : '';
assert(['', 'host-constant'].includes(seed), `unknown seed ${seed}; fix: name host-constant or none`);
const models = process.argv.includes('--models');
const clusters = process.argv.includes('--clusters');
const example = clusters ? 'clusters_wasm' : models ? 'models_wasm' : 'lit3d_wasm';
const dist = resolve(clusters ? 'game/target/clusters-page' : models ? 'game/target/models-page' : 'game/target/lit3d-page');
const base = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run(args, more = {}) {
  const child = Bun.spawn(args, { stdout: 'inherit', stderr: 'inherit', env: { ...base, ...more } });
  assert.equal(await child.exited, 0, args.join(' '));
}
await rm(dist, { recursive: true, force: true });
await mkdir(`${dist}/shared`, { recursive: true });
await run(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--test', clusters ? 'cluster_pixels' : models ? 'models' : 'example', clusters ? 'room_picture' : models ? 'three_lit_models_draw_and_an_override_changes_only_its_instance' : 'the_example_is_its_kept_picture'], { [clusters ? 'CLUSTER_RECORD' : models ? 'MODEL_RECORD' : 'LIT3D_RECORD']: `${dist}/native.json` });
if (models) await run(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--test', 'sampling', 'repeating_and_clamped_mip_edges_draw_together'], { MODEL_SAMPLING_RECORD: `${dist}/sampling.json` });
if (models) await run(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--test', 'sampling', 'model_shader_addresses_each_axis_at_each_mip'], { MODEL_MIP_RECORD: `${dist}/model-mips.json` });
// Each page is the example's wasm as a delivery builds it: stable as is, and the
// pinned nightly with the rebuilt library and panics that abort.
const remaps = [[homedir(), '/home'], [resolve('.'), '/src']].map(([a, b]) => `--remap-path-prefix=${a}=${b}`);
const cfg = seed ? ['--cfg=exact_3d_seed_host'] : [];
const pages = [['stable', [], [], {}], ['nightly', NIGHTLY_CARGO, NIGHTLY_RUSTC, { RUSTUP_TOOLCHAIN: NIGHTLY }]];
for (const [name, cargo, rustc, more] of pages) {
  const target = resolve(`game/target/lit3d-${name}`);
  await run(['cargo', 'build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--example', example, '--target', 'wasm32-unknown-unknown', ...cargo], {
    ...more, MODEL_ASSETS: `${dist}/assets.bin`, CARGO_TARGET_DIR: target, CARGO_ENCODED_RUSTFLAGS: [...remaps, ...rustc, ...cfg].join('\x1f'),
    CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z', CARGO_PROFILE_RELEASE_STRIP: 'debuginfo',
  });
  await copyFile(`${target}/wasm32-unknown-unknown/release/examples/${example}.wasm`, `${dist}/${name}.wasm`);
  if (models) assertNoRefusalSentences(await readFile(`${dist}/${name}.wasm`));
  if (models) await run(['bun', 'game/scripts/optimizer.mjs', `${dist}/${name}.wasm`, `${dist}/${name}-optimized.wasm`]);
  if (models) {
    await run(['cargo', 'build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--example', 'sampling_wasm', '--target', 'wasm32-unknown-unknown', ...cargo], {
      ...more, CARGO_TARGET_DIR: target, CARGO_ENCODED_RUSTFLAGS: [...remaps, ...rustc].join('\x1f'),
      CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z', CARGO_PROFILE_RELEASE_STRIP: 'debuginfo',
    });
    await copyFile(`${target}/wasm32-unknown-unknown/release/examples/sampling_wasm.wasm`, `${dist}/sampling-${name}.wasm`);
    await run(['bun', 'game/scripts/optimizer.mjs', `${dist}/sampling-${name}.wasm`, `${dist}/sampling-${name}-optimized.wasm`]);
  }
}
await run(['cargo', 'build', '--release', '--manifest-path', 'gpu/Cargo.toml', '-p', 'exact-gpu-ring-fixture', '--target', 'wasm32-unknown-unknown'], { CARGO_TARGET_DIR: resolve('gpu/target/lit-ring'), CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: 'true' });
await copyFile('gpu/target/lit-ring/wasm32-unknown-unknown/release/exact_gpu_ring_fixture.wasm', `${dist}/fixture.wasm`);
for (const name of ['command-reader.mjs', 'reply-schema.mjs', 'page.mjs', 'ring.mjs']) await copyFile(`gpu/ring/${name}`, `${dist}/${name}`);
await copyFile('gpu/web/shared/replies.mjs', `${dist}/shared/replies.mjs`);
for (const name of clusters ? ['room'] : models ? [] : ['example', 'shadowed']) {
  const kept = (await readFile(`game/3d/tests/${name}.hex`, 'utf8')).replace(/\s/g, '');
  await writeFile(`${dist}/${name}.hex`, kept);
}
await writeFile(`${dist}/index.html`, '<!doctype html><canvas id="target" width="96" height="64"></canvas>');
await writeFile(`${dist}/check.mjs`, `import { make, decodeReplies } from './page.mjs';
const hex = s => Uint8Array.from(s.match(/../g), x => parseInt(x, 16));
const hash = bytes => { let h = 0xcbf29ce484222325n; for (const b of bytes) h = BigInt.asUintN(64, (h ^ BigInt(b)) * 0x100000001b3n); return h.toString(16); };
const band = (a, b) => a.length !== b.length ? Infinity : Math.max(...a.map((v, p) => Math.abs(v - b[p])));
// Each example's two frames are a renderer's, drawn on a device of their own.
async function pictures(frames) {
  const read = [];
  for (let at = 0; at < frames.length; at += 2) read.push(...await drawn(frames.slice(at, at + 2)));
  return read;
}
async function drawn(frames) {
  const device = await make(document.querySelector('#target')), read = [];
  try {
    for (const [n, bytes] of frames.entries()) {
      device.submit(BigInt(n + 1), bytes);
      const end = performance.now() + 60000;
      while (read.length <= n) {
        if (performance.now() > end) throw Error('readback watchdog');
        await new Promise(requestAnimationFrame);
        for (const reply of decodeReplies(device.poll())) {
          const b = reply.body;
          if (b.name === 'Readback') read.push([...b.bytes]);
          if (b.name === 'Fault' || b.name === 'Refused') throw Error(JSON.stringify(b));
        }
      }
    }
    return read;
  } finally { device.free(); }
}
export async function check(name) {
  const { instance } = await WebAssembly.instantiate(await (await fetch('./' + name + '.wasm')).arrayBuffer(), {});
  const { memory, lit3d_frames } = instance.exports, at = lit3d_frames(), view = new DataView(memory.buffer);
  const end = at + 4 + view.getUint32(at, true), frames = [];
  for (let p = at + 4; p < end;) { const n = view.getUint32(p, true); p += 4; frames.push(new Uint8Array(memory.buffer, p, n).slice()); p += n; }
  const native = await (await fetch('./native.json')).json(), failures = [], digests = [], bands = [];
  if (frames.length !== native.length) failures.push(name + ': ' + frames.length + ' frames, native ' + native.length);
  for (const [i, frame] of frames.entries()) {
    const a = hash(frame), b = hash(hex(native[i].frame)); digests.push(a);
    if (a !== b) failures.push(name + ' frame digest ' + i + ': ' + a + ' != ' + b);
  }
  const read = await pictures(frames), kept = [];
  if (${models}) {
    const sampled = await WebAssembly.instantiate(await (await fetch('./sampling-' + name + '.wasm')).arrayBuffer(), {});
    const { memory, sampling_frame } = sampled.instance.exports;
    const sampling = await (await fetch('./sampling.json')).json();
    for (const seed of [0, 1, 2, 3, 4, 5, 6]) {
      const at = sampling_frame(seed), view = new DataView(memory.buffer);
      const frame = new Uint8Array(memory.buffer, at + 4, view.getUint32(at, true)).slice();
      const [pixels] = await drawn([frame]);
      const reference = seed < 3 ? sampling[0] : (await (await fetch('./model-mips.json')).json())[0];
      const difference = band(pixels, hex(reference.picture));
      if ([0, 3].includes(seed) && (difference > 2 || hash(frame) !== hash(hex(reference.frame)))) failures.push(name + ' mip/address frame or pixels differ');
      if (![0, 3].includes(seed) && difference <= 2) failures.push(name + ' sampling seed ' + seed + ' escaped');
      bands.push(difference);
    }
  }
  for (const [i, picture] of read.entries()) {
    const d = band(picture, hex(native[i].picture)); bands.push(d);
    if (d > 2) failures.push(name + ' picture ' + i + ' is ' + d + ' from native');
  }
  for (const [i, file] of ${clusters ? JSON.stringify([[0, 'room']]) : models ? '[]' : JSON.stringify([[0, 'example'], [2, 'shadowed']])}) {
    const k = band(read[i], hex(await (await fetch('./' + file + '.hex')).text())); kept.push(k);
    if (k > 2) failures.push(name + ' picture ' + i + ' is ' + k + ' from the kept ' + file);
  }
  const cpu = [];
  if (${clusters}) {
    const bench = instance.exports.cluster_cpu;
    for (const lamps of [16, 128, 256]) for (const moving of [0, 8]) {
      bench(lamps, moving, 10);
      const run = n => { const t = performance.now(); bench(lamps, moving, n); return performance.now() - t; };
      const short = run(40), long = run(240);
      cpu.push({ lamps, moving, microseconds: (long - short) * 5 });
    }
  }
  return { digests, bands, kept, cpu, gpu: 'unread: device commands expose no timestamp query', failures };
}
`);
const server = Bun.serve({ port: 0, hostname: '127.0.0.1', async fetch(request) {
  const path = new URL(request.url).pathname, file = resolve(dist, '.' + (path === '/' ? '/index.html' : path));
  if (!file.startsWith(dist + '/') || !(await Bun.file(file).exists())) return new Response('', { status: 404 });
  const type = file.endsWith('.wasm') ? 'application/wasm' : file.endsWith('.mjs') ? 'text/javascript' : 'text/html';
  return new Response(Bun.file(file), { headers: { 'Content-Type': type } });
} });
const selected = choose({ needs: ['gpu'] }); assert(!selected.unavailable, selected.unavailable);
const { chromium } = await import('playwright-core');
const browser = await chromium.launch({ executablePath: selected.executable, headless: true, args: ['--enable-unsafe-webgpu'] });
let failures = [];
try {
  const page = await browser.newPage();
  await page.goto(`http://127.0.0.1:${server.port}/`);
  for (const name of pages.flatMap(([name]) => models ? [name, name + '-optimized'] : [name])) {
    const result = await page.evaluate(async name => (await import('./check.mjs')).check(name), name);
    console.log(JSON.stringify({ lit3d: result.failures.length ? 'FAIL' : 'PASS', page: name, seed, ...result }));
    failures = failures.concat(result.failures);
  }
} finally { await browser.close(); server.stop(true); }
assert.deepEqual(failures, []);
