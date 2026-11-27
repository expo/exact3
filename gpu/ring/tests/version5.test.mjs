import { test, expect } from 'bun:test';
import { RingDevice } from '../ring.mjs';
import { decodeReplies } from '../../web/shared/replies.mjs';
import { nativeOnlyFrames } from './native-only-frames.mjs';

function refuseBeforeGpu(bytes) {
  let gpuCalls = 0;
  const ring = new RingDevice({
    lost: new Promise(() => {}),
    destroy() {},
    limits: {},
    pushErrorScope() { gpuCalls++; },
    createBuffer() { gpuCalls++; },
    createTexture() { gpuCalls++; },
    createRenderPipeline() { gpuCalls++; },
    createRenderPipelineAsync() { gpuCalls++; },
    createCommandEncoder() { gpuCalls++; },
    queue: { submit() { gpuCalls++; } },
  });
  try {
    ring.submit_bytes(1n, bytes);
    const [reply, ...rest] = decodeReplies(ring.poll());
    expect(rest).toEqual([]);
    expect(reply.body.name).toBe('Refused');
    expect(reply.body.refusal).toMatchObject({ command_index: 0, reason: expect.stringContaining('unknown wire tag') });
    expect(gpuCalls).toBe(0);
  } finally {
    ring.free();
  }
}
for (const [name, bytes] of nativeOnlyFrames()) {
  test(`wire five refuses ${name} before the ring touches the GPU`, () => refuseBeforeGpu(bytes));
}
