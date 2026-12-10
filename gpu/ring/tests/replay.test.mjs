import { test, expect } from 'bun:test';
import assert from 'node:assert/strict';
import { readFile, mkdir, writeFile } from 'node:fs/promises';
import { testSource } from './access.mjs';
import { countAllocations } from './allocations.mjs';
import { encodeFrame } from './frame-codec.mjs';
import { hash } from '../ring.mjs';
import { decodeReplies } from '../../web/shared/replies.mjs';

const built = new URL('../../target/replay-tests/', import.meta.url);
await mkdir(built, { recursive: true });
const source = (await readFile(new URL('../ring.mjs', import.meta.url), 'utf8')).replaceAll("from './", "from '../../ring/");
const encoder = 'const wasm=(imports?new WebAssembly.Instance(module,imports):new WebAssembly.Instance(module)).exports;';
const view = 'const bytes=new Uint8Array(memory.buffer,output(pointer),output_len(pointer));';
assert(source.includes(encoder) && source.includes(view), 'the boundary double replaces the encoder exports and can rebuild its byte view');
const doubled = source.replace(encoder, 'const wasm=encoders.get(module);').replace(view, `${view}if(wasm.seedView)void new Uint8Array(bytes);`);
await writeFile(new URL('ring.mjs', built), 'export const encoders=new WeakMap();\n' + testSource(countAllocations(doubled)));
const { RingDevice, testAccess, bindEncoder, encoders } = await import(new URL('ring.mjs', built).href);
const handle = { index: 1, generation: 1 };
function fixture(draws, payload, passCommands = [], lengths = [4]) {
  const arena = new Uint8Array(lengths.reduce((a, b) => a + b));
  arena[0] = payload;
  let offset = 0;
  const commands = [
    ...lengths.map(length => {
      const bytes = { offset, length };
      offset += length;
      return { name: 'WriteBuffer', buffer: handle, offset: BigInt(bytes.offset), bytes };
    }),
    { name: 'BeginRenderPass', desc: { colors: [{ view: handle, resolve: null, load: { name: 'Load' }, store: { name: 'Store' } }], depth: null, reads: [], pass: 2 } },
    ...passCommands,
    ...Array.from({ length: draws }, () => ({ name: 'Draw', vertices: { start: 0, end: 3 }, instances: { start: 0, end: 1 } })),
    { name: 'EndRenderPass' },
  ];
  const bytes = encodeFrame({ commands, bytes: arena }), view = new DataView(bytes.buffer);
  view.setUint32(4, view.getUint32(4, true) + 0x80000000, true);
  view.setBigUint64(bytes.length - 8, hash(bytes.subarray(0, bytes.length - 8 - arena.length)), true);
  return bytes;
}
function setup() {
  let visits = 0, draws = 0; const uploads = [];
  const raw = { lost: new Promise(() => {}), limits: {}, destroy() {}, pushErrorScope() {}, popErrorScope: async () => null,
    queue: { writeBuffer(_buffer, _offset, bytes) { uploads.push([...bytes]); }, submit() {} },
    createCommandEncoder() { return { beginRenderPass() { return { draw() { draws++; }, end() {} }; }, finish() { return {}; } }; },
  };
  const d = new RingDevice(raw), access = testAccess(d);
  for (const kind of ['Buffer', 'TextureView']) access.objects.set(kind, new Map([[1, { generation: 1, value: {} }]]));
  const visit = access.visit; access.visit = (r, s) => { visits++; return visit(r, s); };
  const submit = async (id, bytes) => {
    const token = Object.freeze({}); access.encoded.set(token, { bytes, arenaLength: 4, staging: false });
    d.submit_encoded(id, token); await Promise.resolve(); await Promise.resolve();
    return decodeReplies(d.poll());
  };
  return { d, access, submit, uploads, visits: () => visits, draws: () => draws };
}
function accepted(replies, id, visits, draws, n, payload) {
  assert(replies.some(r => r.submission === id && r.body.name === 'Committed'));
  assert(replies.every(r => r.submission === id), 'every reply carries this submission identity');
  assert(!replies.some(r => ['Refused', 'Fault'].includes(r.body.name)));
  assert.equal(visits, 0, 'an unchanged command stream is not decoded again');
  assert.equal(draws, n, 'every draw still executes');
  assert.deepEqual(payload, [9, 0, 0, 0], 'the current arena reaches the upload');
}
test('retained decoding is zero at eight and sixty-four draws while payloads change', async () => {
  for (const n of [8, 64]) {
    const s = setup(); await s.submit(1n, fixture(n, 1));
    const visits = s.visits(), draws = s.draws();
    const replies = await s.submit(2n, fixture(n, 9));
    accepted(replies, 2n, s.visits() - visits, s.draws() - draws, n, s.uploads.at(-1));
    await s.submit(3n, fixture(n + 1, 9));
    expect(s.visits()).toBeGreaterThan(visits); s.d.free();
  }
});
test('two alternating layouts retain their own draws and current payloads', async () => {
  for (const n of [8, 64]) {
    const s = setup(); await s.submit(1n, fixture(n, 1)); await s.submit(2n, fixture(n + 1, 2));
    for (const draws of [n, n + 1, n]) {
      const visited = s.visits(), before = s.draws(), replies = await s.submit(3n, fixture(draws, 9));
      accepted(replies, 3n, s.visits() - visited, s.draws() - before, draws, s.uploads.at(-1));
    }
    s.d.free();
  }
});
test('decoding retained commands again is refused by the same work bound', async () => {
  for (const n of [8, 64]) {
    const s = setup(); await s.submit(1n, fixture(n, 1)); s.access.plan = null;
    const visits = s.visits(), draws = s.draws(), replies = await s.submit(2n, fixture(n, 9));
    expect(() => accepted(replies, 2n, s.visits() - visits, s.draws() - draws, n, s.uploads.at(-1))).toThrow('not decoded again');
    s.d.free();
  }
});
test('an intervening external frame invalidates retained handle references', async () => {
  const s = setup(); await s.submit(1n, fixture(8, 1));
  s.d.submit_bytes(2n, encodeFrame({ commands: [{ name: 'Destroy', kind: { name: 'Buffer' }, handle }], bytes: new Uint8Array() }));
  await Promise.resolve(); s.d.poll(); const writes = s.uploads.length;
  const replies = await s.submit(3n, fixture(8, 9));
  expect(replies.some(r => ['Fault', 'Refused'].includes(r.body.name))).toBe(true);
  expect(s.uploads.length).toBe(writes); s.d.free();
});
test('retaining an old payload or reply identity is refused by the replay acceptance', async () => {
  for (const stale of ['payload', 'identity']) {
    const s = setup(); await s.submit(1n, fixture(8, 1));
    const run = s.access.plan.run;
    s.access.plan.run = (bytes, id, work) => run(stale === 'payload' ? Uint8Array.of(1, 0, 0, 0) : bytes, stale === 'identity' ? 1n : id, work);
    const visited = s.visits(), draws = s.draws(), replies = await s.submit(2n, fixture(8, 9));
    expect(() => accepted(replies, 2n, s.visits() - visited, s.draws() - draws, 8, s.uploads.at(-1))).toThrow(stale === 'payload' ? 'current arena' : 'submission identity');
    s.d.free();
  }
});

test('kept layouts read no fields again at eightfold draw counts', async () => {
  const { FrameReader } = await import(new URL('ring.mjs', built).href);
  const take = FrameReader.prototype.take;
  let reads = 0;
  FrameReader.prototype.take = function(n) { reads++; return take.call(this, n); };
  try {
    for (const n of [8, 64]) {
      const s = setup(); await s.submit(1n, fixture(n, 1)); reads = 0;
      await s.submit(2n, fixture(n, 9));
      assert.equal(reads, 0, 'kept layouts read no fields');
      s.access.plan = null; reads = 0;
      await s.submit(3n, fixture(n, 9));
      expect(() => assert.equal(reads, 0, 'kept layouts read no fields')).toThrow('kept layouts read no fields');
      s.d.free();
    }
  } finally { FrameReader.prototype.take = take; }
});

async function cameraPass(n, seed) {
  let deviceCalls = 0;
  const submittedDraws = n + Number(seed === 'draws');
  const writes = [], pictures = [];
  const raw = {
    lost: new Promise(() => {}), limits: {}, destroy() {},
    pushErrorScope() { deviceCalls++; }, popErrorScope() { deviceCalls++; return Promise.resolve(null); },
    queue: { writeBuffer(_target, _offset, bytes) { deviceCalls++; writes.push([...bytes]); }, submit() { deviceCalls++; } },
    createCommandEncoder() {
      deviceCalls++;
      return {
        beginRenderPass() {
          deviceCalls++;
          return {
            draw(...args) { deviceCalls++; pictures.push(args); },
            end() { deviceCalls++; },
          };
        },
        finish() { deviceCalls++; return {}; },
      };
    },
  };
  const module = new WebAssembly.Module(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));
  const memory = new WebAssembly.Memory({ initial: 1 }), lengths = seed === 'upload' ? [40, 336, 4] : [40, 336];
  let at = 0, length = 0;
  const wasm = { memory, seedView: seed === 'view', session_new: () => 1, frame: () => 0,
    output: () => at, output_len: () => length, output_arena_len: () => lengths.reduce((a, b) => a + b), output_staged: () => 0 };
  encoders.set(module, wasm);
  const { device: d, draw } = bindEncoder(raw, module), access = testAccess(d);
  const desc = { format: { name: 'Rgba8Unorm' }, samples: { tag: 1 } };
  for (const kind of ['Buffer', 'TextureView']) access.objects.set(kind, new Map([[1, { generation: 1, value: {}, desc }]]));
  let decoded = 0, allocated = 0;
  const visit = access.visit;
  access.visit = (r, s) => { decoded++; return visit(r, s); };
  try {
    for (let i = 0; i < 7; i++) {
      const bytes = fixture(submittedDraws, i, [], lengths);
      if (i === 3) memory.grow(1);
      if (i === 4) at = 8192;
      length = bytes.length;
      new Uint8Array(memory.buffer, at, length).set(bytes);
      deviceCalls = decoded = allocated = 0;
      pictures.length = writes.length = 0;
      globalThis.ringAllocation = () => { allocated++; };
      try { draw(BigInt(i), 0, 1); } finally { globalThis.ringAllocation = null; }
      await Promise.resolve(); await Promise.resolve();
      const replies = decodeReplies(d.poll());
      assert(replies.every(r => r.submission === BigInt(i)));
      assert(replies.some(r => r.body.name === 'Committed'));
      assert.deepEqual(pictures, Array.from({ length: submittedDraws }, () => [3, 1, 0, 0]));
      assert.equal(writes[0][0], i, 'the current payload survives a move and memory growth');
    }
    assert.equal(decoded, 0, 'retained frame decodes no commands');
    assert.equal(writes.reduce((n, bytes) => n + bytes.length, 0), 376, 'camera upload bytes');
    assert(deviceCalls <= n + 9, `camera device calls: ${deviceCalls}, bound ${n + 9}`);
    assert(allocated <= 10, `submission allocations: ${allocated}, bound 10`);
  } finally { d.free(); }
}
test('a camera pass submits each draw and both uploads across eightfold draw counts', async () => {
  for (const n of [8, 64]) await cameraPass(n);
});
test('a redundant draw exceeds the camera device call bound', async () => {
  for (const n of [8, 64]) await assert.rejects(cameraPass(n, 'draws'), /camera device calls/);
});

test('a redundant upload and an extra byte view exceed their own bounds', async () => {
  for (const n of [8, 64]) {
    await assert.rejects(cameraPass(n, 'upload'), /camera upload bytes/);
    await assert.rejects(cameraPass(n, 'view'), /submission allocations/);
  }
});

async function scissorPass(hoist) {
  const events = [];
  const raw = {
    lost: new Promise(() => {}), limits: {}, destroy() {}, pushErrorScope() {}, popErrorScope: async () => null,
    queue: { writeBuffer() {}, submit() {} },
    createCommandEncoder() {
      return { beginRenderPass() { return {
        setScissorRect(...rect) { events.push(rect); }, draw() { events.push('draw'); }, end() {},
      }; }, finish() { return {}; } };
    },
  };
  const d = new RingDevice(raw), access = testAccess(d);
  try {
    for (const kind of ['Buffer', 'TextureView']) access.objects.set(kind, new Map([[1, { generation: 1, value: {} }]]));
    const scissor = x => ({ name: 'SetScissor', rect: { x, y: 2, width: 3, height: 4 } });
    const draw = { name: 'Draw', vertices: { start: 0, end: 3 }, instances: { start: 0, end: 1 } };
    const commands = hoist ? [scissor(1), scissor(5), draw] : [scissor(1), draw, scissor(5)];
    const submissions = [];
    for (let i = 0; i < 3; i++) {
      const token = {};
      access.encoded.set(token, { bytes: fixture(1, i, commands), arenaLength: 4, staging: false });
      events.length = 0;
      d.submit_encoded(BigInt(i), token);
      await Promise.resolve(); await Promise.resolve();
      assert(decodeReplies(d.poll()).some(reply => reply.submission === BigInt(i) && reply.body.name === 'Committed'));
      submissions.push([...events]);
      access.visit = () => assert.fail('the next submission must hit the retained plan');
    }
    return submissions;
  } finally { d.free(); }
}
test('each scissor precedes its draw on the first submission and retained hits', async () => {
  const ordered = events => assert.deepEqual(events, [[1, 2, 3, 4], 'draw', [5, 2, 3, 4], 'draw'], 'scissors interleave with draws');
  for (const events of await scissorPass(false)) ordered(events);
  for (const events of await scissorPass(true)) assert.throws(() => ordered(events), /scissors interleave with draws/);
});
