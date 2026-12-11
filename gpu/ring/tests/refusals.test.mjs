import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { frameSchema } from '../frame-schema.mjs';
import { encodeWire } from '../ring.mjs';
import { fixture, implementation } from './upload-fixture.mjs';

// The refusal corpus the shared validator, the reference and Metal answer
// (`gpu/wgpu/tests/fixtures/refusals.rs`): a release ring, with no
// validator, refuses each malformed frame by the same name before any GPU
// call, its first write included, and its reader and preflight pass the
// frames the others accept.
globalThis.GPUTextureUsage = { COPY_SRC: 1, COPY_DST: 2, TEXTURE_BINDING: 4, RENDER_ATTACHMENT: 16 };
const cases = (await readFile(new URL('./refusal-cases.hex', import.meta.url), 'utf8')).trim().split('\n').map(line => {
  const [refusal, name, hex] = line.split('\t');
  return { refusal, name, bytes: Uint8Array.from(hex.match(/../g), h => parseInt(h, 16)) };
});
const named = reason => String(reason).replace(/^Error: /, '').split(';')[0];

async function answers(api) {
  const s = await fixture(api);
  let calls = 0;
  for (const owner of [s.raw, s.raw.queue]) for (const key of Object.keys(owner)) {
    const f = owner[key];
    if (typeof f === 'function' && key !== 'pushErrorScope' && key !== 'popErrorScope') owner[key] = (...args) => { calls++; return f.apply(owner, args); };
  }
  const wrong = [];
  try {
    for (const [i, c] of cases.entries()) {
      if (c.refusal === 'accepted') {
        try { s.access.preflight(s.access.scan(c.bytes)); } catch (e) { wrong.push(`${c.name}: ${e}`); }
        continue;
      }
      const before = calls, id = BigInt(i + 1);
      s.device.submit_bytes(id, c.bytes);
      await s.microtasks();
      const reply = s.replies().find(r => r.submission === id);
      const reason = reply?.body.refusal?.reason;
      if (reply?.body.name !== 'Refused' || named(reason) !== c.refusal) wrong.push(`${c.name}: ${reply?.body.name} ${reason}`);
      if (calls !== before) wrong.push(`${c.name}: ${calls - before} GPU calls before the refusal`);
    }
  } finally { s.device.free(); }
  return wrong;
}

test('the ring refuses each malformed frame as the validator does', async () => {
  assert(cases.filter(c => c.refusal !== 'accepted').length >= 30, 'the corpus holds its refusals');
  assert.deepEqual(await answers(), []);
});
for (const [name, from, to] of [
  ['depth copies whole', "if(a.format.name==='Depth32Float'", "if(false&&a.format.name==='Depth32Float'"],
  ['constant reset a pass', 's.pass=true;s.constant=s.reads=false;', 's.pass=true;'],
]) test(`seed: ${name}`, async () => {
  const wrong = await answers(await implementation(`refusals-${name.replaceAll(' ', '-')}`, from, to));
  assert(wrong.length > 0, 'the seeded ring met every refusal');
});

// A reader built before tags 29 and 30 refuses a frame holding either as an
// unknown command, without naming it (LLP 1187 D2): a producer sends them only
// to a reader of this revision.
test('a reader without the blend constant and the copy refuses them as unknown', async () => {
  const reader = await readFile(new URL('../command-reader.mjs', import.meta.url), 'utf8');
  for (const tag of [29, 30]) assert.equal(reader.split(`commandReaders[${tag}]=`).length, 2, `one registration of tag ${tag}`);
  const built = new URL('../../target/upload-fixes/', import.meta.url);
  await mkdir(built, { recursive: true });
  await writeFile(new URL('old-command-reader.mjs', built), reader.replace(/commandReaders\[(29|30)\]=\w+;/g, ''));
  const api = await implementation('old-reader', "from './command-reader.mjs'", "from '../upload-fixes/old-command-reader.mjs'");
  const s = await fixture(api);
  try {
    const constant = cases.find(c => c.name === 'constant at its bounds'), copy = cases.find(c => c.name === 'copy of a region');
    for (const [i, c] of [constant, copy].entries()) {
      s.device.submit_bytes(BigInt(i + 1), c.bytes);
      await s.microtasks();
      const reply = s.replies().find(r => r.submission === BigInt(i + 1));
      assert.equal(reply.body.name, 'Refused');
      assert.equal(named(reply.body.refusal.reason), 'unknown wire tag', c.name);
    }
  } finally { s.device.free(); }
});

test('ring forwards CreateAnisotropicSampler maxAnisotropy and refuses invalid anisotropy before GPU calls', async () => {
  const s = await fixture();
  const seen = [];
  const orig = s.raw.createSampler?.bind(s.raw);
  s.raw.createSampler = desc => { seen.push(desc); return orig ? orig(desc) : {}; };
  const samplerFrame = (index, filter, mipmap, anisotropy) => encodeWire({
    commands: [{
      name: 'CreateAnisotropicSampler',
      handle: { index, generation: 1 },
      desc: {
        address: { name: 'Repeat' },
        mag: { name: filter },
        min: { name: filter },
        mipmap: { name: mipmap },
        compare: null,
      },
      anisotropy,
    }],
    bytes: new Uint8Array(),
  }, frameSchema, frameSchema.record);
  try {
    s.device.submit_bytes(1n, samplerFrame(0, 'Linear', 'Linear', 8));
    await s.microtasks();
    const ok = s.replies().find(r => r.submission === 1n);
    assert.equal(ok?.body.name, 'Committed');
    assert.equal(seen.length, 1);
    assert.equal(seen[0].maxAnisotropy, 8);

    const before = seen.length;
    for (const [sub, filter, mipmap, aniso, expectName] of [
      [2n, 'Linear', 'Linear', 0, 'sampler anisotropy'],
      [3n, 'Linear', 'Linear', 17, 'sampler anisotropy'],
      [4n, 'Nearest', 'Linear', 8, 'anisotropic filter'],
      [5n, 'Linear', 'Nearest', 8, 'anisotropic filter'],
    ]) {
      s.device.submit_bytes(sub, samplerFrame(Number(sub), filter, mipmap, aniso));
      await s.microtasks();
      const reply = s.replies().find(r => r.submission === sub);
      assert.equal(reply?.body.name, 'Refused', `sub ${sub}`);
      assert.equal(named(reply.body.refusal.reason), expectName, `sub ${sub}`);
    }
    assert.equal(seen.length, before, 'refused frames must make zero createSampler calls');
  } finally { s.device.free(); }
});

test('release RingDevice refuses reusing a retired handle index in the same generation', async () => {
  const s = await fixture();
  const make = (commands) => encodeWire({ commands, bytes: new Uint8Array() }, frameSchema, frameSchema.record);
  const createBuf = make([{
    name: 'CreateBuffer',
    handle: { index: 1, generation: 1 },
    desc: { size: 16n, usage: 1 },
  }]);
  const destroyBuf = make([{
    name: 'Destroy',
    kind: { name: 'Buffer' },
    handle: { index: 1, generation: 1 },
  }]);
  try {
    s.device.submit_bytes(1n, createBuf);
    await s.microtasks();
    assert.equal(s.replies().find(r => r.submission === 1n)?.body.name, 'Committed');

    s.device.submit_bytes(2n, destroyBuf);
    await s.microtasks();
    assert.equal(s.replies().find(r => r.submission === 2n)?.body.name, 'Committed');

    // Frame 3 attempts to recreate retired handle index 1 in generation 1: must be refused.
    s.device.submit_bytes(3n, createBuf);
    await s.microtasks();
    const reply3 = s.replies().find(r => r.submission === 3n);
    assert.equal(reply3?.body.name, 'Refused');
    assert(String(reply3.body.refusal.reason).includes('retired'), reply3.body.refusal.reason);
  } finally { s.device.free(); }
});

test('ReadTexture teardown guards #readback after close or rejection without unmap throw', async () => {
  const s = await fixture();
  let resolveMap, rejectMap;
  const origCreateBuffer = s.raw.createBuffer.bind(s.raw);
  const readbackBuffers = [];
  s.raw.createBuffer = (desc) => {
    const buf = origCreateBuffer(desc);
    if (desc.usage === 9) {
      readbackBuffers.push(buf);
      buf.mapAsync = () => new Promise((res, rej) => { resolveMap = res; rejectMap = rej; });
      buf.getMappedRange = () => new Uint8Array(desc.size).buffer;
      buf.unmap = () => { throw Error('already unmapped/destroyed'); };
      buf.destroy = () => {};
    }
    return buf;
  };
  s.raw.createTexture = (desc) => ({ desc, destroy() {}, createView() { return {}; } });
  s.raw.createCommandEncoder = () => ({
    copyTextureToBuffer() {},
    finish() { return []; },
  });
  const make = (commands) => encodeWire({ commands, bytes: new Uint8Array() }, frameSchema, frameSchema.record);
  const setupAndRead = (texIdx, into) => make([
    {
      name: 'CreateTexture',
      handle: { index: texIdx, generation: 1 },
      desc: {
        size: { width: 1, height: 1 },
        format: { name: 'Rgba8Unorm' },
        usage: 1, // COPY_SRC
        samples: { name: 'One' },
        layers: 0,
      },
    },
    { name: 'ReadTexture', texture: { index: texIdx, generation: 1 }, into },
  ]);

  let unhandled = null;
  const onUnhandled = (e) => { unhandled = e; };
  process.on('unhandledRejection', onUnhandled);
  try {
    // Case 1: mapAsync rejects while device is live -> Fault reply, no throw from unmap().
    s.device.submit_bytes(1n, setupAndRead(10, 1n));
    await s.microtasks();
    assert.equal(s.replies().find(r => r.submission === 1n)?.body.name, 'Committed');
    assert.equal(readbackBuffers.length, 1);
    rejectMap(Error('map failed'));
    await s.microtasks();
    await new Promise(r => setTimeout(r, 0));
    const replies1 = s.replies();
    assert(replies1.some(r => r.submission === 1n && r.body.name === 'Fault'), 'live mapAsync rejection emits Fault');

    // Case 2: device closed via free() before mapAsync fulfills -> no Readback reply, no unhandled rejection.
    s.device.submit_bytes(2n, setupAndRead(11, 2n));
    await s.microtasks();
    assert.equal(s.replies().find(r => r.submission === 2n)?.body.name, 'Committed');
    assert.equal(readbackBuffers.length, 2);
    s.device.free();
    resolveMap();
    await s.microtasks();
    await new Promise(r => setTimeout(r, 0));
    assert.equal(unhandled, null, `unexpected unhandledRejection: ${unhandled}`);
  } finally {
    process.off('unhandledRejection', onUnhandled);
    s.device.free();
  }
});
