import { assertBunVersion } from '../../../game/web/bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { compactScript, releaseScript, sizes } from '../build.mjs';
import { RingDevice } from '../dist/ring.mjs';
import { decodeReplies } from '../../web/shared/replies.mjs';
import { sameRuntime, unchangedTree } from './blocks-run.mjs';
const runtime = await sizes();
const sourcePath = new URL('../ring.mjs', import.meta.url);
const source = await readFile(sourcePath, 'utf8');
const compact = compactScript(source);
const gzipBytes = script => gzipSync(script).length;
async function checkShipped(path, a, b) {
  const shipped = await readFile(path, 'utf8');
  assert.equal(gzipBytes(shipped), Math.min(gzipBytes(a), gzipBytes(b)), 'ship the smaller gzip candidate');
  assert(shipped === a || shipped === b, 'ship one of the two scripts intact');
}
await checkShipped(new URL('../dist/ring.mjs', import.meta.url), source, compact);
const seed = await mkdtemp(join(tmpdir(), 'ring-artifact-'));
try {
  const file = join(seed, 'ring.mjs');
  await copyFile(sourcePath, file);
  if (gzipBytes(source) > gzipBytes(compact))
    await assert.rejects(checkShipped(file, source, compact), /smaller gzip candidate/);
  else
    await checkShipped(file, source, compact);
  // Either candidate can win. A tie also meets the byte law.
  for (const [a, b] of [[source, compact], [compact, source], [source, source]]) {
    await writeFile(file, releaseScript(a, b));
    await checkShipped(file, a, b);
  }
} finally { await rm(seed, { recursive: true, force: true }); }

for (const files of Object.values(runtime)) for (const file of files) {
  assert.match(file.sha256 ?? '', /^[0-9a-f]{64}$/, 'runtime identity uses a digest');
  assert(file.compressor?.name && file.compressor?.version, 'gzip names compressor version');
}
const runner = await readFile(new URL('./blocks-run.mjs', import.meta.url), 'utf8');
assert(!runner.includes('assert.deepEqual(runtime, earlier[2].sizes'), 'frozen check excludes compressor-dependent bytes');
const otherCompressor=structuredClone(runtime);
for(const files of Object.values(otherCompressor))for(const f of files){f.gzip++;f.compressor.version='different';}
sameRuntime(runtime,otherCompressor);
for(const field of ['raw','sha256']){
  const changed=structuredClone(runtime);changed.ring[0][field]=field==='raw'?0:'0'.repeat(64);
  assert.throws(()=>sameRuntime(changed,runtime),/raw bytes or digest/);
}
unchangedTree('unchanged','unchanged');assert.throws(()=>unchangedTree('clean','modified'),/plain check changes/);

// Submit the recorded wire cases to the release module through its public API.
const corpus = await readFile(new URL('./wire-bounds.hex', import.meta.url), 'utf8');
const cases = corpus.trim().split('\n').filter(line => /^(Uniform|StorageRead)-/.test(line)).map(line => line.split(' '));
assert(cases.some(([, expected]) => expected === 'accept') && cases.some(([, expected]) => expected !== 'accept'));
for (const [name, expected, hex] of cases) {
  let bindings = 0;
  const device = new RingDevice({
    limits: { maxBufferSize: 1 << 20 }, lost: new Promise(() => {}), destroy() {},
    pushErrorScope() {}, popErrorScope: async () => null,
    createBuffer: () => ({}), createBindGroupLayout: () => ({}),
    createBindGroup() { bindings++; return {}; },
  });
  try {
    device.submit_bytes(7n, Buffer.from(hex, 'hex'));
    const replies = [];
    while (device.pending()) {
      await device.settled();
      replies.push(...decodeReplies(device.poll()));
    }
    const accepted = expected === 'accept';
    assert.deepEqual(replies.map(r => [r.submission, r.body.name]), [[7n, accepted ? 'Committed' : 'Refused']], name);
    if (!accepted) assert.match(replies[0].body.refusal.reason, new RegExp(expected), name);
    assert.equal(bindings, Number(accepted), name);
  } finally { device.free(); }
}
console.log(`artifact identity, gzip choice and ${cases.length} shipped wire bindings: PASS`);
