import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { encodeFrame } from '../../../../gpu/ring/tests/frame-codec.mjs';

// The rewritten module is written outside the tree: a blocking unit's inputs stay as they were while it runs.
const directory = pathToFileURL(`${await mkdtemp(join(tmpdir(), 'compare-law-'))}/`);
const source = await readFile(new URL('./upload-law.mjs', import.meta.url), 'utf8');
const ring = new URL('../../../../gpu/ring/', import.meta.url).href;
await writeFile(new URL('law.mjs', directory), source.replaceAll("'./ring/", `'${ring}`));
const { uploadLaw } = await import(new URL('law.mjs', directory).href);

async function acceptance(wrong) {
  const raw = {
    createBuffer({ size }) {
      const bytes = new Uint8Array(size);
      return { size, bytes, async mapAsync() {}, getMappedRange: () => bytes.buffer, unmap() {}, destroy() {} };
    },
    createCommandEncoder() {
      const copies = [];
      return { copyBufferToBuffer(source, start, target, offset, size) { copies.push(() => target.bytes.set(source.bytes.subarray(start, start + size), offset)); }, finish: () => copies };
    },
    queue: {
      writeBuffer(buffer, offset, data) { buffer.bytes.set(data, offset); },
      submit(lists) { for (const list of lists) for (const copy of list) copy(); },
    },
  };
  const law = uploadLaw(raw), handles = [1, 2].map(index => ({ index, generation: 1 }));
  const buffers = handles.map(() => raw.createBuffer({ size: 16, usage: 8 }));
  const creation = encodeFrame({ commands: handles.map(handle => ({ name: 'CreateBuffer', handle, desc: { size: 16n, usage: 2 } })), bytes: new Uint8Array() });
  law.created(creation, 0);
  const bytes = new Uint8Array(16).fill(73);
  law.begin(); raw.queue.writeBuffer(buffers[wrong ? 1 : 0], 0, bytes); law.end();
  return law.check(encodeFrame({ commands: [{ name: 'WriteBuffer', buffer: handles[0], offset: 0n, bytes: { offset: 0, length: 16 } }], bytes }), 16);
}
test('the device oracle reads the destination named at creation', async () => { await acceptance(false); });
test('two equal buffers with the write sent to the wrong one are refused', async () => {
  await assert.rejects(acceptance(true), /upload destination differs/);
});
