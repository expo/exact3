// `game ship` (LLP 1183.009 O4), the one command of a game's directory that builds
// deliveries. It is apart from the others so that their checks link no page build.
import { existsSync, readdirSync, readFileSync, realpathSync } from 'node:fs';
import { join } from 'node:path';
import { cargoEnv } from './line.mjs';
import { deliveries, prove, run, test } from './tool.mjs';

/** What a first stable record may read over `tier`: what the engine's records allow its starter
 * of that tier, which is the prebuilt std every stable page carries. */
export async function stableAllowance(engine, tier) {
  const records = JSON.parse(readFileSync(join(engine, 'game/web/bytes-recorded.json'), 'utf8'));
  for (const kind of readdirSync(join(engine, 'game/starter')).filter(kind => existsSync(join(engine, 'game/starter', kind, 'page.mjs'))).sort()) {
    const starter = (await import(join(engine, 'game/starter', kind, 'page.mjs'))).default;
    const allowed = records[starter.record?.stable || `${starter.name}-stable`]?.tierAllowance;
    if (starter.tier === tier && allowed) return ['--record-allowance', String(allowed.bytes), allowed.for];
  }
  return [];
}

/** `game ship`: `test`, `prove`, then the delivery pages on stable and on the pinned nightly,
 * held to their tier and to the game's records; a game's first delivery is its first record. */
export async function ship(game, checks = [], seams = {}) {
  await test(game, [], seams);
  await prove(game, [], seams);
  const engine = realpathSync(game.engine), page = (await import(join(game.dir, 'page.mjs'))).default;
  const allowance = game.own ? await stableAllowance(engine, page.tier) : [];
  for (const delivery of deliveries(game, allowance, checks)) {
    await run([process.execPath, 'game/web/build.mjs', ...delivery], { cwd: engine, env: cargoEnv(game, [], seams.env) });
  }
  if (!checks.length) console.log('ship: WebGPU unchecked. Run ./game ship --webgpu hardware or ./game ship --webgpu software to check both releases.');
  console.log(`ship: publish ${join(game.dir, page.dist ?? 'web/dist')}`);
}
