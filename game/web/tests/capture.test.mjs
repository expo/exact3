import { test, expect } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { instrument } from './inject.mjs';
import { hash, recordedFrame } from '../../../gpu/ring/ring.mjs';
import { encodeFrame, decodeFrame } from '../../../gpu/ring/tests/frame-codec.mjs';

async function capture(seed = '') {
  const source = (await readFile(new URL('../worker.mjs', import.meta.url), 'utf8')).replace('PAGE_START', '{ bodies: 1 }');
  const { worker } = instrument('', source, seed);
  const draw = worker.slice(worker.indexOf('async function draw('), worker.indexOf('const schedule ='));
  const bytes = encodeFrame({ commands: [{ name: 'EndRenderPass' }], bytes: new Uint8Array(64) });
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  view.setUint32(4, 5 + 0x80000000, true);
  view.setBigUint64(bytes.length - 8, hash(bytes.subarray(0, bytes.length - 72)), true);
  let digested;
  const counts = {}, output = () => bytes;
  const crypto = { subtle: { async digest(_, frame) { digested = frame; return new Uint8Array(32); } } };
  const run = new Function('counts', 'output', 'recordedFrame', 'crypto', `
    const wasm = { output_arena_len: () => 64 }, pointer = 0;
    const BRIDGE = false; let submission = 0n, growAfterSubmit = false;
    let held = true, suspended = false, recovering = false, repaint = false, losses = 0;
    const away = false, attend = () => {}, current = () => {}, submitFrame = () => {}, drain = async () => true, invoke = () => {};
    const decodeReport = () => ({}), state = () => ({ hash: '' });
    ${draw}
    return draw(0.5);
  `);
  await run(counts, output, recordedFrame, crypto);
  decodeFrame(Uint8Array.from(counts.frame), true);
  expect(Uint8Array.from(counts.frame)).toEqual(digested);
}

test('held capture and digest consume the same strict recorded frame', () => capture());
test('capturing the live form is refused by the recorded-frame acceptance', async () => {
  await expect(capture('live-capture')).rejects.toThrow('checksum mismatch');
});

async function copyProbes(seed = '') {
  const source = (await readFile(new URL('../worker.mjs', import.meta.url), 'utf8')).replace('PAGE_START', '{ bodies: 1 }');
  const { worker } = instrument('', source, '');
  const fixed = await readFile(new URL('./fix2.mjs', import.meta.url), 'utf8');
  const w = { memory: new WebAssembly.Memory({ initial: 1 }), output: () => 32, output_len: () => 256, output_arena_len: () => 128 };
  const slice = Uint8Array.prototype.slice;
  for (const kind of ['worker', 'queued']) {
    const counts = { copies: 0, copied: 0 };
    let code = kind === 'worker'
      ? worker.slice(worker.indexOf('const slice = Uint8Array.prototype.slice;'), worker.indexOf('const submit = submitFrame'))
      : fixed.slice(fixed.indexOf('let copies = 0, copied = 0;'), fixed.indexOf('    b.draw(1n, 0, 1);'));
    if (kind === seed) code = code.replace('if (bytes)', 'if (true)');
    const stats = new Function('wasm', 'pointer', 'w', 'p', 'counts', 'originalSlice', `${code}; return () => ${kind === 'worker' ? 'counts' : '({ copies, copied })'};`)(w, 0, w, 0, counts, slice);
    try {
      new Uint8Array(w.memory.buffer, 32, 120).slice();
      new Uint8Array(w.memory.buffer, 32, 256).slice(0, 120);
      new Uint8Array(w.memory.buffer, 32, 256).slice(-8);
      expect(stats().copies).toBe(0);
      new Uint8Array(w.memory.buffer, 152, 128).slice();
      expect(stats().copies).toBe(1);
      expect(stats().copied).toBe(128);
      new Uint8Array(w.memory.buffer, 32, 256).slice();
      expect(stats().copies).toBe(2);
      expect(stats().copied).toBe(kind === 'worker' ? 256 : 384);
      if (kind === 'worker') {
        counts.recording = true;
        new Uint8Array(w.memory.buffer, 32, 256).slice();
        expect(stats().copies).toBe(2);
      }
    } finally { Uint8Array.prototype.slice = slice; }
  }
}
test('copy probes distinguish retained headers from copied payloads', () => copyProbes());
for (const seed of ['worker', 'queued']) test(`the ${seed} header-counting seed fails the same copy acceptance`, async () => {
  await expect(copyProbes(seed)).rejects.toThrow();
});
