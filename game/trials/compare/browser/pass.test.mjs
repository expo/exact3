import { test, expect } from 'bun:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { testSource } from '../../../../gpu/ring/tests/access.mjs';
import { encodeFrame } from '../../../../gpu/ring/tests/frame-codec.mjs';
import { hash } from '../../../../gpu/ring/ring.mjs';

const ring = new URL('../../../../gpu/ring/', import.meta.url);
const source = await readFile(new URL('ring.mjs', ring), 'utf8');
async function implementation(seed) {
  const needle = 'c.resolved ??=';
  if (seed) assert(source.includes(needle), 'descriptor seed must match');
  const text = seed ? source.replace(needle, 'c.resolved =') : source;
  // Written outside the tree, so a blocking unit's inputs stay as they were while it runs, and in a directory
  // of its own: the resolver remembers a directory's entries, and a file added after the first import is not found.
  const built = pathToFileURL(`${await mkdtemp(join(tmpdir(), 'compare-pass-'))}/`);
  const file = new URL(`${seed ? 'seed' : 'kept'}.mjs`, built);
  await writeFile(file, testSource(text).replaceAll("from './", `from '${ring.href}`));
  return import(file.href);
}

async function acceptance(seed) {
  const { RingDevice, testAccess } = await implementation(seed);
  const handle = { index: 1, generation: 1 };
  const frame = encodeFrame({ commands: [
    { name: 'BeginRenderPass', desc: { colors: [{ view: handle, resolve: null, load: { name: 'Load' }, store: { name: 'Store' } }], depth: null, reads: [], pass: 2 } },
    { name: 'Draw', vertices: { start: 0, end: 3 }, instances: { start: 0, end: 1 } },
    { name: 'EndRenderPass' },
  ], bytes: new Uint8Array() });
  const view = new DataView(frame.buffer);
  view.setUint32(4, view.getUint32(4, true) + 0x80000000, true);
  view.setBigUint64(frame.length - 8, hash(frame.subarray(0, frame.length - 8)), true);
  for (const n of [8, 64]) {
    const descriptors = new Set();
    let draws = 0;
    const raw = {
      lost: new Promise(() => {}), limits: {}, destroy() {},
      pushErrorScope() {}, popErrorScope: async () => null,
      queue: { submit() {} },
      createCommandEncoder() {
        return {
          beginRenderPass(descriptor) {
            descriptors.add(descriptor);
            return { draw() { draws++; }, end() {} };
          },
          finish() { return {}; },
        };
      },
    };
    const device = new RingDevice(raw), access = testAccess(device);
    access.objects.set('TextureView', new Map([[1, { generation: 1, value: {} }]]));
    for (let i = 0; i < n; i++) {
      const token = {};
      access.encoded.set(token, { bytes: frame, arenaLength: 0, staging: false });
      device.submit_encoded(BigInt(i), token);
      await Promise.resolve(); await Promise.resolve();
      device.poll();
    }
    device.free();
    assert.equal(draws, n, 'every pass still draws');
    assert.equal(descriptors.size, 1, 'one descriptor per retained pass');
  }
}

test('a retained pass reuses its descriptor at eight and sixty-four submissions', async () => {
  await acceptance(false);
});
test('rebuilding a retained descriptor is refused by the same bound', async () => {
  await expect(acceptance(true)).rejects.toThrow('one descriptor per retained pass');
});
