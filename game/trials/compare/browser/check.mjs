import { assertBunVersion } from '../../../web/bun-pin.mjs';
assertBunVersion();
import { cargoArtifact } from '../../../scripts/artifact.mjs';
import assert from 'node:assert/strict';
import { copyFile, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { loadavg } from 'node:os';
const { chromium } = await import('../../../../tools/browser/launch.mjs');
import { Steps } from '../../../web/tests/steps.mjs';
const { NIGHTLY, NIGHTLY_CARGO, NIGHTLY_RUSTC, optimizeWasm, serve } = await import('../../../web/build.mjs');
import { stripNames } from '../../../web/build-ledger.mjs';
import { ordinaryWorker, stationaryAcceptance } from './ordinary.mjs';
import { timedFrame } from './frame-call.mjs';
const { countAllocations } = await import('../../../../gpu/ring/tests/allocations.mjs');

const root = 'game/trials/compare/browser';
const option = (name, fallback) => { const at = process.argv.indexOf(name); return at < 0 ? fallback : process.argv[at + 1]; };
const dist = option('--reuse', option('--dist', `${root}/target/page-${process.pid}`));
const runs = Number(option('--runs', 5)), frames = Number(option('--frames', 120)), warm = Number(option('--warm', 60));
assert([runs, frames, warm].every(n => Number.isInteger(n) && n > 0));
const idle = process.argv.includes('--idle');
const floor = process.argv.includes('--floor');
const uploads = process.argv.includes('--uploads');
const drawFloor = process.argv.includes('--draw-floor');
assert(!drawFloor || [2, 5, 8, 11].includes(Number(option('--cell', -1))), 'draw floor needs a camera-only cell');
const seed = option('--seed', ''); assert(['', 'skip-advance', 'force-draw', 'skip-floor', 'skip-draws', 'ring-allocation'].includes(seed));
assert(seed !== 'skip-floor' || floor, 'skip-floor needs --floor');
assert(seed !== 'skip-draws' || drawFloor, 'skipping draws needs --draw-floor');
const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
const run = async (args, environment = env) => {
  const child = Bun.spawn(args, { env: environment, stdout: 'pipe', stderr: 'inherit' });
  const output = await new Response(child.stdout).text();
  assert.equal(await child.exited, 0, args.join(' ')); return output;
};
await mkdir(`${dist}/ring/shared`, { recursive: true });
const target = resolve(`${root}/target`), flags = [...NIGHTLY_RUSTC, `--remap-path-prefix=${resolve('.')}=/src`];
const wasmEnv = { ...env, RUSTUP_TOOLCHAIN: NIGHTLY, CARGO_TARGET_DIR: target,
  CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f'), CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z', CARGO_PROFILE_RELEASE_STRIP: 'debuginfo' };
const packages = option('--speed', '').split(',').filter(Boolean);
assert(packages.every(p => ['render-core', 'store', 'core'].includes(p.split(':')[0])));
const overrides = packages.flatMap(p => { const [name, level = '3'] = p.split(':'); assert(['1', '2', '3', 's', 'z'].includes(level)); return ['--config', `profile.release.package.exact-game-${name}.opt-level=${isNaN(Number(level)) ? JSON.stringify(level) : level}`]; });
if (!process.argv.includes('--reuse')) {
const path = await cargoArtifact(['build', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-compare-browser', '--release', '--target', 'wasm32-unknown-unknown', ...NIGHTLY_CARGO, ...overrides],
  { name: 'exact_game_compare_browser', kind: 'cdylib', extension: 'wasm' }, { env: wasmEnv });
await writeFile(`${dist}/fixture.wasm`, stripNames(await optimizeWasm(path, false)));
const argumentsRows = (await run(['cargo', 'run', '--quiet', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-compare-browser', '--example', 'arguments'])).trim().split('\n').map(JSON.parse);
assert.equal(argumentsRows.length, 16);
await writeFile(`${dist}/arguments.json`, JSON.stringify(argumentsRows));
let ring = await readFile('gpu/ring/ring.mjs', 'utf8');
ring = timedFrame(ring);
if (seed === 'ring-allocation') ring = ring.replace('staged=work.objects;', 'staged=work.objects;void [];');
if (uploads) ring = countAllocations(ring);
await writeFile(`${dist}/ring/ring.mjs`, ring);
for (const name of ['command-reader.mjs', 'reply-schema.mjs']) await copyFile(`gpu/ring/${name}`, `${dist}/ring/${name}`);
await copyFile('gpu/web/shared/replies.mjs', `${dist}/ring/shared/replies.mjs`);
await copyFile(`${root}/worker.mjs`, `${dist}/worker.mjs`);
await copyFile(`${root}/upload-law.mjs`, `${dist}/upload-law.mjs`);
await copyFile(`${root}/draw-floor.mjs`, `${dist}/draw-floor.mjs`);
await mkdir(`${dist}/ring/tests`, { recursive: true });
await copyFile('gpu/ring/tests/frame-codec.mjs', `${dist}/ring/tests/frame-codec.mjs`);
await copyFile('gpu/ring/frame-schema.mjs', `${dist}/ring/frame-schema.mjs`);
await writeFile(`${dist}/ordinary.mjs`, ordinaryWorker(await readFile('game/web/worker.mjs', 'utf8'), seed));
await writeFile(`${dist}/index.html`, '<!doctype html><canvas width="1280" height="720"></canvas>');
}
const argumentsRows = JSON.parse(await readFile(`${dist}/arguments.json`, 'utf8'));
const variants = [['after', dist], ...(option('--against', '') ? [['before', option('--against')]] : [])];
const available = new Map(await Promise.all(variants.map(async ([name, path]) => [name, JSON.parse(await readFile(`${path}/arguments.json`, 'utf8')).length])));
const selected = chromium({ needs: ['gpu'] }); assert(!selected.unavailable, selected.unavailable);
const steps = new Steps(), server = serve(0, resolve(dist), path => path === '/favicon.ico' ? new Response(null, { status: 204 }) : new Response(Bun.file(resolve(variants.find(([name]) => path.startsWith('/' + name + '/'))?.[1] ?? dist, '.' + path.replace(/^\/(before|after)/, ''))), { headers: { 'Cross-Origin-Opener-Policy': 'same-origin', 'Cross-Origin-Embedder-Policy': 'require-corp', 'Content-Type': path.endsWith('.mjs') ? 'text/javascript' : path.endsWith('.wasm') ? 'application/wasm' : 'text/html' } })), readings = [];
const median = values => { const v = [...values].sort((a, b) => a - b); return (v[(v.length - 1) >> 1] + v[v.length >> 1]) / 2; };
try {
  for (let run = 0; run < runs; run++) {
    const browser = await steps.launch(selected.executable, `reading-${run}`);
    for (let offset = 0; offset < argumentsRows.length; offset++) {
      const cell = (offset + run) % argumentsRows.length;
      if (idle && cell >= 12) continue;
      if (option('--cell', '') && cell !== Number(option('--cell'))) continue;
      for (const [variant] of (run % 2 ? [...variants].reverse() : variants)) {
      if (cell >= available.get(variant)) continue;
      const page = await steps.browser.newPage(); await page.goto(`http://127.0.0.1:${server.port}/${variant}/index.html`);
      const load = loadavg()[0];
      const result = await page.evaluate(({ args, frames, warm, seed, idle, stationary, floor, uploads, drawFloor, cameraOnly }) => new Promise((resolve, reject) => {
        const worker = new Worker('./worker.mjs', { type: 'module' });
        const timer = setTimeout(() => { worker.terminate(); reject(Error('frame watchdog')); }, 60000);
        worker.onmessage = ({ data }) => { clearTimeout(timer); worker.terminate(); data.error ? reject(Error(data.error)) : resolve(data); };
        worker.onerror = event => { clearTimeout(timer); worker.terminate(); reject(Error(event.message)); };
        const canvas = document.querySelector('canvas').transferControlToOffscreen();
        worker.postMessage({ canvas, args, frames, warm, seed, idle, stationary, floor, uploads, drawFloor, cameraOnly }, [canvas]);
      }), { args: argumentsRows[cell], frames, warm, seed, idle, stationary: cell >= 12, floor, uploads, drawFloor, cameraOnly: cell < 12 && cell % 3 === 2 });
      if (drawFloor) assert.equal(result.drawFloor?.length, frames, 'bare readings present');
      if (cell >= 12) stationaryAcceptance({ frames, ...result });
      readings.push({ variant, run, cell, load, ...result });
      console.error(JSON.stringify({ variant, run, cell, load, medians: [0, 1, 2, 3].map(i => median(result.rows.map(row => row[i]))) }));
      await page.close();
      }
    }
    await steps.close(`reading-${run}`);
  }
  const table = variants.flatMap(([variant]) => [...new Set(readings.filter(r => r.variant === variant).map(r => r.cell))].sort((a, b) => a - b).map(cell => {
    const rows = readings.filter(r => r.cell === cell && r.variant === variant);
    assert.equal(rows.length, runs);
    return { variant, scene: cell < 6 || cell === 12 || cell === 13 ? 'cubes' : 'sprites', n: cell >= 12 ? (cell % 2 ? 64000 : 8000) : cell % 6 < 3 ? 8000 : 64000,
      cell: cell >= 12 ? 'stationary' : ['all', 'one-percent', 'still'][cell % 3], load: rows.map(r => r.load),
      ...(cell >= 12 ? { submitted: rows.map(r => r.submitted), scheduled: rows.map(r => r.scheduled) } : {}),
      us: ['advance', 'frame', 'ring', 'whole'].map((name, i) => [name, median(rows.map(r => median(r.rows.map(row => row[i]))))]) };
  }));
  const report = { packages, runs, frames, warm, idle, floor, dist, table, readings };
  await writeFile(option('--output', `${dist}/readings.json`), JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify({ packages, runs, frames, warm, table }));
} finally { if (steps.child) await steps.close('cleanup'); server.stop(true); }
if (process.argv.includes('--clean')) await rm(dist, { recursive: true, force: true });
