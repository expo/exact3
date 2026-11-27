// Run from the repository root with the wasm32 target installed.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { brotliCompressSync } from 'node:zlib';
import { assertNoOrderedMap, ledger, stripNames } from '../../../web/build-ledger.mjs';
import { inspectWasm } from '../../../../gpu/ring/tests/wasm-bytes.mjs';

const target = resolve(process.env.CARGO_TARGET_DIR ?? 'game/target', 'wasm32-unknown-unknown/release');
const env = { ...process.env, CARGO_PROFILE_RELEASE_LTO: 'fat', CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z',
  CARGO_PROFILE_RELEASE_STRIP: 'debuginfo' };
const args = ['--manifest-path', 'game/Cargo.toml', '--release', '--target', 'wasm32-unknown-unknown'];
const dims = ['2d', '3d'].map(d => 'exact-game-physics-' + d);
const build = (cmd, ...more) => execFileSync('cargo', [cmd, ...args, ...more], { env, stdio: 'inherit' });
const example = (name) => readFileSync(resolve(target, 'examples', name + '.wasm'));
const artifacts = [];
build('build', '-p', 'exact-game-core', '--example', 'physics_baseline');
artifacts.push(['core', example('physics_baseline')]);
build('build', '-p', dims[0], '-p', dims[1], '--lib');
// Hold the application source, crate identity and core inputs fixed. Supply the
// same two --extern arguments Cargo passes to an app declaring both libraries.
const libraries = dims.flatMap(pkg => {
  const name = pkg.replaceAll('-', '_');
  return ['--extern', name + '=' + resolve(target, 'lib' + name + '.rlib')];
});
build('rustc', '-p', 'exact-game-core', '--example', 'physics_baseline', '--', ...libraries);
artifacts.push(['unused', example('physics_baseline')]);
for (const [i, name] of ['physics_planar', 'physics_spatial'].entries()) {
  build('build', '-p', dims[i], '--example', name);
  artifacts.push([dims[i], example(name)]);
}
assert.deepEqual(stripNames(artifacts[0][1]), stripNames(artifacts[1][1]));
assert.throws(() => assertNoOrderedMap([{ name: 'alloc::collections::btree::map' }]));
const budgets = new Map([[dims[0], 35 * 1024], [dims[1], 60 * 1024]]);

async function run(stripped) {
  const { instance } = await WebAssembly.instantiate(stripped);
  const hash = instance.exports.run(3);
  assert.equal(typeof hash, 'bigint', 'run must return an i64 state digest');
  return hash.toString();
}

// A valid module with the same entry point that traps when executed.
const trap = Uint8Array.from([
  0, 97, 115, 109, 1, 0, 0, 0,
  1, 6, 1, 96, 1, 127, 1, 126,
  3, 2, 1, 0,
  7, 7, 1, 3, 114, 117, 110, 0, 0,
  10, 5, 1, 3, 0, 0, 11,
]);
await assert.rejects(() => run(trap), WebAssembly.RuntimeError);

const checked = await Promise.allSettled(artifacts.map(async ([name, named]) => {
  const accounting = inspectWasm(named);
  const input = accounting.functions.map(f => f.name).join('\n') + '\n';
  const names = execFileSync('c++filt', ['-i'], { input, encoding: 'utf8', maxBuffer: 32 << 20 }).trim().split('\n');
  assert(names.some(n => n.includes('exact_game_core::')), 'expected demangled core symbols');
  const { functions } = ledger(named, accounting, names);
  assertNoOrderedMap(functions);
  const stripped = stripNames(named);
  const hash = await run(stripped);
  return { name, stripped: stripped.length, brotli: brotliCompressSync(stripped).length,
    orderedMapSymbols: 0, hash };
}));
const failures = checked.flatMap((result, i) => result.status === 'rejected'
  ? [new Error(artifacts[i][0], { cause: result.reason })] : []);
if (failures.length) throw new AggregateError(failures, 'Wasm shipment checks failed');

const baseline = checked[0].value.brotli;
for (const { value } of checked) {
  const delta = value.brotli - baseline;
  const budget = budgets.get(value.name);
  console.log(JSON.stringify({ ...value, delta, budget,
    withinBudget: budget === undefined ? undefined : delta <= budget }));
}
// The hourly row is awaited on this line; its record keeps the readings above.
if (checked.some(({ value }) => value.brotli - baseline > (budgets.get(value.name) ?? Infinity))) {
  console.log('error: an exercised physics module exceeds its Brotli budget');
  process.exit(1);
}
