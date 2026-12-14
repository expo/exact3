import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, test } from 'bun:test';
import { assertNoDeliveryQueue, protocolOf, withoutSound } from '../build.mjs';
import { sentences } from '../sound.mjs';
import { assertMessagesCovered, assertMessagesRun, messageDrivers, RUN_BY_A_GAME } from './messages.mjs';
import { assertSeedsExpected, expectations, refusedAsExpected } from './seeds.mjs';
import { seeds } from './browser.mjs';
import { ownCopy } from '../../scripts/optimizer.mjs';

describe('the seed table', () => {
  test('every declared seed has its expected failure, and each expectation a declared seed', () => {
    assertSeedsExpected();
    // Seeds: a seed declared and not registered; an expectation for no declared seed.
    assert.throws(() => assertSeedsExpected([...seeds, 'sound-new']), /every declared seed has one expectation/);
    const { 'sound-swap': _, ...without } = expectations;
    assert.throws(() => assertSeedsExpected(seeds, without), /every declared seed has one expectation/);
    assert.throws(() => assertSeedsExpected(seeds.filter(s => s !== 'sound-swap')), /every declared seed has one expectation/);
  });
  test('sound-drop is refused for the failure the held check reports', async () => {
    const heard = await readFile('game/web/tests/heard.mjs', 'utf8');
    const message = heard.match(/`(the buffer the worklet wrote \(\$\{r\.fnv\}\)[^`]*)`/)[1].replace('${r.fnv}', '0123456789abcdef');
    const reason = `AssertionError: [{"name":"held","status":"FAIL","reason":"held: AssertionError: ${message}"}]`;
    assert(refusedAsExpected(expectations['sound-drop'], reason, ''));
    // Seed: the sentence the check reported before it named the buffer.
    assert(!refusedAsExpected(expectations['sound-drop'], reason.replace('the buffer the worklet wrote', 'what the worklet output'), ''));
  });
  test('a seed the build refuses is matched against what the build printed', () => {
    const reason = 'AssertionError: bun game/web/build.mjs --check --seed sound-rollback --game sounding';
    assert(refusedAsExpected(expectations['sound-rollback'], reason, 'AssertionError: a delivery holds what a check build alone may: sound_hold, sound_rewind'));
    assert(!refusedAsExpected(expectations['sound-rollback'], reason, 'AssertionError: something else'));
  });
  test('the runner refuses every unknown selector before starting a browser check', async () => {
    const child = Bun.spawn([process.execPath, 'game/web/tests/seeds.mjs', 'sound-drpo'], { stdout: 'pipe', stderr: 'pipe' });
    const [code, output] = await Promise.all([child.exited, new Response(child.stderr).text()]);
    assert.notEqual(code, 0);
    assert.match(output, /unknown seed selector.*sound-drpo.*fix: name one of/);
  });
});

describe('the protocol and its owners', () => {
  const diagnostics = { development: ['development'], frames: ['watchFrames', 'frameStats'] };
  const table = { start: { id: 'integer' }, sound: { id: 'integer', value: 'any', '@capability': 'sound' } };
  test('a page carries the messages no capability owns and those of its capabilities', () => {
    assert.deepEqual(protocolOf(table), { start: { id: 'integer' } });
    assert.deepEqual(protocolOf(table, ['sound']), { start: { id: 'integer' }, sound: { id: 'integer', value: 'any' } });
  });
  test('every message of messages.json is run on the page of its owner', async () => {
    const all = JSON.parse(await readFile('game/web/messages.json', 'utf8'));
    assertMessagesCovered(all);
    const base = Object.keys(all).filter(name => !all[name]['@capability']);
    const ran = { '': base, sound: ['sound'], bridge: ['published', 'publishedAck', 'inputTaken'], looks: ['looks'], ...diagnostics, devices: ['device', 'rebind'], pointerLock: ['pointerWanted'] };
    assertMessagesRun(all, ran);
    const chime = { ...all, chime: { id: 'integer', '@capability': 'sound' } };
    assert.throws(() => assertMessagesRun(chime, ran), /messages no page ran: chime/);
    assert.throws(() => assertMessagesRun(all, { ...ran, '': [...base, 'sound'], sound: [] }), /messages no page ran: sound/);
    for (const [owner, names] of Object.entries(diagnostics)) for (const name of names) {
      const missing = { ...ran, [owner]: names.filter(message => message !== name) };
      assert.throws(() => assertMessagesRun(all, missing), new RegExp(`messages no page ran: ${name};`));
    }
    assert.throws(() => assertMessagesRun(all, { ...ran, pointerLock: [] }), /messages no page ran: pointerWanted/);
    // And one with no driver at all.
    assert.throws(() => assertMessagesCovered(chime, messageDrivers), /every message in messages.json must have a round-trip check/);
  });
  test('a capability run by the check of a game is named with that check, which runs it and holds the law', async () => {
    const all = JSON.parse(await readFile('game/web/messages.json', 'utf8'));
    const base = Object.keys(all).filter(name => !all[name]['@capability']);
    const fixtures = { '': base, sound: ['sound'], bridge: ['published', 'publishedAck', 'inputTaken'], looks: ['looks'], ...diagnostics };
    assertMessagesRun(all, fixtures, Object.keys(RUN_BY_A_GAME));
    // Seed: the fixture check without the names of what a game's check runs.
    assert.throws(() => assertMessagesRun(all, fixtures), /messages no page ran: device, pointerWanted, rebind/);
    const owners = new Set(Object.values(all).map(m => m['@capability']).filter(Boolean));
    for (const [capability, check] of Object.entries(RUN_BY_A_GAME)) {
      assert(owners.has(capability), `${capability} owns no message of messages.json; fix: remove it from RUN_BY_A_GAME`);
      const source = await readFile(check, 'utf8'), names = source.match(new RegExp(`const (\\w+) = await ownedCases\\([^)]*, '${capability}'\\);`));
      assert(names, `${check} does not run the messages ${capability} owns; fix: call ownedCases on its page`);
      assert(source.includes(`{ ${capability}: Object.keys(${names[1]}) }`) && source.includes('assertMessagesRun('), `${check} does not hold the law for what it ran; fix: assertMessagesRun on the names it ran`);
    }
    // Seed: a capability named for a game's check that does not run it.
    const unread = await readFile(RUN_BY_A_GAME.devices, 'utf8');
    assert.equal(unread.replace("await ownedCases({ page }, messages, 'devices')", 'undefined').match(/await ownedCases\([^)]*, 'devices'\)/), null);
  });
});

describe('a page session reads refusals with its own table', () => {
  const code = Uint8Array.from([0, ...new TextEncoder().encode('E0459')]);
  const table = { E0459: { template: 'a `History` is the first command of its history\'s first batch', arguments: [] } };
  const run = async make => {
    let fetched = 0;
    const load = async () => { fetched++; return table; };
    const one = make(load), two = make(load);
    assert.equal(await one(code), table.E0459.template);
    await one(code); await two(code);
    return fetched;
  };
  test('one fetch for each session, kept across its refusals', async () => {
    assert.equal(await run(sentences), 2, 'each session fetches its table once');
    // Seed: a table kept by the module, shared by every session that imports it.
    let shared;
    const module = load => { const read = sentences(() => (shared ??= load())); return read; };
    assert.notEqual(await run(module), 2);
  });
});

describe('a refusal from the audio thread', () => {
  test('names a sound by its id, from the sidecar', async () => {
    const id = 0xc56db59bc28ce082n, bytes = new Uint8Array(1 + 5 + 9 + 9);
    bytes.set([0, ...new TextEncoder().encode('E0484'), 1]); new DataView(bytes.buffer).setBigUint64(7, id, true); bytes[15] = 1;
    const table = { E0484: { template: 'the one-shot of sound {sound:#018x} at pitch {pitch}/65536 never moves: raise its pitch', arguments: ['sound', 'pitch'] } };
    const read = sentences(async () => ({ ...table, names: { '0xc56db59bc28ce082': 'blip' } }));
    assert.equal(await read(bytes), 'the one-shot of sound `blip` at pitch 0/65536 never moves: raise its pitch');
    // Seed: a sidecar without the names leaves the id.
    assert.match(await sentences(async () => table)(bytes), /of sound 0xc56db59bc28ce082 at/);
  });
  test('fits the storage the worklet reserves for it', async () => {
    const rust = (await readFile('game/audio/src/refusal.rs', 'utf8')).match(/pub const RECEIPT: usize = (\d+);/)[1];
    const js = (await readFile('game/web/worklet.mjs', 'utf8')).match(/this\.receipt = new Uint8Array\((\d+)\)/)[1];
    assert.equal(js, rust);
  });
});

describe('a silent game links none of a reader', () => {
  test('a wasm that links the delivery queue is refused', () => {
    assertNoDeliveryQueue('drift', ['<exact_game_web::Session>::advance', 'session_free']);
    assert.throws(() => assertNoDeliveryQueue('drift', ['<exact_game_session::deliver::Deliveries>::deliver']), /drift makes no reader and its wasm links the delivery queue/);
  });
  test('the sound glue is deleted whole, in each form it is written in', async () => {
    for (const name of ['host.mjs', 'worker.mjs']) {
      const bare = withoutSound(await readFile(`game/web/${name}`, 'utf8'));
      const glue = /heard\??\.|heard = |sound\?\.|sound-worker|sound\.mjs/;
      assert(!glue.test(bare.replace(/\/\/.*$/gm, '')), `${name} keeps sound glue: ${bare.match(new RegExp(`.*(${glue.source}).*`))?.[0]}`);
    }
    assert.throws(() => withoutSound('const x = 1; while (SOUND) go();'), /an engine SOUND gate has no deletable form/);
  });
});

describe('the game module a page build reads', () => {
  test('is one reading: a copy of its own, which a later build of the same target does not change', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'own-copy-')), shared = join(dir, 'game.wasm');
    try {
      await writeFile(shared, 'the dry game');
      const own = await ownCopy(shared);
      // Another build of the same target replaces Cargo's file while this build is between its readings.
      await writeFile(shared, 'the filtered game');
      assert.notEqual(own, shared);
      assert.equal(await readFile(own, 'utf8'), 'the dry game');
    } finally { await rm(dir, { recursive: true, force: true }); }
    // The mixer is chosen from the bytes inspected and the page ships the bytes optimized: both must be that copy.
    const build = await readFile(new URL('../build.mjs', import.meta.url), 'utf8');
    assert.match(build, /const sourcePath = await ownCopy\(await wasmBuild\(game\.entry\)\);/);
    assert.equal(build.match(/wasmBuild\(game\.entry\)/g).length, 1, 'the game module is built and read in one place');
  });
});


test('only the check page requests the player counters and copies the worker ledger', async () => {
  const { soundCheck } = await import('./inject.mjs');
  const { compile } = await import('./lifecycle-cases.mjs');
  const sources = { './sound.mjs': await readFile('game/web/sound.mjs', 'utf8'), './sound-worker.mjs': await readFile('game/web/sound-worker.mjs', 'utf8') };
  const checked = soundCheck(sources);
  const words = new BigUint64Array([1n, 2n, 3n, 4n, 5n]);
  let reads = 0;
  const wasm = { memory: words, sound_new() {}, sound_open() {}, sound_count: (_, i) => BigInt(i), sound_keys: () => { reads++; return 0; }, sound_keys_len: () => words.length };
  const worker = src => compile(src, {}, 'worker')(wasm, 1, 60);
  worker(sources['./sound-worker.mjs']).message({ open: 48000 });
  assert.equal(reads, 0, 'opening a game should leave the ledger in Wasm');
  const snapshot = worker(checked['sound-worker.mjs']).message({});
  assert.deepEqual(snapshot.keys, ['1:2:3:4:5']);
  assert.equal(snapshot.paused, 3);

  const env = {
    AudioWorkletNode: class {
      port = { postMessage: ({ count }) => {
        const values = Array.from({ length: 34 }, (_, i) => String(i));
        if (count) this.port.onmessage({ data: { count, values: { values } } });
      } };
      connect() {}
    },
    MessageChannel: class {
      port1 = {};
      port2 = {};
    },
  };
  for (const [source, check] of [[sources['./sound.mjs'], false], [checked['sound.mjs'], true]]) {
    const mixer = compile(source, env, 'mixer');
    const { node } = await mixer({ audioWorklet: { addModule() {} } }, null, [], 60, true, async () => 'bad batch');
    let refusal;
    node.onrefused = text => { refusal = text; };
    node.port.onmessage({ data: { refused: Uint8Array.of(1), length: 1 } });
    await Promise.resolve();
    assert.equal(refusal, 'bad batch');
    if (check) assert.equal((await node.counts()).digest, 14n);
    else assert.equal(node.counts, undefined);
  }
});
