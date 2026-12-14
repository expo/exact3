// Inspect named delivery wasm before stripping; a game that registers no post
// producer carries neither the capability nor its effect-only core paths.
import { demangle } from '../../web/build-ledger.mjs';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { inspectWasm } from '../../../gpu/ring/tests/wasm-bytes.mjs';

export function assertNoPost(names, bytes) {
  const forbidden = ['exact_game_post::', 'full_screen', 'exact_game_render_core::post::', 'exact_game_render_core::phases::resolved_post_depth', 'exact_game_render_core::snippet::', '>::release_named', '>::ordered_ordinal', '>::ordered_instance'];
  const linked = forbidden.filter(name => names.some(found => found.includes(name)));
  if (bytes.includes(Buffer.from('struct PostPayload'))) linked.push('post shader');
  assert.deepEqual(linked, [], 'effect-free wasm links post code');
}

const linkedNames = async path => {
  const bytes = await readFile(path), functions = inspectWasm(bytes).functions;
  assert(functions.some(f => !f.name.startsWith('unnamed:')), 'retain function names for this check');
  const names = demangle(functions.map(f => f.name));
  return { names, bytes };
};
if (import.meta.main) {
  const seedAt = process.argv.indexOf('--seed');
  const paths = process.argv.slice(2).filter((_, at) => at !== seedAt - 2 && at !== seedAt - 1);
  assert(paths.length > 0, 'pass at least one built wasm');
  if (seedAt >= 0) {
    const seedPath = process.argv[seedAt + 1];
    assert(seedPath && !seedPath.startsWith('--'), '--seed requires a genuinely post-linked wasm path');
    const { names, bytes } = await linkedNames(seedPath);
    assert.throws(() => assertNoPost(names, bytes), /effect-free wasm links post code/);
    console.log(`PASS genuinely linked post seed refused: ${seedPath}`);
  }
  for (const path of paths) {
    const { names, bytes } = await linkedNames(path);
    assertNoPost(names, bytes);
    console.log(`PASS no post linked: ${path}`);
  }
}
