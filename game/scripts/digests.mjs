import { assertBunVersion } from '../web/bun-pin.mjs';
assertBunVersion();
// The same nine pins as the native suites, read through compiler and delivery modules.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { cargoArtifact } from './artifact.mjs';
import { optimizeWasm } from './optimizer.mjs';

const root = resolve(import.meta.dir, '..');
const rows = [
  ['kinematic', 'exact-game-physics-kinematic', 'tests/kinematic/digest.rs'],
  ['clips', 'exact-game-clips', 'tests/clips.rs'],
  ['camera', 'exact-game-camera', 'tests/camera.rs'],
  ['steer', 'exact-game-steer', 'tests/steer.rs'],
  ['scene', 'exact-game-scene', 'tests/lantern.rs'],
];
const hex = n => BigInt.asUintN(64, BigInt(n)).toString(16).padStart(16, '0');
let comparisons = 0, seeds = 0;
for (const [name, pkg, test] of rows) {
  const example = `${name}_digest_wasm`, source = await readFile(`${root}/${name}/${test}`, 'utf8');
  const constants = name === 'scene' ? ['PINNED', 'SPAWNED'] : ['PINNED_DIGEST'];
  const expected = constants.flatMap(constant => {
    const declaration = source.match(new RegExp(`const ${constant}:[^=]+ = ([^;]+);`));
    assert(declaration, `${test} has no ${constant}; fix: retain the native pin declaration`);
    return [...declaration[1].matchAll(/0x[0-9a-f_]+/g)].map(([n]) => hex(n.replaceAll('_', '')));
  });
  if (name === 'scene') expected.push(1);
  const path = await cargoArtifact(['build', '--release', '-p', pkg, '--example', example, '--target', 'wasm32-unknown-unknown'],
    { name: example, kind: 'example', extension: 'wasm' }, { cwd: root });
  for (const [leg, bytes] of [['compiler', await readFile(path)], ['optimized', await optimizeWasm(path, false)]]) {
    const { exports: e } = (await WebAssembly.instantiate(bytes)).instance;
    const actual = name === 'scene'
      ? [hex(e.scene_bundle_digest()), hex(e.scene_resolved_digest()), hex(e.scene_spawned_hash(0)), hex(e.scene_spawned_hash(600)), e.scene_keyed_refused()]
      : [hex(e[`${name}_digest`]())];
    const accept = values => assert.deepEqual(values, expected, `${name} ${leg} digest differs; fix: preserve the native semantics through delivery optimization`);
    accept(actual);
    comparisons += actual.length;
    for (let i = 0; i < actual.length; i++) {
      const changed = [...actual];
      changed[i] = typeof actual[i] === 'number' ? actual[i] ^ 1 : hex(BigInt(`0x${actual[i]}`) ^ 1n);
      assert.throws(() => accept(changed), /digest differs/);
      seeds++;
    }
    console.log(JSON.stringify({ name, leg, actual }));
  }
}
assert.equal(comparisons, 18, 'nine native pins on each wasm leg');
assert.equal(seeds, 18, 'each comparison refuses a changed value');
console.log(JSON.stringify({ comparisons, seeds, status: 'PASS' }));
