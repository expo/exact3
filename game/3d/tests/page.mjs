import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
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
const { chromium: choose } = await import('../../../tools/browser/launch.mjs');
import { NIGHTLY, NIGHTLY_CARGO, NIGHTLY_RUSTC, assertNoRefusalSentences, assertKindCeilings, functionKind } from '../../web/build.mjs';
import { assertUnopted } from './cull-link.mjs';
import { optimizeWasm } from '../../scripts/optimizer.mjs';
import { ledger, assertNoOrderedMap } from '../../web/build-ledger.mjs';
import { cargoArtifact } from '../../scripts/artifact.mjs';

const seed = process.argv.includes('--seed') ? process.argv[process.argv.indexOf('--seed') + 1] : '';
assert(['', 'host-constant', 'linked-culling'].includes(seed), `unknown seed ${seed}; fix: name a page seed`);
const models = process.argv.includes('--models');
const animated = process.argv.includes('--animated');
const clusters = process.argv.includes('--clusters');
const socketLamps = process.argv.includes('--socket-lamps');
const example = socketLamps ? 'socket_lamps_wasm' : animated ? 'animated_wasm' : clusters ? 'clusters_wasm' : models ? 'models_wasm' : 'lit3d_wasm';
const dist = resolve(socketLamps ? 'game/target/socket-lamps-page' : animated ? 'game/target/animated-page' : clusters ? 'game/target/clusters-page' : models ? 'game/target/models-page' : 'game/target/lit3d-page');
const base = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run(args, more = {}) {
  const child = Bun.spawn(args, { stdout: 'inherit', stderr: 'inherit', env: { ...base, ...more } });
  assert.equal(await child.exited, 0, args.join(' '));
}
await rm(dist, { recursive: true, force: true });
await mkdir(`${dist}/shared`, { recursive: true });
const native = ['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--test'];
const suite = [...native, 'suite'];
const nativeTest = socketLamps ? 'sockets::the_carried_light_is_clustered_and_lights_pixels_under_the_hand'
  : animated ? 'animated::the_arm_turns_on_a_device'
  : clusters ? 'cluster_pixels::room_picture'
  : models ? 'three_lit_models_draw_and_an_override_changes_only_its_instance'
  : 'example::the_example_is_its_kept_picture';
await run([...native, models ? 'models' : 'suite', nativeTest, '--', '--exact', ...((animated || socketLamps) ? ['--ignored'] : [])], { [socketLamps ? 'SOCKET_LAMPS_RECORD' : animated ? 'ANIMATED_RECORD' : clusters ? 'CLUSTER_RECORD' : models ? 'MODEL_RECORD' : 'LIT3D_RECORD']: `${dist}/native.json` });
if (models) {
  await run([...suite, 'sampling::repeating_and_clamped_mip_edges_draw_together', '--', '--exact'], { MODEL_SAMPLING_RECORD: `${dist}/sampling.json` });
  await run([...suite, 'sampling::model_shader_addresses_each_axis_at_each_mip', '--', '--exact'], { MODEL_MIP_RECORD: `${dist}/model-mips.json` });
  await run([...suite, 'material_maps::five_pictures_match_the_processor', '--', '--exact'], { MODEL_MAPS_RECORD: dist });
  await copyFile('game/3d/tests/material_maps/frame.hex', `${dist}/material-maps.hex`);
}
// Each page is the example's wasm as a delivery builds it: stable as is, and the
// pinned nightly with the rebuilt library and panics that abort.
const remaps = [[homedir(), '/home'], [resolve('.'), '/src']].map(([a, b]) => `--remap-path-prefix=${a}=${b}`);
const cfg = seed === 'linked-culling' ? ['--cfg=exact_3d_linked_culling'] : seed ? ['--cfg=exact_3d_seed_host'] : [];
const linkageFailures = [];
const pages = [['stable', [], [], {}], ['nightly', NIGHTLY_CARGO, NIGHTLY_RUSTC, { RUSTUP_TOOLCHAIN: NIGHTLY }]];
for (const [name, cargo, rustc, more] of pages) {
  const target = resolve(`game/target/lit3d-${name}`);
  const module = await cargoArtifact(['build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--example', example, '--target', 'wasm32-unknown-unknown', ...cargo], { name: example, kind: 'example', extension: 'wasm' }, { env: {
    ...more, MODEL_ASSETS: `${dist}/assets.bin`, CARGO_TARGET_DIR: target, CARGO_ENCODED_RUSTFLAGS: [...remaps, ...rustc, ...cfg].join('\x1f'),
    CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z', CARGO_PROFILE_RELEASE_STRIP: 'debuginfo',
  } });
  await copyFile(module, `${dist}/${name}.wasm`);
  if (example === 'lit3d_wasm') assertUnopted(ledger(await optimizeWasm(module, false)).functions);
  if (models || animated || socketLamps) assertNoRefusalSentences(await readFile(`${dist}/${name}.wasm`));
  const measured = ledger(await readFile(`${dist}/${name}.wasm`));
  await writeFile(`${dist}/${name}-functions.json`, JSON.stringify(measured, null, 2));
  if (animated || clusters) {
    // A page without lamps holds no lamp behaviour: no method of `Lamps` or of the clusters' `Grid`, and no
    // free function or closure of their modules. It does hold what a producer holds for its optional lamp
    // field and for asking whether a look is a lamp: the standard library's cleanup and storage of those
    // types, and a look type's identity, none of which is a function of the two modules' own.
    const forbidden = animated ? /^<exact_game_3d::(?:lamps::Lamps|clusters::Grid)>::|^exact_game_3d::(?:lamps|clusters)::/ : /socket/i;
    const check = functions => assert.deepEqual(functions.filter(f => forbidden.test(f.name)), [], 'unused capability is linked');
    try { check(measured.functions); } catch (error) { linkageFailures.push(`${name}: ${error.message}`); }
    assert.throws(() => check([...measured.functions, { name: animated ? '<exact_game_3d::lamps::Lamps>::frame' : 'socket_frame', bytes: 1 }]), /unused capability/);
  }
  if (socketLamps) {
    const check = functions => {
      assert(functions.some(f => /Lamps.*frame_with/.test(f.name)), 'socket frame is missing');
      assert.deepEqual(functions.filter(f => /Lamps.*::frame(?:>|$)/.test(f.name)), [], 'ordinary lamp frame is linked');
    };
    try { check(measured.functions); } catch (error) { linkageFailures.push(`${name}: ${error.message}`); }
    assert.throws(() => check(measured.functions.filter(f => !/frame_with/.test(f.name))), /socket frame is missing/);
    assert.throws(() => check([...measured.functions, { name: '<Lamps>::frame', bytes: 1 }]), /ordinary lamp frame is linked/);
  }
  if (animated) {
    const { functions } = measured, kinds = {};
    assertNoOrderedMap(functions);
    for (const f of functions) {
      const kind = functionKind(f.name);
      kinds[kind] ??= { bytes: 0 };
      kinds[kind].bytes += f.bytes;
    }
    assertKindCeilings(kinds, { ordered: 0 });
    console.log(JSON.stringify({ page: name, capability: 'sockets without lamps', kinds }));
  }
  if (models || animated) await run([process.execPath, 'game/scripts/optimizer.mjs', `${dist}/${name}.wasm`, `${dist}/${name}-optimized.wasm`]);
  if (models) {
    assertUnopted(ledger(await readFile(`${dist}/${name}-optimized.wasm`)).functions);
    for (const [example, file] of [['sampling_wasm', 'sampling'], ['material_maps_wasm', 'material-maps']]) {
      const module = await cargoArtifact(['build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-3d', '--example', example, '--target', 'wasm32-unknown-unknown', ...cargo], { name: example, kind: 'example', extension: 'wasm' }, { env: {
        ...more, MODEL_MAPS_ASSETS: `${dist}/material-maps.bin`, CARGO_TARGET_DIR: target, CARGO_ENCODED_RUSTFLAGS: [...remaps, ...rustc].join('\x1f'),
        CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z', CARGO_PROFILE_RELEASE_STRIP: 'debuginfo',
      } });
      await copyFile(module, `${dist}/${file}-${name}.wasm`);
      await run([process.execPath, 'game/scripts/optimizer.mjs', `${dist}/${file}-${name}.wasm`, `${dist}/${file}-${name}-optimized.wasm`]);
    }
  }
}
const ring = await cargoArtifact(['build', '--release', '--manifest-path', 'gpu/Cargo.toml', '-p', 'exact-gpu-ring-fixture', '--target', 'wasm32-unknown-unknown'], { name: 'exact_gpu_ring_fixture', kind: 'cdylib', extension: 'wasm' }, { env: { ...base, CARGO_TARGET_DIR: resolve('gpu/target/lit-ring'), CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: 'true' } });
await copyFile(ring, `${dist}/fixture.wasm`);
for (const name of ['command-reader.mjs', 'reply-schema.mjs', 'page.mjs', 'ring.mjs']) await copyFile(`gpu/ring/${name}`, `${dist}/${name}`);
await copyFile('gpu/web/shared/replies.mjs', `${dist}/shared/replies.mjs`);
for (const name of clusters ? ['room'] : models || animated || socketLamps ? [] : ['example', 'shadowed']) {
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
  if (${socketLamps}) return drawn(frames);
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
    const material = await WebAssembly.instantiate(await (await fetch('./material-maps-' + name + '.wasm')).arrayBuffer(), {});
    const mapped = material.instance.exports, start = mapped.material_maps_frame();
    const length = new DataView(mapped.memory.buffer).getUint32(start, true);
    const mapsFrame = new Uint8Array(mapped.memory.buffer, start + 4, length).slice();
    const file = async path => new Uint8Array(await (await fetch(path)).arrayBuffer());
    const [maps] = await drawn([mapsFrame]);
    const difference = band(maps, await file('./material-maps.rgba'));
    const pinned = band(maps, hex(await (await fetch('./material-maps.hex')).text()));
    if (difference > 2 || pinned > 2 || hash(mapsFrame) !== hash(await file('./material-maps.frame'))) failures.push(name + ' five-picture glTF frame or pixels differ from native or the pin');
    bands.push(difference); kept.push(pinned);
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
  for (const [i, file] of ${clusters ? JSON.stringify([[0, 'room']]) : models || animated || socketLamps ? '[]' : JSON.stringify([[0, 'example'], [2, 'shadowed']])}) {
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
  if (${animated}) {
    const bench = instance.exports.animation_cpu;
    bench(10);
    for (let pair=0; pair<6; pair++) {
      const run = n => { const t=performance.now(); bench(n); return performance.now()-t; };
      const short=run(40), long=run(240);
      cpu.push({ characters:64, entries:64, sockets:64, microseconds:(long-short)*5 });
    }
    for (const [stage, name] of ['sample', 'compose', 'write'].entries()) {
      instance.exports.palette_stage(stage, 10);
      const run = n => { const t=performance.now(); instance.exports.palette_stage(stage,n); return performance.now()-t; };
      const short=run(100), long=run(1100);
      cpu.push({ stage:name, characters:64, entries:64, sockets:64, microseconds:long-short });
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
assert.deepEqual([...failures, ...linkageFailures], []);
