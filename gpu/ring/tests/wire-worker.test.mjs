import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { serve } from '../../web/shared/worker.mjs';
import { decodeReplies } from '../../web/shared/replies.mjs';
import { readFile } from 'node:fs/promises';
import { RingDevice, encodeReplies } from '../ring.mjs';
import { encodeFrame } from './frame-codec.mjs';

const turns = async () => { for (let i = 0; i < 32; i++) await Promise.resolve(); };
const empty = encodeFrame({ commands: [], bytes: new Uint8Array() });
async function worker(session, run = serve) {
  const messages = [], callbacks = new Map();
  let next = 0;
  const host = {
    postMessage: data => messages.push(data),
    requestAnimationFrame: f => { callbacks.set(++next, f); return next; },
    cancelAnimationFrame: id => callbacks.delete(id), close() {},
  };
  run(async () => session, host);
  host.onmessage({ data: { type: 'start' } });
  await turns();
  assert(messages.some(m => m.ready));
  return {
    messages, callbacks,
    frame(id) { host.onmessage({ data: { type: 'frame', id, frame: empty.buffer } }); },
    async poll() {
      for (const [id, callback] of [...callbacks]) { callbacks.delete(id); callback(); }
      await turns();
    },
    stop() { host.onmessage({ data: { type: 'stop' } }); },
  };
}

async function duplicate(run = serve) {
  const session = new RingDevice({ lost: new Promise(() => {}), adapterInfo: {},
    pushErrorScope() {}, popErrorScope: async () => null, destroy() {}, limits: {} });
  const w = await worker(session, run);
  try {
    w.frame(7n); w.frame(7n); await turns(); await w.poll();
    const terminals = w.messages.flatMap(m => m.terminals ?? []);
    assert.deepEqual(terminals.map(t => [t.id, t.terminal]), [[7n, 'committed']]);
    assert.equal(w.messages.filter(m => m.refused === 'frame' && m.id === 7n).length, 1);
  } finally { w.stop(); await turns(); session.free(); }
}
test('a duplicate is refused apart from the original terminal', () => duplicate());

async function identities(run = serve) {
  // An i64 identity export exercises the same JavaScript-to-wasm argument conversion.
  const binary = Uint8Array.from([0,97,115,109,1,0,0,0,1,6,1,96,1,126,1,126,3,2,1,0,7,6,1,2,105,100,0,0,10,6,1,4,0,32,0,11]);
  const { id: wasmId } = new WebAssembly.Instance(new WebAssembly.Module(binary)).exports;
  for (const id of [-1n, 1n << 64n, 7, "7", null, 0n, 7n, (1n << 64n) - 1n]) {
    const valid = typeof id === "bigint" && id >= 0n && id < 1n << 64n;
    let admitted = 0;
    let replies = [];
    const session = {
      free() {}, adapter: () => ({}), generation: () => 1, lost: () => new Promise(() => {}), pending: () => false,
      submit(submission) { admitted++; replies.push({ submission: BigInt.asUintN(64, wasmId(submission)), generation: 1, body: { name: 'Committed' } }); },
      poll() { const out = encodeReplies(replies); replies = []; return out; },
    };
    const w = await worker(session, run);
    try {
      w.frame(id); await turns();
      for (let i = 0; i < 8; i++) await w.poll();
      assert.deepEqual(w.messages.flatMap(m => m.terminals ?? []).map(t => [t.id, t.terminal]), [[id, valid ? 'committed' : 'refused']]);
      assert.equal(admitted, valid ? 1 : 0, 'identity is checked before wasm');
      assert.equal(w.callbacks.size, 0, 'invalid identity schedules no callback');
    } finally { w.stop(); await turns(); }
  }
}
test('invalid identities are refused before wasm conversion', () => identities());

const source = await readFile('gpu/web/shared/worker.mjs', 'utf8');
const seeded = (from, to) => {
  assert(source.includes(from));
  return new Function('decodeReplies', source.replace(/^import .*;$/gm, '').replace('export ', '').replace(from, to) + '\nreturn serve;')(decodeReplies);
};
test('a duplicate terminal seed is refused by the same acceptance', async () => {
  await assert.rejects(duplicate(seeded("post({ refused: 'frame', id: data.id, state, reason: 'duplicate submission id; fix: use a fresh id' });", "post({ terminals: [terminal(data.id, 'refused', 'duplicate submission id; fix: use a fresh id')] });")), /deep-equal/);
});
test('missing identity admission is refused before wasm conversion', async () => {
  await assert.rejects(identities(seeded("if (typeof data.id !== 'bigint' || data.id < 0n || data.id > 0xffffffffffffffffn)", 'if (false)')), /deep-equal/);
});
