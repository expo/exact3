import '../bun-pin.mjs';
// Hourly: a real delivery module refuses messages at the host ABI and pending-save doors.
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { build } from '../build.mjs';
import { encode } from '../wire.mjs';
import { assertNoDevelopment } from '../development-scan.mjs';

const { make } = await import('../../fixtures/plant-life/art/pin.mjs');
make('game/fixtures/plant-life/assets/art');
const development = await build(['--game', 'plant-life', '--development']);
const heldDescription = await readFile(development.description);
const { dist } = await build(['--game', 'plant-life', ...process.argv.slice(2)]);
assert.deepEqual(await readFile(development.description), heldDescription, 'a delivery build preserves the serving development description');
if (process.env.GAME_COMMAND_DESCRIPTION_SEED) process.exit(0);
async function descriptionHasNoCommands() {
  const description = 'game/target/exact_game_plant_life.look-description';
  const input = `describe ${description.length} 0 0\n${description}\n.\n`;
  const child = Bun.spawn(['cargo', 'run', '--release', '--quiet', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-scene-text', '--bin', 'scene-check', '--', '--resident'], { stdin: new Blob([input]), stdout: 'pipe', stderr: 'inherit' });
  const text = await new Response(child.stdout).text();
  assert.equal(await child.exited, 0);
  const answer = JSON.parse(text.trim());
  assert.equal(answer.ok, true, text);
  assert.deepEqual(answer.commands, [], 'a delivery bake declares no commands');
}
await descriptionHasNoCommands();
const child = Bun.spawn(['cargo', 'run', '-q', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-plant-life', '--example', 'schema'], { stdout: 'pipe', stderr: 'inherit' });
const source = await new Response(child.stdout).text();
assert.equal(await child.exited, 0);
const schema = await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'));
const bytes = await readFile(`${dist}/fixture.wasm`);
assertNoDevelopment('fixture.wasm', bytes, schema.developmentCommands);
const { instance: { exports: e } } = await WebAssembly.instantiate(bytes, {});
const session = e.session_new(0, 1n);
const put = bytes => { const at = e.allocate(session, bytes.length); new Uint8Array(e.memory.buffer, at, bytes.length).set(bytes); };
const output = () => Buffer.from(new Uint8Array(e.memory.buffer, e.output(session), e.output_len(session)));
const save = () => { assert.equal(e.save(session), 0); return output(); };
const refused = () => {
  const message = Buffer.from(new Uint8Array(e.memory.buffer, e.message(session), e.message_len(session)));
  assert(message.includes(Buffer.from('E0760')), `reserved input returns E0760: ${message.toString('hex')}`);
  assert.equal(e.panicked(session), 0, 'outside input never poisons the session');
};
try {
  const facts = await readFile(`${dist}/assets/facts`), supplied = Buffer.alloc(16);
  supplied.writeUInt32LE(1); supplied.writeBigUInt64LE(e.pictures_facts(session), 4); supplied.writeUInt32LE(facts.length, 12);
  put(Buffer.concat([supplied, facts, encode({ paused: false, placement: { name: 'World' }, seeded: { name: 'None' } }, schema.argumentsShape), encode(schema.seed, 'U64')]));
  assert.equal(e.make(session), 0, "the delivery starts from its baked facts and arguments");
  const before = save(), topic = schema.developmentCommands[0] + 'unknown';
  const event = topic => encode({ at: 0n, player: 0, kind: { name: 'Message', 0: { topic, payload: [] } } }, schema.input);
  put(event(topic));
  assert.equal(e.input(session), 1); refused();
  assert.deepEqual(save(), before);
  const ordinary = '?' + topic.slice(1);
  put(event(ordinary)); assert.equal(e.input(session), 0);
  const pending = save(), crafted = Buffer.from(pending), at = crafted.indexOf(ordinary);
  assert(at >= 0); crafted.write(topic, at);
  put(crafted); assert.equal(e.load(session), 1); refused();
  assert.deepEqual(save(), pending);
  console.log('wasm delivery: live and pending messages return E0760, retain state and never panic');
} finally { e.session_free(session); }
const file = 'game/dev/content.mjs', original = await readFile(file, 'utf8');
try {
  const broken = original.replaceAll("['cargo', 'run', ...(development ? [] : ['--release']),", "['cargo', 'run',");
  assert.notEqual(broken, original);
  await writeFile(file, broken);
  const child = Bun.spawn([process.execPath, 'game/web/build.mjs', '--game', 'plant-life', ...process.argv.slice(2)], { stdout: 'ignore', stderr: 'inherit' });
  assert.equal(await child.exited, 0);
  await assert.rejects(descriptionHasNoCommands(), /a delivery bake declares no commands/);
  console.log('delivery bake: no commands; development description seed: refused');
} finally { await writeFile(file, original); }
try {
  const shared = original.replace("stem + '.look-description'", "resolve(place.scratch, game.wasm + '.look-description')");
  assert.notEqual(shared, original);
  await writeFile(file, shared);
  const child = Bun.spawn([process.execPath, import.meta.path, ...process.argv.slice(2)], { env: { ...process.env, GAME_COMMAND_DESCRIPTION_SEED: '1' }, stdout: 'ignore', stderr: 'pipe' });
  const error = await new Response(child.stderr).text();
  assert.notEqual(await child.exited, 0);
  assert.match(error, /a delivery build preserves the serving development description/);
  console.log('delivery bake: serving development description retained; shared-path seed: refused');
} finally { await writeFile(file, original); }
