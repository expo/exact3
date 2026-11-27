import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { frameSchema } from '../frame-schema.mjs';
import { encodeWire, hash } from '../ring.mjs';
import { encodeFrame } from './frame-codec.mjs';

export const hex = path => Buffer.from(readFileSync(new URL(path, import.meta.url), 'utf8').replace(/\s/g, ''), 'hex');
export const frames = bytes => {
  const next = bytes.indexOf(bytes.subarray(0, 8), 8);
  return [bytes.subarray(0, next), bytes.subarray(next)];
};

export function nativeOnlyFrames() {
  const schema = structuredClone(frameSchema);
  schema.record.record.find(([name]) => name === 'commands')[1].vec.variants.push(
    [28, 'CreateBakedShaderModule', [
      ['handle', { record: [['index', 'u32'], ['generation', 'u32']] }],
      ['key', { array: [32, 'u8'] }],
      ['requires', 'u32'],
    ]],
  );
  const handle = { index: 0, generation: 1 };
  const empty = new Uint8Array();
  const buffer = { name: 'CreateBuffer', handle, desc: { size: 4n, usage: 2 } };
  const baked = encodeWire({
    commands: [buffer, { name: 'CreateBakedShaderModule', handle, key: Array(32).fill(17), requires: 0 }],
    bytes: empty,
  }, schema, schema.record);
  const choice = name => ({ name });
  const format = choice('Rgba8Unorm');
  const texture = { name: 'CreateTexture', handle, desc: {
    size: {width: 4, height: 4}, format, usage: 8, samples: choice('One'), layers: 0,
  }};
  const source = new TextEncoder().encode('vsfs@vertex fn vs() -> @builtin(position) vec4f { return vec4f(0); } @fragment fn fs() -> @location(0) vec4f { return vec4f(1); }');
  const pipeline = { name: 'CreateRenderPipeline', handle, desc: {
    layout: handle, shader: handle, vertex_entry: { offset: 0, length: 2 },
    fragment_entry: {offset: 2, length: 2}, vertices: [],
    targets: [{format, blend: null, write_mask: 15}], depth: null, strip_index: null,
    topology: choice('TriangleList'), samples: choice('One'), cull: choice('None'), front: choice('Ccw'),
  }};
  const frame = (commands, bytes = empty) => ({ commands, bytes });
  const samples = [];
  for (const [command, fixture] of [
    [texture, frame([texture])],
    [pipeline, frame([
      {name: 'CreatePipelineLayout', handle, groups: []},
      {name: 'CreateShaderModule', handle, source: {offset: 4, length: source.length - 4}, requires: 0},
      pipeline,
    ], source)],
  ]) {
    const one = encodeFrame(fixture), baseline = one.slice();
    command.desc.samples = choice('Four');
    const four = encodeFrame(fixture);
    const differences = Array.from(one.subarray(0, -8).keys()).filter(i => one[i] !== four[i]);
    assert.equal(differences.length, 1);
    const at = differences[0];
    assert.deepEqual([one[at], four[at]], [1, 4]);
    one[at] = 2;
    new DataView(one.buffer, one.byteOffset, one.byteLength).setBigUint64(one.length - 8, hash(one.subarray(0, -8)), true);
    samples.push([`two samples in ${command.name}`, one, baseline]);
  }
  return [['a baked shader command', baked, encodeFrame(frame([buffer]))], ...samples];
}
