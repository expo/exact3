// Each mutation changes the game's declaration; the acceptance stays unchanged.
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';

const path = 'game/fixtures/lantern-field/src/lib.rs';
const original = await readFile(path, 'utf8');
const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function check() {
  const p = Bun.spawn(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-lantern-field', '--test', 'sparks'], { env, stdout: 'pipe', stderr: 'pipe' });
  const [stdout, stderr, status] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited]);
  return { status, text: stdout + stderr };
}
try {
  assert.equal((await check()).status, 0, 'unmutated sparks acceptance');
  for (const [from, to, why] of [
    ['.at(rang_at)', '.at(w.tick())', 'burst does not retain its cause and layer'],
    ['rang_at.0 > 0 || round.bell_cooldown > 0', 'rang_at.0 > 0', 'bell has no burst'],
    ['(round.bell_at.0 > 0 || round.bell_cooldown > 0)', 'round.bell_at.0 > 0', 'bell has no circle'],
  ]) {
    assert(original.includes(from), `seed matched nothing: ${from}`);
    await writeFile(path, original.replace(from, to));
    const result = await check();
    assert.notEqual(result.status, 0, 'the acceptance passed a broken declaration');
    assert(result.text.includes(why), result.text);
    console.log(`PASS source mutation refused: ${why}`);
  }
} finally {
  await writeFile(path, original);
}
assert.equal((await check()).status, 0, 'restored sparks acceptance');
