import { assertBunVersion } from '../../game/web/bun-pin.mjs';
assertBunVersion();
import { mkdir, copyFile, readdir, readFile, writeFile } from 'node:fs/promises';
import { gzipSync } from 'node:zlib';
import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { homedir } from 'node:os';
const checked = process.argv.includes('--check');
const dist = resolve('gpu/web/dist', checked ? 'check' : '.');
await mkdir(dist, { recursive: true });
const sysrootProcess = Bun.spawn(['rustc', '--print', 'sysroot'], { stdout: 'pipe' });
const sysroot = (await new Response(sysrootProcess.stdout).text()).trim();
assert.equal(await sysrootProcess.exited, 0, 'read toolchain sysroot');
const remaps = [[homedir(), '/home'], [resolve(process.env.CARGO_HOME ?? `${homedir()}/.cargo`, 'registry'), '/cargo/registry'], [sysroot, '/rust/sysroot'], [resolve('.'), '/src']];
const flags = [...(process.env.CARGO_ENCODED_RUSTFLAGS?.split('\x1f') ?? []), ...remaps.map(([from, to]) => `--remap-path-prefix=${from}=${to}`)].join('\x1f');
async function run(args) {
  const p = Bun.spawn(args, { stdout: 'inherit', stderr: 'inherit', env: { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_ENCODED_RUSTFLAGS: flags, ...(checked ? { CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: 'true', CARGO_TARGET_DIR: resolve('gpu/target/web-check') } : {}) } });
  assert.equal(await p.exited, 0, args.join(' '));
}
await run(['cargo', 'build', '--manifest-path', 'gpu/Cargo.toml', '-p', 'exact-gpu-web', '--features', 'wgpu-oracle', '--target', 'wasm32-unknown-unknown', '--release', '--locked']);
await run(['wasm-bindgen', `gpu/target/${checked ? 'web-check/' : ''}wasm32-unknown-unknown/release/exact_gpu_web.wasm`, '--target', 'web', '--out-dir', dist, '--no-typescript']);
if (!checked) {
  await mkdir(`${dist}/shared`, { recursive: true });
  for (const name of ['worker.mjs', 'replies.mjs']) await copyFile(`gpu/web/shared/${name}`, `${dist}/shared/${name}`);
  for (const name of ['page.mjs', 'worker.mjs', 'reply-schema.mjs']) await copyFile(`gpu/web/${name}`, `${dist}/${name}`);
  for (const name of ['browser', 'disabled', 'round', 'worker-test', 'replies', 'reply-corpus']) await copyFile(`gpu/web/tests/${name}.mjs`, `${dist}/${name}.mjs`);
  await writeFile(`${dist}/disabled.html`, '<!doctype html><script type="module" src="./disabled.mjs"></script>');
  await writeFile(`${dist}/check.html`, '<!doctype html><meta charset="utf-8"><style>body{margin:0}#page,#worker{width:256px;height:256px}</style><canvas id="page" width="256" height="256"></canvas><canvas id="worker" width="256" height="256"></canvas><script type="module" src="./browser.mjs"></script><script type="module" src="./round.mjs"></script>');
}
const sizes = [];
for (const name of await readdir(dist)) {
  if (!/\.(wasm|js|mjs|html)$/.test(name)) continue;
  const data = await readFile(`${dist}/${name}`);
  sizes.push({ file: name, raw: data.length, gzip: gzipSync(data).length });
}
const ledger = Buffer.from(JSON.stringify(sizes, null, 2));
await writeFile(`${dist}/sizes.json`, ledger);
console.log(JSON.stringify({ build: checked ? 'instrumented acceptance' : 'release', sizes, ledger: { file: 'sizes.json', raw: ledger.length, gzip: gzipSync(ledger).length } }, null, 2));

// Check all build artifacts, including the generated glue and instrumented module.
async function checkPaths(directory) {
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = `${directory}/${entry.name}`;
    if (entry.isDirectory()) await checkPaths(path);
    else assert(!(await readFile(path)).includes(Buffer.from(homedir())), `builder home path in ${entry.name}; fix: remap every compiler input`);
  }
}
const seedPath = resolve('gpu/web/dist/home-path-seed');
if (process.argv.includes('--seed-home-path')) await writeFile(seedPath, homedir());
try { await checkPaths(resolve('gpu/web/dist')); }
finally { if (process.argv.includes('--seed-home-path')) await (await import('node:fs/promises')).unlink(seedPath); }
