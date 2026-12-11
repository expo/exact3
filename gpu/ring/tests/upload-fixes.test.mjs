import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { encodeFrame } from './frame-codec.mjs';
import { fixture, handle, live, implementation } from './upload-fixture.mjs';

async function capacity(held, api) {
  const s = await fixture(api);
  try {
    s.device.hold(held);
    const destination = await s.create(262146);
    assert.equal(destination.size, 262146, 'destination size stays exact');
    s.device.hold(false); await s.settle();
    assert.equal(s.access.uploadBytes, 3 * 262148, 'rounded staging is accounted');
    s.submit(live(262144)); await s.settle();
    assert.equal(s.counts().copies, 1, 'unaligned destination stages an aligned write');
    assert(destination.bytes.subarray(0, 262144).every(byte => byte === 17));
  } finally { s.device.free(); await s.deliver(); }
}
for (const held of [false, true]) test(`valid destination survives staging alignment, held=${held}`, () => capacity(held));

test('a second staging allocation failure preserves the destination and writes direct', async () => {
  const s = await fixture();
  try {
    s.raw.throwStaging = 2;
    const destination = await s.create();
    assert(!destination.dead, 'valid destination survives staging refusal');
    assert(s.buffers.filter(b => b.usage === 6).every(b => b.dead), 'partial pool destroyed');
    assert.equal(s.access.uploadBytes, 0);
    s.submit(live()); await s.settle();
    assert(destination.bytes.every(byte => byte === 17));
    assert.equal(s.counts().writes, 1);
  } finally { s.device.free(); await s.deliver(); }
});

async function abandonment(fault, api) {
  const s = await fixture(api);
  try {
    const destination = await s.create(), before = s.counts().allocations;
    s.access.objects.set('TextureView', new Map([[1, { generation: 1, value: {} }]]));
    const canvas = { width: 16, height: 16, getContext() { return context; } };
    const context = { configure() {}, getCurrentTexture() { if (fault === 'texture') throw Error('surface unavailable'); return {}; } };
    await s.device.attach(0, canvas);
    s.access.objects.set('Texture', new Map([[1, { generation: 1, value: {}, desc: { size: { width: 16, height: 16 }, format: { name: 'Rgba8Unorm' }, usage: 1 } }]]));
    const tail = fault === 'draw' ? [
      { name: 'BeginRenderPass', desc: { colors: [{ view: handle, resolve: null, load: { name: 'Load' }, store: { name: 'Store' } }], depth: null, reads: [], pass: 1 } },
      { name: 'Draw', vertices: { start: 1, end: 0 }, instances: { start: 0, end: 1 } }, { name: 'EndRenderPass' },
    ] : fault === 'copy' ? [] : [{ name: 'Present', target: { name: 'Surface', surface: 0, texture: handle } }];
    for (let i = 0; i < 3; i++) {
      s.raw.throwCopy = fault === 'copy';
      if (fault === 'size') {
        const copy = s.raw.createCommandEncoder.bind(s.raw);
        s.raw.createCommandEncoder = () => { const encoder = copy(); canvas.width = 17; return encoder; };
      }
      s.submit(live(320000, 29, tail)); await s.microtasks();
      assert(s.replies().some(r => r.body.name === 'Fault'), 'frame fault reached execution');
      canvas.width = 16;
      await s.deliver();
    }
    s.raw.throwCopy = false;
    const copies = s.counts().copies;
    s.submit(live()); await s.settle();
    assert.equal(s.counts().copies - copies, 1, 'repaired frame stages after three faults');
    assert.equal(s.counts().allocations, before, 'repair creates no buffer');
    assert(destination.bytes.every(byte => byte === 17));
  } finally { s.device.free(); await s.deliver(); }
}
for (const fault of ['copy', 'draw', 'texture', 'size']) test(`abandoned ${fault} returns its upload slot`, () => abandonment(fault));

async function schedule(transition, reject, api) {
  const s = await fixture(api);
  try {
    const destination = await s.create();
    s.raw.loseBeforeSubmit = transition === 'before-submit';
    s.submit(live());
    if (!reject) for (const map of s.maps.splice(0)) map.resolve();
    if (transition === 'loss') s.raw.lose();
    if (transition === 'release') s.device.free();
    if (transition === 'retire') {
      s.device.submit_bytes(2n, encodeFrame({ commands: [{ name: 'Destroy', kind: { name: 'Buffer' }, handle }], bytes: new Uint8Array() }));
    }
    if (transition === 'hold' || transition === 'resume') s.device.hold(true);
    if (transition === 'resume') s.device.hold(false);
    await s.microtasks();
    if (transition === 'before-submit') s.replies();
    await s.deliver(reject);
    assert.equal(s.access.uploadFailures, !reject ? 0 : transition === 'resume' ? 3 : ['live', 'hold'].includes(transition) ? 1 : 0, 'only a live map rejection is counted');
    assert.equal(s.counts().staleReads, 0, 'no late mapping reads a destroyed slot');
    if (transition !== 'release') {
      const replies = s.replies();
      assert(!replies.some(r => r.body.name === 'Fault'), 'mapping completion never faults the page');
      if (transition === 'loss') assert(replies.some(r => r.body.name === 'DeviceLost'));
    }
    if (['loss', 'before-submit', 'release', 'retire', 'hold'].includes(transition))
      assert(s.buffers.filter(b => b.usage === 6).every(b => b.mapState !== 'mapped'), 'transition leaves no stale mapping');
    if (transition === 'retire') {
      // Retired handle indices cannot be reused in the same generation; a fresh index takes its own upload.
      const fresh = { index: 2, generation: 1 };
      const replacement = await s.create(320000, fresh);
      s.submit(live(320000, 17, [], 0n, fresh)); await s.settle();
      assert.notEqual(replacement, destination);
      assert(replacement.bytes.every(byte => byte === 17), 'replacement receives its own upload');
    }
    if (transition === 'release') assert.equal(s.access.replies.length, 1, 'released session receives no late reply');
    if (transition === 'live' && reject) {
      assert.equal(s.access.uploadFailures, 1, 'live mapping rejection is counted');
      s.device.hold(false);
      assert(!s.maps.some(map => map.buffer === s.buffers[1]), 'failed mapping is not retried');
      for (let i = 0; i < 4; i++) s.submit(live());
      assert(s.counts().writes > 0, 'unavailable mappings use direct writes');
    }
    if (transition === 'hold') {
      s.device.hold(false); await s.settle(); s.submit(live()); await s.settle();
      assert(destination.bytes.every(byte => byte === 17));
    }
  } finally { s.device.free(); await s.deliver(); }
}
for (const transition of ['live', 'before-submit', 'loss', 'release', 'retire', 'hold', 'resume'])
  for (const reject of [false, true]) test(`pending mapping after ${transition}, reject=${reject}`, () => schedule(transition, reject));

async function large(api) {
  const s = await fixture(api);
  try {
    const destination = await s.create(10 * 1024 * 1024);
    for (let i = 0; i < 6; i++) { s.submit(live(1048576, 17, [], 4194304n)); await s.settle(); }
    assert.equal(s.counts().writes, 1, 'first middle write waits for staging confirmation');
    assert.equal(s.counts().copies, 5, 'confirmed middle writes in large destination stage');
    assert.equal(s.counts().allocations, 4, 'large destination uses only three staging buffers');
    assert.equal(s.access.uploadBytes, 3 * 1048576, 'pool counts write capacity');
    assert(destination.bytes.every((byte, at) => byte === (at >= 4194304 && at < 5242880 ? 17 : 0)), 'only the middle range changes');
  } finally { s.device.free(); await s.deliver(); }
}
test('a one MiB middle write stages in a ten MiB destination', () => large());

async function usedSlot(api) {
  const s = await fixture(api);
  try {
    await s.create();
    const create = s.raw.createCommandEncoder.bind(s.raw);
    s.raw.createCommandEncoder = () => {
      const encoder = create(), copy = encoder.copyBufferToBuffer.bind(encoder);
      encoder.copyBufferToBuffer = (...args) => {
        s.device.hold(true); s.device.hold(false);
        assert.equal(args[0].mapState, 'unmapped', 'an encoded slot cannot remap before submission');
        copy(...args);
      };
      return encoder;
    };
    s.submit(live()); await s.settle();
  } finally { s.device.free(); await s.deliver(); }
}
test('hold and resume cannot remap an encoded upload', () => usedSlot());

async function bookkeeping(api) {
  const s = await fixture(api), records = [], start = s.access.start;
  try {
    await s.create();
    s.access.start = work => { records.push(work); return start(work); };
    s.raw.delayScopes = true;
    for (let i = 0; i < 3; i++) s.submit(live(320000, 17 + i), BigInt(101 + i));
    assert.equal(new Set(records).size, 3, 'outstanding readers keep distinct records');
    s.scopes.shift()({ message: 'scope marker' });
    for (const finish of s.scopes.splice(0)) finish(null);
    await s.microtasks();
    const faults = s.replies().filter(r => r.body.name === 'Fault');
    assert.equal(faults.length, 1);
    assert.equal(faults[0].submission, 101n, 'late scope keeps its submission');
    assert.match(faults[0].body.reason, /applied 320000 write bytes and 1 command buffers/);
    s.raw.delayScopes = false;
    s.submit(live(), 104n); await s.settle();
    assert(records.slice(0, 3).includes(records[3]), 'finished bookkeeping is reused');
  } finally { s.device.free(); await s.deliver(); }
}
test('submission bookkeeping waits for asynchronous scope readers', () => bookkeeping());
test('premature submission reuse is refused by its asynchronous readers', async () => {
  const api = await implementation('early-recycle', 'if(work)work.readers++;', 'if(work){work.readers=0;this.#recycle(work);}');
  await assert.rejects(bookkeeping(api), /outstanding readers keep distinct records/);
});

test('alignment, abandonment, callback guards and large destinations refuse their mutations', async () => {
  const release = 'for(const slot of uploads){slot.used=false;this.#mapUpload(slot);}uploads.length=0;';
  const abandon = `s.pass=null;encoder=undefined;${release}`;
  const seeds = [
    ['alignment', 'size=Math.ceil(size/4)*4;', '', api => capacity(false, api), /rounded staging/],
    ['abandon-slots', abandon, 's.pass=null;encoder=undefined;', api => abandonment('draw', api), /repaired frame stages/],
    ['unlisted-slot', 'slot.used=true;uploads.push(slot);commandEncoder().copyBufferToBuffer(slot.buffer,0,target,offset,bytes.length);', 'slot.used=true;commandEncoder().copyBufferToBuffer(slot.buffer,0,target,offset,bytes.length);uploads.push(slot);', api => abandonment('copy', api), /repaired frame stages/],
    ['ready-dead', 'slot.ready=()=>{\n          slot.pending=false;\n          if(slot.dead)return;', 'slot.ready=()=>{\n          slot.pending=false;', api => schedule('release', false, api), /no late mapping/],
    ['failed-dead', 'slot.failed=()=>{\n          slot.pending=false;\n          if(slot.dead)return;', 'slot.failed=()=>{\n          slot.pending=false;', api => schedule('retire', true, api), /only a live map rejection/],
    ['ready-held', 'if(this.#held)buffer.unmap();', 'if(false)buffer.unmap();', api => schedule('hold', false, api), /no stale mapping/],
    ['map-failed', 'slot.unavailable||', '', api => schedule('live', true, api), /failed mapping is not retried/],
    ['map-pending', 'slot.pending||', '', api => schedule('resume', false, api), /only a live map rejection/],
    ['map-used', 'slot.used||', '', api => usedSlot(api), /cannot remap before submission/],
    ['large-write', 'if(!slots&&target.size>=8388608&&bytes.length>=262144&&bytes.length<8388608)', 'if(false)', api => large(api), /middle write/],
  ];
  for (const [name, from, to, check, reason] of seeds) {
    await assert.rejects(check(await implementation(name, from, to)), reason);
    console.log(JSON.stringify({ seed: name, status: 'REFUSED' }));
  }
});

test('optional staging validation cannot refuse a valid destination', async () => {
  const s = await fixture();
  try {
    s.raw.invalidStaging = 2;
    const destination = await s.create();
    assert(!destination.dead);
    assert.equal(s.access.uploadBytes, 0);
    s.submit(live()); await s.settle();
    assert(destination.bytes.every(byte => byte === 17));
    assert.equal(s.counts().writes, 1);
  } finally { s.device.free(); await s.deliver(); }
});
