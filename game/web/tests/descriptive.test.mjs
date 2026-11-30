import { demangle } from '../build-ledger.mjs';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { assertNothingDescriptive } from '../build.mjs';
import { inspectWasm } from '../../../gpu/ring/tests/wasm-bytes.mjs';
import { cargoArtifact } from '../../scripts/artifact.mjs';

const wasmNames = wasm => demangle(inspectWasm(wasm).functions.map(f => f.name));
const section = (id, payload) => Buffer.from([id, payload.length, ...payload]);
const namedModule = name => {
  const bytes = Buffer.from(name);
  const names = [1, 0, bytes.length, ...bytes];
  return Buffer.concat([
    Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]),
    section(1, [1, 96, 0, 0]),
    section(3, [1, 0]),
    section(10, [1, 2, 0, 11]),
    section(0, [4, 110, 97, 109, 101, 1, names.length, ...names]),
  ]);
};

// Lantern Field's stable release compiler module, kept outside its delivery.
async function page() {
  return readFile('game/web/target/lantern-field-stable-release.named.wasm');
}

// Lantern Field's native `schema` example, which links the export (`--description`): its symbols' paths.
async function schema() {
  const file = await cargoArtifact(['build', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-lantern-field', '--example', 'schema'], { name: 'schema', kind: 'example', executable: true });
  return demangle(execFileSync('nm', ['-j', file], { encoding: 'utf8' }).trim().split('\n').map(n => process.platform === 'darwin' ? n.replace(/^_/, '') : n));
}

// The seed: an optimized wasm that keeps a type's notes as data and holds no function of the description.
// No other step builds it, so the test does when it is missing.
async function seed() {
  const build = ['build', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-scene', '--example', 'described_seed', '--release', '--target', 'wasm32-unknown-unknown'];
  const file = await cargoArtifact(build, { name: 'described_seed', kind: 'example', extension: 'wasm' });
  return readFile(file);
}

test('Lantern Field stable release holds no authoring description, and names that only share a word pass', async () => {
  const wasm = await page();
  const names = wasmNames(wasm);
  assert(names.some(name => !name.startsWith('unnamed:')), 'Lantern Field stable release compiler module retains function names');
  assertNothingDescriptive(names, wasm);
  // A resolve links a game's listed types and walks its list.
  assertNothingDescriptive(['<exact_game_lantern_field::authored::Authored as exact_game_core::authoring::Authored>::list', '<exact_game_lantern_field::authored::Wall as exact_game_data::Data>::decode', 'game::about::page', 'game::Description::new', 'exact_game_core::authoring::describer::x', '<T as game::Data>::about']);
});

test('seeded: the export and a type\'s notes are each refused, and so is a binary that links the export', async () => {
  const contaminated = ['exact_game_core::authoring::described::<impl exact_game_core::authoring::described::Description>::export', 'exact_game_core::authoring::describe', '<exact_game_lantern_field::authored::Wall as exact_game_data::Data>::about', 'exact_game_data::Data::about'];
  for (const name of contaminated) assert.throws(() => assertNothingDescriptive([name]), /holds the authoring description: .+; fix: /);
  const forbidden = namedModule('exact_game_core::authoring::describe');
  assert.throws(() => assertNothingDescriptive(wasmNames(forbidden), forbidden), /holds the authoring description: exact_game_core::authoring::describe; fix: /);
  const kept = await seed();
  assertNothingDescriptive(wasmNames(kept));
  assert.throws(() => assertNothingDescriptive(wasmNames(kept), kept), /holds the authoring description: the data of a type's notes for tools \(its marker\); fix: /);
  const native = await schema();
  assert.throws(() => assertNothingDescriptive(native), /holds the authoring description: .*exact_game_core::authoring::describe/);
}, 600_000);
