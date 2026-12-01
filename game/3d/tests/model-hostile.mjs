import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// Native acceptance and wasm must give the same hostile codes and valid records.
import assert from 'node:assert/strict';
import { cargoArtifact } from '../../scripts/artifact.mjs';

const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run(args, more = {}) {
  const child = Bun.spawn(args, { env: { ...env, ...more }, stdout: 'pipe', stderr: 'pipe' });
  const [out, error, code] = await Promise.all([
    new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited,
  ]);
  assert.equal(code, 0, `${args.join(' ')}\n${out}\n${error}`);
  return out;
}
const cargoTest = ['cargo', 'test', '--manifest-path', 'game/Cargo.toml'];
const assetVerdicts = await run([...cargoTest, '-p', 'exact-game-asset', '--test', 'model',
  '-p', 'exact-game-asset-bake', '--test', 'gltf', '--', '--nocapture']);
const setupVerdicts = await run([...cargoTest, '-p', 'exact-game-3d', '--test', 'suite',
  'model_setup::', '--', '--nocapture']);
const native = assetVerdicts + setupVerdicts;
for (const [packageName, example, entry, prefix] of [
  ['exact-game-asset', 'asset_refusals_wasm', 'model_verdicts', 'model-reader-verdicts'],
  ['exact-game-asset-bake', 'asset_bake_wasm', 'model_outputs', 'model-verdicts'],
  ['exact-game-3d', 'model_setup_wasm', 'model_setup_verdicts', 'model-setup-verdicts'],
]) {
  const module = await cargoArtifact(['build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', packageName, '--example', example, '--target', 'wasm32-unknown-unknown'], { name: example, kind: 'example', extension: 'wasm' }, { env: { ...env, CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: 'true' } });
  const expected = native.match(new RegExp(`${prefix}=([0-9a-f]+)`))?.[1];
  assert(expected, `native acceptance did not print ${prefix}`);
  const { instance } = await WebAssembly.instantiate(await Bun.file(module).arrayBuffer(), {});
  const actual = BigInt.asUintN(64, instance.exports[entry]()).toString(16).padStart(16, '0');
  assert.equal(actual, expected, `${entry}: wasm differs from native acceptance`);
  console.log(`${entry}: ${actual} PASS`);
}
