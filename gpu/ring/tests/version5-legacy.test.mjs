import { test, expect } from 'bun:test';
import { frameSchema } from '../frame-schema.mjs';
import { encodeWire } from '../ring.mjs';
import { decodeFrame } from './frame-codec.mjs';
import { frames, hex } from './native-only-frames.mjs';
const old = hex('./frame-v4.hex');
const current = hex('../../../game/render-core/tests/post_baseline.hex');
const record = JSON.parse(JSON.stringify(frameSchema.record), (key, value) => key === 'record' ? value.filter(([name]) => !['bias_constant', 'bias_slope'].includes(name)) : value);
test('version five normalizes every kept frame to its previous bytes', () => {
  expect(frameSchema.version).toBe(5);
  const normalized = frames(current).map(bytes => {
    const frame = decodeFrame(bytes, true);
    for (const c of frame.commands) if (c.name === 'CreateRenderPipeline' && c.desc.depth) {
      expect([c.desc.depth.bias_constant, c.desc.depth.bias_slope]).toEqual([0, 0]);
    }
    return encodeWire(frame, { ...frameSchema, version: 4 }, record);
  });
  expect(Buffer.concat(normalized)).toEqual(old);
});
test('version four is refused before reading its changed depth payload', () => {
  for (const bytes of frames(old)) expect(() => decodeFrame(bytes, true)).toThrow('wire version');
});
