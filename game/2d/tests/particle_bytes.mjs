// A constant 24-slot effect with no history pays for neither a compiler nor a ring.
import assert from 'node:assert/strict';
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { resolve } from 'node:path';
import { brotliCompressSync } from 'node:zlib';
import { optimizeWasm } from '../../scripts/optimizer.mjs';
import { ledger, stripNames } from '../../web/build-ledger.mjs';

const dir = resolve('game/target/particle-bytes');
function noRuntimeTableOrRing(reading) {
  const functions = reading.functions.filter(f =>
    /exact_game_fx::effect::compile|exact_game_fx::effect::Table>::build|exact_game_fx::effect::Compiled>::payload|exact_game_fx::history::Ring>::/.test(f.name));
  assert.deepEqual(functions, [], 'constant effects retain runtime compilation, effect packing or ring methods');
}
if (process.argv.includes('--read')) {
  noRuntimeTableOrRing(JSON.parse(await readFile(process.argv[process.argv.indexOf('--read') + 1], 'utf8')));
} else {
  await mkdir(dir, { recursive: true });
  async function build(name, cfg) {
    const p = Bun.spawn(['cargo', 'build', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-2d', '--example', 'particles_wasm', '--target', 'wasm32-unknown-unknown'], {
      env: { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0', RUSTFLAGS: `--cfg exact_particles_small ${cfg}` }, stdout: 'inherit', stderr: 'inherit',
    });
    assert.equal(await p.exited, 0);
    const bytes = await optimizeWasm('game/target/wasm32-unknown-unknown/release/examples/particles_wasm.wasm', false);
    const reading = ledger(bytes), shipped = stripNames(bytes);
    await writeFile(`${dir}/${name}-ledger.json`, JSON.stringify(reading));
    await writeFile(`${dir}/${name}.wasm`, bytes);
    const result = { name, raw: shipped.length, brotli: brotliCompressSync(shipped).length, reading };
    console.log(JSON.stringify({ ...result, reading: reading.rows }));
    return result;
  }
  const installed = await build('installed', '');
  noRuntimeTableOrRing(installed.reading);
  const absent = await build('absent', '--cfg exact_particles_unused');
  const cost = installed.brotli - absent.brotli;
  assert(cost <= 13_464, `constant particle kind is ${cost} compressed bytes; ceiling 13464`);
  console.log(JSON.stringify({ addedByConstantKind: { raw: installed.raw - absent.raw, brotli: cost } }));
  for (const seed of ['runtime', 'ring']) {
    const mutant = await build(seed, `--cfg exact_particles_${seed}`);
    assert.throws(() => noRuntimeTableOrRing(mutant.reading), /constant effects retain/);
    console.log(`PASS ${seed} production seed refused`);
  }
}
