import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// Run after the page's wasm build; inspect data and named functions before stripping.
import { demangle } from '../../web/build-ledger.mjs';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import { homedir } from 'node:os';
import { resolve } from 'node:path';
import { inspectWasm } from '../../../gpu/ring/tests/wasm-bytes.mjs';
import { cargoArtifact } from '../../scripts/artifact.mjs';

const seed = process.argv.includes('--seed')
  ? 'shape'
  : process.argv.includes('--seed-text')
    ? 'text'
    : process.argv.includes('--seed-pixel')
      ? 'pixel'
      : process.argv.includes('--seed-module')
        ? 'module'
      : '';
const more = {};
if (seed) {
  const sysroot = execFileSync('rustc', ['--print', 'sysroot'], { encoding: 'utf8' }).trim();
  const flags = [[homedir(), '/home'], [resolve('.'), '/src'], [sysroot, '/rust/sysroot']].map(([a,b]) => `--remap-path-prefix=${a}=${b}`);
  flags.push(`--cfg=exact_2d_seed_${seed}`);
  more.CARGO_ENCODED_RUSTFLAGS = flags.join('\x1f');
}
const path = await cargoArtifact(['build', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-web-fixture', '--target', 'wasm32-unknown-unknown', '--release', '--locked'], { name: 'exact_game_web_fixture', kind: 'cdylib', extension: 'wasm' }, {
  env: { CARGO_TARGET_DIR: resolve('game/web/target'), CARGO_PROFILE_RELEASE_STRIP: 'debuginfo', CARGO_PROFILE_RELEASE_OPT_LEVEL: 'z', ...more },
});
const bytes = await readFile(path);
const functions = inspectWasm(bytes).functions;
assert(functions.some(f => !f.name.startsWith('unnamed:')), 'build with function names retained');
const names = demangle(functions.map(f => f.name));
const markers = [
  ['shape shader', Buffer.from('fn sdf_box')],
  ['shape geometry', Buffer.from('E0205')],
  ['digit bitmap', Buffer.from([14,17,19,21,25,17,14,4,12,4,4,4,4,14])],
  ['number formatter', Buffer.from('integer seconds')],
  ['digit shader', Buffer.from('var digit_atlas:')],
  ['printable glyph bitmap', Buffer.from([14,17,17,31,17,17,17,30,17,17,30,17,17,30])],
  ['text shader', Buffer.from('var text_atlas:')],
  ['pixel-art shader', Buffer.from('PixelView2d')],
  ['pixel clear shader', Buffer.from('struct Clear { colour: vec4f }')],
];
const failures = markers.filter(([, marker]) => bytes.includes(marker)).map(([name]) => name);
const forbidden = [
  'exact_game_2d::text::', 'exact_game_2d::pixel::', 'exact_game_2d::shapes::',
  'exact_game_2d::numbers::', 'exact_game_2d::font::', 'exact_game_render_core::pixel::',
];
for (const path of forbidden) {
  if (names.some(n => n.includes(path))) failures.push(`module ${path}`);
}
const check = () => assert.deepEqual(failures, [], 'sprite-only wasm links optional kind code');
if (seed) {
  assert.throws(check, /sprite-only wasm links optional kind code/);
  if (seed === 'shape') assert(failures.includes('shape shader') && failures.includes('shape geometry'), 'base producer seed links the shape implementation');
  if (seed === 'text') assert(failures.includes('text shader') && failures.includes('printable glyph bitmap'), 'base producer seed links the text implementation');
  if (seed === 'pixel') assert(failures.includes('pixel-art shader') && failures.includes('module exact_game_render_core::pixel::'), 'base producer seed links the pixel-art implementation');
  if (seed === 'module') assert(failures.includes('module exact_game_2d::text::'), 'an unlisted helper under an optional module escaped');
  console.log(`PASS seeded linked-kinds refused: ${failures.join(', ')}`);
} else {
  check();
  console.log('PASS linked-kinds: shape, number, text and pixel-art data and symbols absent');
}
