import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { bundleJs, gateSeams, soundGate, pageSeams, protocolOf, stripRingFixture } from '../build.mjs';

// Each name is written only in the bridge's script, so a bundle built without the bridge that holds one
// kept bridge code. What a page without the bridge pays in bytes is held by the pages' records.
const NAMES = ['onPublish', 'onMessage', 'keyTarget', 'publishedAck', 'inputTaken', 'bridge_'];
const inputs = {
  './host.mjs': 'game/web/host.mjs', './worker.mjs': 'game/web/worker.mjs',
  './wire.mjs': 'game/web/wire.mjs', './refusal.mjs': 'game/web/refusal.mjs', './record.mjs': 'game/web/record.mjs',
  './ring/ring.mjs': 'gpu/ring/ring.mjs', './ring/command-reader.mjs': 'gpu/ring/command-reader.mjs',
  './ring/reply-schema.mjs': 'gpu/ring/reply-schema.mjs', './ring/shared/replies.mjs': 'gpu/web/shared/replies.mjs',
};
async function modules() {
  const sources = Object.fromEntries(await Promise.all(Object.entries(inputs).map(async ([id, path]) => [id, await readFile(path, 'utf8')])));
  sources['./schema.mjs'] = 'export const input = {}; export const argumentsShape = {}; export const tickRate = 60; export const seed = 1n;';
  sources['./protocol.mjs'] = `export const messages = ${JSON.stringify(protocolOf(JSON.parse(await readFile('game/web/messages.json', 'utf8'))))};`;
  sources['./ring/ring.mjs'] = stripRingFixture(sources['./ring/ring.mjs']);
  return sources;
}
async function bundles(seed) {
  const sources = await modules();
  pageSeams(sources, { keys: { KeyD: 'move' }, startText: '{}' });
  for (const name of ['./host.mjs', './worker.mjs', './wire.mjs']) {
    assert(name === './wire.mjs' || NAMES.some(n => sources[name].includes(n)), `${name}: the source names the bridge`);
    // The seed leaves the bridge on in the host, as a gate that stopped deciding would.
    const source = seed === 'on' && name === './host.mjs' ? sources[name].replace(/\bBRIDGE\b/g, 'true') : sources[name];
    sources[name] = soundGate(source, false).replace('function encode(value, shape, bytes)', 'function encode(value, shape)');
  }
  for (const kind of ['host', 'worker']) {
    const { main } = await bundleJs(`./${kind}.mjs`, sources);
    const kept = NAMES.filter(name => main.code.includes(name));
    assert.deepEqual(kept, [], `${kind}: a page with no bridge ships none of its script`);
  }
}
test('a page with no bridge ships none of its script', () => bundles());
test('seeded: a bridge left on in the host is refused', () => assert.rejects(bundles('on'), /ships none of its script/));

test('a device page without gamepads bundles identically with the gate deleted', async () => {
  const sources = await modules();
  const { gamepad } = gateSeams(sources, { devices: true, startText: '{}', gamepad: false }, false, false, true);
  const bare = { ...sources };
  for (const [id, [, deleted]] of Object.entries(gamepad)) bare[id] = deleted;
  for (const entry of ['./host.mjs', './worker.mjs']) {
    const bundle = async files => (await bundleJs(entry, files)).chunks.map(chunk => [chunk.file, chunk.code]);
    const shipped = await bundle(sources);
    assert.deepEqual(shipped, await bundle(bare));
    for (const [, code] of shipped) assert.doesNotMatch(code, /devices_pad_|getGamepads|gamepaddisconnected|gamepadShape/);
  }
});

async function unusedWasm(seed) {
  const { assertNoPublicationCode } = await import('../build.mjs');
  const ledger = JSON.parse(await readFile('game/web/dist/ledger.json', 'utf8'));
  const names = ledger.functions.map(row => row.name);
  if (seed) names.push('exact_game_core::publish::publication_limit');
  assertNoPublicationCode(names);
}
test('a page without publications retains no limit or packet function in its wasm ledger', () => unusedWasm());
test('seeded publication limit linked by an unused page is refused', () => assert.rejects(unusedWasm(true), /publication code/));
