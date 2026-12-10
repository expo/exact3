import assert from 'node:assert/strict';
import { test } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { pack, page } from '../store.mjs';

// A page's settings are what its host can use: a key table maps codes to action names, a
// volume names its bus. A setter refuses anything else before it writes; a load sets it
// aside with E0743 and starts from the defaults.

const config = { save: 'save', settings: 'settings' };
const encoded = value => new TextEncoder().encode(JSON.stringify(value));
const defaults = { keys: { KeyA: 'left' }, volumes: {} };

async function host(make = page, blobs = new Map()) {
  const writes = [], dropped = [];
  const storage = {
    status: {}, close() {},
    get: async name => blobs.get(name),
    put: async (name, bytes) => { writes.push(name); blobs.set(name, Uint8Array.from(bytes)); },
    drop: async name => { dropped.push(name); blobs.delete(name); },
  };
  const launch = async () => {
    const keeper = await make({ KeyA: 'left' }, config, storage);
    const controls = keeper.controls({
      request: async () => Uint8Array.of(4), release() {}, held: new Set(), contacts: new Map(), stop() {},
    });
    return { keeper, ...controls };
  };
  return { launch, writes, dropped, blobs };
}

const badBindings = [
  ['a missing action', { KeyD: undefined }],
  ['a null action', { KeyD: null }],
  ['a number for an action', { KeyD: 5 }],
  ['a list for an action', { KeyD: ['right'] }],
  ['a missing table', undefined],
  ['true', true],
  ['a number', 5],
  ['text', 'KeyD'],
  ['a list', ['right']],
  ['a map', new Map([['KeyD', 'right']])],
];

async function rebindRefused(make = page) {
  for (const [what, value] of badBindings) {
    const h = await host(make), c = await h.launch();
    await assert.rejects(c.rebind(value), /invalid bindings; fix:/, `a rebinding to ${what} is refused`);
    assert.deepEqual(h.writes, [], `a rebinding to ${what} writes nothing`);
    assert.deepEqual(c.settings(), defaults, `a rebinding to ${what} keeps the bindings`);
    assert.deepEqual((await h.launch()).settings(), defaults, `a rebinding to ${what} reopens as before`);
    await c.rebind({ KeyD: 'right' });
    assert.deepEqual((await h.launch()).settings().keys, { KeyD: 'right' }, 'the queue remains usable');
  }
}

test('a rebinding that does not map each code to an action name is refused and keeps the bindings',
  () => rebindRefused());

test('an empty table is a rebinding the caller states, and reopens as one', async () => {
  const h = await host(), c = await h.launch();
  await c.rebind({});
  assert.deepEqual((await h.launch()).settings(), { keys: {}, volumes: {} });
});

async function volumeRefused(make = page) {
  for (const name of [undefined, null, 5, ['master'], {}]) {
    const h = await host(make), c = await h.launch();
    await assert.rejects(c.volume(name, 425), /invalid volume; fix:/, `a volume named ${String(name)} is refused`);
    assert.deepEqual(h.writes, [], `a volume named ${String(name)} writes nothing`);
    assert.deepEqual((await h.launch()).settings(), defaults);
  }
}

test('a volume whose bus is not a name is refused and writes nothing', () => volumeRefused());

const badSettings = [
  ['keys that are true', { keys: true, volumes: {} }],
  ['keys that are text', { keys: 'ab', volumes: {} }],
  ['keys that are a list', { keys: ['right'], volumes: {} }],
  ['a number for an action', { keys: { KeyD: 5 }, volumes: {} }],
  ['a null action', { keys: { KeyD: null }, volumes: {} }],
  ['volumes that are true', { keys: {}, volumes: true }],
  ['a level that is text', { keys: {}, volumes: { master: 'bad' } }],
  ['settings that are a list', [{ keys: {}, volumes: {} }]],
];

async function loadRefused(make = page) {
  for (const [what, value] of badSettings) {
    const standalone = await host(make, new Map([['settings', encoded(value)]]));
    let read = await standalone.launch();
    assert.equal(read.keeper.error?.code, 'E0743', `stored settings with ${what} are refused`);
    assert.deepEqual(read.settings(), defaults, `stored settings with ${what} leave the defaults`);
    assert.deepEqual(standalone.dropped, ['settings']);

    const resume = { actions: [], contacts: [], settings: value };
    const embedded = await host(make, new Map([['save', pack(Uint8Array.of(9), resume)]]));
    read = await embedded.launch();
    assert.equal(read.keeper.error?.code, 'E0743', `a save's settings with ${what} are refused`);
    assert.deepEqual(read.settings(), defaults, `a save's settings with ${what} leave the defaults`);
    assert.equal(read.keeper.stored, null, `a save whose settings hold ${what} is set aside`);
    assert.deepEqual(embedded.dropped, ['save']);
  }
}

test('stored settings a host cannot use are set aside with E0743, standalone or in a save',
  () => loadRefused());

test('a save written by the page reopens with its world and settings', async () => {
  const h = await host(), c = await h.launch();
  await c.rebind({ KeyD: 'right' }); await c.volume('master', 725); await c.keep();
  const read = await h.launch();
  assert.equal(read.keeper.error, null);
  assert.deepEqual([...read.keeper.stored.save], [4]);
  assert.deepEqual(read.settings(), { keys: { KeyD: 'right' }, volumes: { master: 725 } });
});

async function rebindSnapshot(make = page) {
  const h = await host(make), c = await h.launch();
  const submitted = { KeyB: 'jump' };
  const rebound = c.rebind(submitted);
  submitted.KeyB = 'duck';
  await rebound;
  assert.deepEqual(c.settings().keys, { KeyB: 'jump' }, 'active settings keep the submitted bindings');
  assert.deepEqual((await h.launch()).settings().keys, { KeyB: 'jump' }, 'persisted settings keep the submitted bindings');

  // Queued behind an earlier update: volume runs first, rebind keeps its snapshot and merges that volume.
  const second = { KeyC: 'dash' };
  const volDone = c.volume('music', 600);
  const rebindDone = c.rebind(second);
  second.KeyC = 'crawl';
  await Promise.all([volDone, rebindDone]);
  assert.deepEqual(c.settings(), { keys: { KeyC: 'dash' }, volumes: { music: 600 } });
  assert.deepEqual((await h.launch()).settings(), { keys: { KeyC: 'dash' }, volumes: { music: 600 } });
}

test('mutating the caller key map after rebind keeps the submitted bindings active and durable',
  () => rebindSnapshot());

test('seeded rebinding that copies its key map inside the queue callback is refused', async () => {
  const make = await mutated(
    'rebind: (value, nextKeys = plain(value) ? { ...value } : null) => enqueue(async () => {\n          const next = { ...settings(), keys: nextKeys };',
    'rebind: value => enqueue(async () => {\n          const next = { ...settings(), keys: plain(value) ? { ...value } : null };',
  );
  await assert.rejects(rebindSnapshot(make), /submitted bindings/);
});

async function mutated(before, after) {
  const source = await readFile(new URL('../store.mjs', import.meta.url), 'utf8');
  assert(source.includes(before), 'the seed changes the implementation');
  return new Function(source.replace(before, after).replace(/^export (default )?/gm, '') + '; return page;')();
}

test('seeded rebinding that reads an action as text is refused', async () => {
  const make = await mutated("typeof text === 'string' && ", '');
  await assert.rejects(rebindRefused(make), /a missing action is refused/);
  await assert.rejects(volumeRefused(make), /named undefined is refused/);
});

test('seeded setting that takes any object for a table is refused', async () => {
  const make = await mutated('const plain = value =>', 'const plain = value => true ||');
  await assert.rejects(loadRefused(make), /keys that are true are refused/);
});

test('seeded load that trusts a save\'s settings is refused', async () => {
  const make = await mutated('|| settingsValid(resume.settings)', '|| true');
  await assert.rejects(loadRefused(make), /a save's settings with keys that are true are refused/);
});
