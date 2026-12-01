import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { preflightBurst } from './window.mjs';

test('two draws submit distinct camera matrices before a burst is timed', async () => {
  async function run(seed) {
    let tick = 0;
    const queue = { writeBuffer() {}, submit() {} };
    const replies = [];
    const device = { pending: () => replies.length > 0, settled: async () => {}, poll: () => replies.splice(0) };
    const storage = new Uint8Array(344);
    const matrix = storage.subarray(8);
    function frame() {
      tick++;
      matrix[0] = seed === 'pose' ? 1 : tick;
      matrix[72] = tick; // Phase can change even if the camera matrix is stale.
      storage[0] = tick; // Outside the uploaded range.
      if (tick === 1) queue.writeBuffer({}, 0, matrix);
      else queue.writeBuffer({}, 0, new Uint32Array(storage.buffer, 4), 1, 84);
      if (seed !== 'submission' || tick === 1) queue.submit([{}]);
      if (seed !== 'commit' || tick === 1) replies.push({ submission: BigInt(tick), body: { name: 'Committed' } });
    }
    await preflightBurst(queue, frame, device, data => data, 1n);
  }
  await run();
  await assert.rejects(run('pose'), /repeated camera matrix/);
  await assert.rejects(run('submission'), /queue submission/);
  await assert.rejects(run('commit'), /missing burst commit/);
});
