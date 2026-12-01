import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// A page with no 3D producer holds no function of exact-game-3d, by module path,
// and none of its shader text (LLP 1183.007 law 11). Reads the named wasm each
// page's delivery build leaves under game/target (run the pages' builds first),
// or the paths given. `--seed <wasm>` names a wasm that links the crate, which the
// check must refuse.
import { demangle } from '../../web/build-ledger.mjs';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { inspectWasm } from '../../../gpu/ring/tests/wasm-bytes.mjs';
import { compilerCache } from '../../scripts/artifact.mjs';
import { NIGHTLY } from '../../web/build.mjs';

export function assertNo3d(names, bytes, path) {
  // Folded array iterator helpers can carry any of their callers' type names.
  const linked = names.filter(name => name.includes('exact_game_3d::') || name.startsWith('<exact_game_asset::model::ModelRecord>::') || name === 'exact_game_asset::arrival::model_pictures');
  if (bytes.includes(Buffer.from('fn lit_shade'))) linked.push('the lit shader');
  linked.push(...names.filter(name => /::buffers::step|::refusal::frame_(buffer|write)/.test(name)));
  for (const text of ['E0610', 'E0611', 'invalid frame buffer']) if (bytes.includes(Buffer.from(text))) linked.push(text);
  assert.deepEqual(linked.slice(0, 5), [], `${path} links lit 3D without a 3D producer`);
}

function check(path) {
  const bytes = readFileSync(path), functions = inspectWasm(bytes).functions;
  assert(functions.some(f => !f.name.startsWith('unnamed:')), `${path} has no names: read the named build`);
  const names = demangle(functions.map(f => f.name));
  assertNo3d(names, bytes, path);
}

if (import.meta.main) {
  assert.throws(() => assertNo3d(['<exact_game_asset::model::ModelRecord>::material'], Buffer.alloc(0), 'seed'), /links lit 3D/);
  const args = process.argv.slice(2), at = args.indexOf('--seed');
  if (at >= 0) {
    const seeded = args.splice(at, 2)[1];
    assert.throws(() => check(seeded), /links lit 3D/);
    console.log(`PASS a wasm that links lit 3D is refused: ${seeded}`);
  }
  const built = [`game/target/web-${NIGHTLY}`, 'game/web/target'].map(dir => compilerCache(dir, 'cdylib'));
  const pages = args.length ? args : built.flatMap(dir => readdirSync(dir).filter(f => f.endsWith('.wasm')).map(f => `${dir}/${f}`));
  assert(pages.length > 0, 'no page built: run the pages\' builds first');
  for (const path of pages) {
    check(path);
    console.log(`PASS no lit 3D linked: ${path}`);
  }
}
