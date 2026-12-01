import { assertBunVersion } from '../../../../web/bun-pin.mjs';
assertBunVersion();
import { cargoArtifact } from '../../../../scripts/artifact.mjs';
import { execFileSync } from 'node:child_process';

const args = process.argv.slice(2);
const native = args[0] === '--native', wasm = args[0] === '--wasm';
async function build() {
  const examples = ['planar_digest', 'spatial_digest'].map(name => wasm ? name + '_wasm' : name);
  const selectors = examples.map(name => ({ name, kind: 'example', executable: native, extension: 'wasm' }));
  return cargoArtifact(['build', '--quiet', '--release', '--manifest-path', 'game/Cargo.toml',
    '-p', 'exact-game-physics-2d', '-p', 'exact-game-physics-3d',
    ...examples.flatMap(name => ['--example', name]), ...args.slice(1)], selectors);
}
const [planar, spatial] = native || wasm ? await build() : args;
const hex = (value) => '0x' + BigInt.asUintN(64, value).toString(16).padStart(16, '0');
const packs = [];
for (const [dimension, path] of [['2d', planar], ['3d', spatial]]) {
  if (native) {
    const [digest, ...whole] = execFileSync(path, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] }).trimEnd().split('\n');
    console.log(dimension, digest);
    packs.push(...whole.map(pack => `${dimension}-packs ${pack}`));
    continue;
  }
  const { instance } = await WebAssembly.instantiate(await Bun.file(path).arrayBuffer());
  const names = ['physics_digest', 'physics_swept_digest', 'physics_query_digest', 'physics_game_digest'];
  if (dimension === '3d') names.push('physics_prism_digest', 'physics_point_hull_digest', 'physics_free_digest');
  names.push('physics_obstacle_digest');
  if (dimension === '3d') console.error('heightfield', hex(instance.exports.physics_heightfield_digest()));
  console.log([dimension, ...names.map(name => hex(instance.exports[name]()))].join(' '));
  const pack = instance.exports.physics_packs_digest;
  if (pack) packs.push(`${dimension}-packs ${hex(pack())}`);
}
for (const line of packs) console.log(line);
