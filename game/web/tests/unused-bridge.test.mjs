import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { assertDeliveryPreserved, bundleJs, bundleScripts, soundGate, pageSeams, protocolOf, stripRingFixture } from '../build.mjs';
import { devicePage } from './device-harness.mjs';

// Each name is written only in the bridge's script, so a bundle built without the bridge that holds one
// kept bridge code. What a page without the bridge pays in bytes is held by the pages' records.
const NAMES = ['onPublish', 'onMessage', 'keyTarget', 'publishedAck', 'inputTaken', 'bridge_'];
const inputs = {
  './host.mjs': 'game/web/host.mjs', './worker.mjs': 'game/web/worker.mjs',
  './wire.mjs': 'game/web/wire.mjs', './refusal.mjs': 'game/web/refusal.mjs', './record.mjs': 'game/web/record.mjs',
  './ring/ring.mjs': 'gpu/ring/ring.mjs', './ring/command-reader.mjs': 'gpu/ring/command-reader.mjs',
  './ring/reply-schema.mjs': 'gpu/ring/reply-schema.mjs', './ring/shared/replies.mjs': 'gpu/web/shared/replies.mjs',
};
async function pageSources(messages) {
  const sources = Object.fromEntries(await Promise.all(Object.entries(inputs).map(async ([id, path]) => [id, await readFile(path, 'utf8')])));
  sources['./schema.mjs'] = 'export const input = {}; export const argumentsShape = {}; export const tickRate = 60; export const seed = 1n;';
  sources['./protocol.mjs'] = `export const messages = ${JSON.stringify(messages)};`;
  sources['./ring/ring.mjs'] = stripRingFixture(sources['./ring/ring.mjs']);
  return sources;
}
const table = JSON.parse(await readFile('game/web/messages.json', 'utf8'));
async function bundles(seed) {
  const sources = await pageSources(protocolOf(table));
  pageSeams(sources, { keys: { KeyD: 'move' }, startText: '{}' });
  for (const name of ['./host.mjs', './worker.mjs', './wire.mjs']) {
    assert(name === './wire.mjs' || NAMES.some(n => sources[name].includes(n)), `${name}: the source names the bridge`);
    // The seed leaves the bridge on in the host, as a gate that stopped deciding would.
    const source = seed === 'on' && name === './host.mjs' ? sources[name].replace(/\bBRIDGE\b/g, 'true') : sources[name];
    sources[name] = soundGate(source, false).replace('function encode(value, shape, bytes)', 'function encode(value, shape)');
  }
  const scripts = await bundleScripts(sources, {});
  assert.deepEqual(scripts.map(b => b.main.file), ['host.mjs', 'worker.mjs']);
  for (const { main } of scripts) {
    const kept = NAMES.filter(name => main.code.includes(name));
    assert.deepEqual(kept, [], `${main.file}: a page with no bridge ships none of its script`);
  }
}
test('a page with no bridge ships none of its script', () => bundles());
test('seeded: a bridge left on in the host is refused', () => assert.rejects(bundles('on'), /ships none of its script/));

for (const capabilities of [[], ['bridge'], ['devices'], ['devices', 'pointerLock'], ['devices', 'bridge'], ['devices', 'bridge', 'pointerLock']]) {
  test(`delivery preserves input at each endpoint with ${capabilities.join(' and ') || 'plain keys'}`, async () => {
    const devices = capabilities.includes('devices'), bridge = capabilities.includes('bridge'), pointerLock = capabilities.includes('pointerLock');
    const messages = protocolOf(table, capabilities), sources = await pageSources(messages);
    pageSeams(sources, { devices, pointerLock, keys: devices ? undefined : { KeyD: 'act' }, startText: '{}' });
    if (bridge) {
      sources['./schema.mjs'] += "export const actions = ['act'], messagesIn = {topic:'U8'}, messagesOut = {}, publications = {}, bridgeWire = {};";
      sources['./host.mjs'] = sources['./host.mjs'].replace('/* BRIDGE_IMPORTS */', "import { encode, decode, encodedSize } from './wire.mjs'; import { publications, messagesIn, messagesOut, bridgeWire, actions } from './schema.mjs';");
      sources['./worker.mjs'] = sources['./worker.mjs'].replace('/* BRIDGE_IMPORTS */', "import { decode } from './wire.mjs'; import { messagesIn } from './schema.mjs';");
    }
    for (const id of ['./host.mjs', './worker.mjs', './wire.mjs']) sources[id] = soundGate(sources[id], false, false, false, bridge);
    const [host, worker] = (await bundleScripts(sources, {})).map(b => b.main.code);
    const check = (h, w) => assertDeliveryPreserved(h, w, messages, ['open'], ['input'], { devices, bridge });
    check(host, worker);

    // Leave the protocol table, the Wasm input call and the GPU's unrelated kind fields intact.
    const refuse = async (id, from, to, reason) => {
      const changed = sources[id].replace(from, to);
      assert.notEqual(changed, sources[id]);
      const broken = (await bundleJs(id, { ...sources, [id]: changed })).main.code;
      assert.throws(() => id === './host.mjs' ? check(broken, worker) : check(host, broken), reason);
    };
    await refuse('./worker.mjs', "case 'input':", "case 'other':", /worker\.mjs lost .*input/);
    await refuse('./worker.mjs', 'kind: data.kind', 'kind: data.other', /worker\.mjs lost .*kind/);
    await refuse('./worker.mjs', /if \(Number\.isFinite\(data\.at\)[^;]+;/, '', /worker\.mjs lost .*input.*\bat\b/);
    await refuse('./host.mjs', 'data.result', 'data.other', /host\.mjs lost .*result/);
    if (devices) {
      await refuse('./worker.mjs', 'data.event', 'data.other', /worker\.mjs lost .*event/);
      await refuse('./worker.mjs', /at = Number\.isFinite\(data\.at\)[^;]+;/, 'at = 0;', /worker\.mjs lost .*device.*\bat\b/);
      await refuse('./worker.mjs', "case 'device':", "case 'other':", /worker\.mjs lost .*device/);
      await refuse('./host.mjs', "device = (event, e) => request('device'", "device = (event, e) => request('other'", /host\.mjs lost .*device/);
      await refuse('./host.mjs', '{ rows }', '{ other: rows }', /host\.mjs lost .*rows/);
      await refuse('./host.mjs', 'at: Number.isFinite', 'other: Number.isFinite', /host\.mjs lost .*\bat\b/);
    } else {
      await refuse('./host.mjs', "request('input', { kind,", "request('other', { kind,", /host\.mjs lost .*input/);
      await refuse('./host.mjs', "request('input', { kind,", "request('input', { other: kind,", /host\.mjs lost .*kind/);
    }
    if (pointerLock) {
      await refuse('./host.mjs', "'pointerWanted'", "'other'", /host\.mjs lost .*pointerWanted/);
      await refuse('./host.mjs', 'want(data.value, data.world)', 'want(data.value, data.other)', /host\.mjs lost .*pointerWanted.*world/);
      await refuse('./worker.mjs', '{value, world}', '{value, other: world}', /worker\.mjs lost .*pointerWanted.*world/);
    }
    if (bridge) {
      await refuse('./host.mjs', "request('input', { kind: { name: 'Message'", "request('other', { kind: { name: 'Message'", /host\.mjs lost .*input/);
      await refuse('./host.mjs', "kind: { name: 'Message'", "other: { name: 'Message'", /host\.mjs lost .*kind/);
      await refuse('./host.mjs', 'topic, payload } }, at:', 'topic, payload } }, other:', /host\.mjs lost .*send.*\bat\b/);
      await refuse('./host.mjs', /, at: performance\.now\(\) \}\);/, ' });', /host\.mjs lost .*action.*\bat\b/);
      const route = devices ? "request('device'" : "request('input'";
      await refuse('./host.mjs', 'Promise.resolve() : ' + route, "Promise.resolve() : request('other'", /host\.mjs lost .*(device|input)/);
    }

    // Bind the bundled entry to the harness's canvas and worker doubles.
    const mutate = () => 'const OffscreenCanvas = Object;\n' + host.replace(/export\{([\w$]+) as open\};/, 'const open = $1;');
    const page = await devicePage({ devices, bridge, pointerLock, mutate });
    const sent = () => page.sent.map(m => [m.type, (m.event ?? m.kind).name]);
    try {
      page.clear();
      page.canvas.dispatch('keydown', { code: 'KeyD' });
      page.canvas.dispatch('keyup', { code: 'KeyD' });
      const keys = [['input', 'Pressed'], ['input', 'Released']];
      assert.deepEqual(sent(), devices ? [['device', 'Key'], ['device', 'Key']] : keys);
      if (!bridge) return;
      page.clear();
      await page.game.press('act');
      await page.game.release('act');
      await page.game.send('topic', 1);
      const actions = devices ? [['device', 'Action'], ['device', 'Action']] : keys;
      assert.deepEqual(sent(), [...actions, ['input', 'Message']]);
    } finally { await page.game.close(); }
  });
}

const entries = Object.fromEntries(['host', 'embed', 'worker', 'worklet'].map(name =>
  [`./${name}.mjs`, `export const name = '${name}';`]));

function checkBundles(groups) {
  assert.deepEqual(groups.map(chunks => chunks.map(c => c.file).sort()),
    [['embed.mjs', 'host.mjs'], ['worker.mjs'], ['worklet.mjs']], 'unexpected entry grouping');
}
async function entryGroups() {
  return (await bundleScripts(entries, { embed: true, heard: true })).map(b => b.chunks);
}
test('the embedded entry shares the host bundle and audio has its own worklet', async () => {
  checkBundles(await entryGroups());
});
test('seeded: a separate embedded entry is refused', async () => {
  const [host, worker, worklet] = await entryGroups();
  assert.throws(() => checkBundles([...host.map(c => [c]), worker, worklet]), /unexpected entry grouping/);
});
test('seeded: a worklet bundled with the worker is refused', async () => {
  const [host, worker, worklet] = await entryGroups();
  assert.throws(() => checkBundles([host, [...worker, ...worklet]]), /unexpected entry grouping/);
});

test('a device page without gamepads bundles identically with the gate deleted', async () => {
  const { gateSeams } = await import('../build.mjs');
  const sources = await pageSources(protocolOf(table, ['bridge', 'devices']));
  const { gamepad } = gateSeams(sources, { devices: true, startText: '{}', gamepad: false }, false, false, true);
  const bare = { ...sources };
  for (const [id, [, deleted]] of Object.entries(gamepad)) bare[id] = deleted;
  const bundle = async files => (await bundleScripts(files, {})).map(b => b.chunks.map(c => [c.file, c.code]));
  const shipped = await bundle(sources);
  assert.deepEqual(shipped, await bundle(bare));
  for (const [, code] of shipped.flat()) assert.doesNotMatch(code, /devices_pad_|getGamepads|gamepaddisconnected|gamepadShape/);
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
