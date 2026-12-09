import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { pageSeams } from '../pages.mjs';

async function cancellation(already, seed = '') {
  const sources = { './host.mjs': await readFile('game/web/host.mjs', 'utf8'), './worker.mjs': await readFile('game/web/worker.mjs', 'utf8') };
  pageSeams(sources, { keys: {}, startText: '{}', embed: {}, store: { save: 'save', settings: 'settings', persist: false } });
  let source = sources['./host.mjs'].replace(/^import .*;$/gm, '').replace('export async function', 'async function').replaceAll('import.meta.url', "'http://fixture/host.mjs'").replace("import('./store.mjs')", 'loadStore()').replace('heard: null', 'heard: boundarySound');
  if (seed === 'late') source = source.replace("options.signal?.addEventListener('abort', cancelled, { once: true });", '');
  if (seed === 'already') source = source.replace("if (options.signal?.aborted) { cancelled(); throw Error('mount cancelled'); }", '');
  if (seed === 'sound') source = source.replace('SOUND && gate.heard?.close();', '');
  if (seed === 'store') source = source.replace('keeper.close(); throw Error', 'throw Error');
  let release, storeReads = 0, soundClosed = 0, storeClosed = 0;
  const loaded = new Promise(resolve => release = resolve), sent = [], controller = new AbortController();
  const keeper = { keys: {}, stored: {}, close: () => { storeClosed++; return new Promise(() => {}); } };
  const sound = { close: () => { soundClosed++; return new Promise(() => {}); } };
  class Worker {
    postMessage(message) { sent.push(message); if (message.type === 'stop') queueMicrotask(() => this.onmessage({ data: { type: 'reply', id: message.id } })); }
    terminate() {}
  }
  const open = new Function('Worker', 'document', 'window', 'navigator', 'loadStore', 'boundarySound', `const EMBED = true, BRIDGE = true, SOUND = true, MARKS = false, ASSETS = false, GAMEPAD = false; const record = (type, fields) => ({ type, ...fields }); ${source}; return open;`)(Worker, { querySelector: () => null }, new EventTarget(), { userActivation: { hasBeenActive: true } }, () => { storeReads++; return loaded; }, sound);
  if (already) controller.abort();
  const opening = open({}, { signal: controller.signal });
  const refused = assert.rejects(opening, /mount cancelled/);
  if (!already) controller.abort();
  release({ default: () => keeper }); await refused;
  assert.equal(soundClosed, 1, 'sound cleanup starts without awaiting it');
  assert.equal(storeClosed, already ? 0 : 1, 'a store acquired during cancellation is closed');
  assert.equal(storeReads, already ? 0 : 1, 'an already aborted start takes no store');
  assert.equal(sent.filter(m => m.type === 'start').length, 0);
}
for (const already of [false, true]) test(`startup cancellation installed before setup, already=${already}`, () => cancellation(already));
for (const seed of ['late', 'already', 'sound', 'store']) test(`seeded ${seed} cancellation is refused`, () => assert.rejects(cancellation(seed === 'already', seed), /cleanup|store/));
