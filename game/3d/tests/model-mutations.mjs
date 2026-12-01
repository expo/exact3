import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
// Source mutations execute the same acceptance through the production sync and bake.
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';

const model = 'game/3d/src/models.rs', bake = 'game/asset-bake/src/gltf.rs';
const lifecycle = ['exact-game-3d', 'suite', 'model_lifecycle::replacing_models_and_removing_restoring_overrides_keeps_each_part'];
const normal = ['exact-game-asset-bake', 'gltf', 'mirrored_nodes_reverse_winding_and_use_the_inverse_normal_transform'];
const cases = [
  ['override payload retained', model, 'own.filter(|p| Some(*p) != payload)', 'own.filter(|_| false)', lifecycle, 'removing an override must free its private payload'],
  ['missing part', model, 'm.payloads.iter().enumerate()', 'm.payloads.iter().take(1).enumerate()', lifecycle, 'all three parts must draw'],
  ['override skipped', model, 'let overrides = set.contains(&true);', 'let overrides = false;', lifecycle, 'all parts must share one private override'],
  ['override removal skipped', model, 'let overrides = set.contains(&true);', 'let overrides = set.contains(&true); if !overrides && had.is_some() { continue; }', lifecycle, 'removing an override must restore each shared material'],
  ['replacement leaves old parts', model, 'previous.filter(|i| Some(*i) != next)', 'previous.filter(|_| false)', lifecycle, 'model replacement must retire old parts'],
  ['refusal after removal', model, 'let next = look.map(|look| {', 'if look.is_some_and(|look| look.material == 1) { out.remove(owner, 3); } let next = look.map(|look| {', lifecycle, 'invalid override must refuse before changing any part'],
  ['forward normal', bake, 'inverse[j * 4] * n[0] + inverse[j * 4 + 1] * n[1] + inverse[j * 4 + 2] * n[2]', 'world[j] * n[0] + world[j + 4] * n[1] + world[j + 8] * n[2]', normal, 'assertion `left == right` failed'],
  ['untransformed normal', bake, 'inverse[j * 4] * n[0] + inverse[j * 4 + 1] * n[1] + inverse[j * 4 + 2] * n[2]', 'n[j]', normal, 'assertion `left == right` failed'],
  ['model path omitted', 'game/asset-bake/src/bake.rs', 'h.bytes(p.as_bytes());', '', ['exact-game-asset-bake', 'gltf', 'identical_models_in_different_folders_keep_their_own_picture_when_warm'], 'assertion `left == right` failed'],
];
const env = { ...process.env, CARGO_BUILD_JOBS: '4', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_INCREMENTAL: '0' };
async function run([crate, suite, test]) {
  const child = Bun.spawn(['cargo', 'test', '--manifest-path', 'game/Cargo.toml', '-p', crate, '--test', suite, test, '--', '--exact'], { env, stdout: 'pipe', stderr: 'pipe' });
  const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
  return { code, text: out + err };
}
for (const [name, path, from, to, command, refusal] of cases) {
  const original = await readFile(path, 'utf8');
  // The lifecycle scene uses the rigid producer. The animated producer has its own checks.
  const target = path === model ? original.split('\nmod animated_state {')[0] : original;
  assert.equal(target.split(from).length, 2, `${name}: one mutation target`);
  try {
    await writeFile(path, original.replace(from, to));
    const result = await run(command);
    assert(result.code !== 0 && result.text.includes(refusal), `${name} escaped or failed before acceptance:\n${result.text}`);
    console.log(`${name}: REFUSED by ${command[2]}`);
  } finally { await writeFile(path, original); }
}
for (const command of [lifecycle, normal]) {
  const result = await run(command);
  assert.equal(result.code, 0, result.text);
}
