import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { decodeFrame, encodeFrame } from '../../../gpu/ring/tests/frame-codec.mjs';
import { frameSchema } from '../../../gpu/ring/frame-schema.mjs';
import { call, frames, picture } from './browser.mjs';

// These operations run against the shipped ring and wasm, on a hardware device.
async function encoderCase({ schema, bodies, surfaceOnly }) {
  const { bindEncoder, encodeWire, decodeReplies, decodeReport, encode, argumentsShape, seed } = await import('/worker.mjs');
  const adapter = await navigator.gpu.requestAdapter();
  let raw = await adapter.requestDevice();
  const module = await WebAssembly.compileStreaming(fetch('/fixture.wasm'));
  const b = bindEncoder(raw, module, { request: async () => (raw = await (await navigator.gpu.requestAdapter()).requestDevice()) });
  const { wasm: w, pointer: p, device: d } = b;
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const drain = async () => {
    const replies = [];
    while (d.pending()) { replies.push(...decodeReplies(d.poll())); if (d.pending()) await new Promise(r => setTimeout(r, 0)); }
    return replies;
  };
  const good = async () => check(!(await drain()).some(r => ['Refused', 'Fault'].includes(r.body.name)), 'queued frame commits after memory growth');
  const output = () => new Uint8Array(w.memory.buffer, w.output(p), w.output_len(p));
  const originalSlice = Uint8Array.prototype.slice;
  try {
    if (surfaceOnly) {
      check(JSON.stringify(Object.keys(b).sort()) === JSON.stringify(['device', 'draw', 'pointer', 'wasm']), 'binding surface consumes encoder frames without tokens');
      const external = Object.freeze({ bytes: new Uint8Array(32), arenaLength: 0, staging: false });
      d.submit_encoded(1n, external);
      check((await drain()).some(r => r.body.name === 'Refused' && /foreign encoder token/.test(r.body.refusal.reason)), 'external encoder token refused');
      return { properties: Object.keys(b).sort(), externalToken: 'REFUSED' };
    }
    const args = encode({ bodies, rest: false, panic_at: 0n }, argumentsShape), bytes = new Uint8Array(args.length + 8);
    bytes.set(args); new DataView(bytes.buffer).setBigUint64(args.length, seed, true);
    new Uint8Array(w.memory.buffer, w.allocate(p, bytes.length), bytes.length).set(bytes);
    check(w.make(p) === 0, 'make');
    const canvas = document.createElement('canvas'); canvas.id = 'queued'; canvas.style = 'position:fixed;top:0;left:0'; canvas.width = canvas.height = 544; document.body.append(canvas);
    await d.attach(0, canvas); check(w.attach(p, 0, 544, 544, 1) === 0, 'attach');
    let copies = 0, copied = 0;
    Uint8Array.prototype.slice = function(...args) {
      const result = originalSlice.apply(this, args);
      if (this.buffer === w.memory.buffer) {
        const end = w.output(p) + w.output_len(p) - 8, start = end - w.output_arena_len(p);
        const first = Math.trunc(Number(args[0]) || 0), from = this.byteOffset + Math.min(this.length, first < 0 ? Math.max(0, this.length + first) : first);
        const bytes = Math.max(0, Math.min(end, from + result.length) - Math.max(start, from));
        if (bytes) { copies++; copied += result.length; }
      }
      return result;
    };
    b.draw(1n, 0, 1); await good();
    check(copies === 1, 'staged frame owns one copy'); const staged = copies; copies = copied = 0;
    w.advance(p, 1n); b.draw(2n, 0, 0.25); await good();
    check(copies === 0, 'immediate frame owns zero copies');
    const creation = index => encodeWire({ commands: [{ name: 'CreateBuffer', handle: { index, generation: d.generation() }, desc: { size: 4n, usage: 8 } }], bytes: new Uint8Array() }, schema, schema.record);
    d.submit_bytes(3n, creation(900000));
    // Resize makes the queued frame stage too: it must not copy its arena twice.
    // A resize takes CSS pixels at a ratio: 272 at 2 keeps the canvas's 544 pixels.
    check(w.resize(p, 0, 272, 272, 2) === 0, 'queued resize'); w.advance(p, 1n);
    b.draw(4n, 0, 0.25); const length = w.output_len(p);
    const queuedCopies = copies, queuedBytes = copied;
    const oldMemory = w.memory.buffer; w.allocate(p, oldMemory.byteLength + 1024 * 1024);
    check(oldMemory.byteLength === 0, 'queued test grows wasm memory');
    check(w.frame(p, 0, 1) === 0, 'later encode overwrites output');
    await good(); check(copies === 1, 'queued staged frame is not copied twice');
    check(w.report(p, 0, 0.25) === 0, 'report');
    const report = decodeReport(output());
    await raw.queue.onSubmittedWorkDone();
    await window.queuedPicture(report);
    check(queuedCopies === 1 && queuedBytes === length, 'queued frame owns commands and arena once');
    d.submit_bytes(5n, creation(900001)); b.draw(6n, 0, 0.5);
    raw.destroy(); await d.lost();
    const lost = await drain();
    for (const id of [5n, 6n]) check(lost.some(r => r.submission === id && r.body.name === 'Refused'), 'loss refuses staged and queued work');
    await d.recover(); check(!d.pending(), 'recovery does not replay queued work');
    return { bodies, immediateCopies: 0, stagedCopies: staged, queuedCopies: 1, queuedBytes: length, grew: true, overwritten: true, lossRefused: 2 };
  } finally { Uint8Array.prototype.slice = originalSlice; d.free(); w.session_free(p); }
}

export async function fix2Checks(browser, origin) {
  const results = [];
  const check = async (name, run) => {
    const page = await browser.newPage({ viewport: { width: 800, height: 800 } });
    try {
      await page.exposeFunction('queuedPicture', report => picture(page, { report }, '#queued'));
      await page.goto(`${origin}/check/index.html?held&rest`); await page.evaluate(() => window.game);
      results.push({ name, status: 'PASS', measured: await run(page) });
    } catch (error) { results.push({ name, status: 'FAIL', reason: String(error).split('\n')[0] }); }
    finally { await page.close(); }
  };
  await check('encoder-surface', page => page.evaluate(encoderCase, { schema: frameSchema, surfaceOnly: true }));
  for (const bodies of [64, 512]) await check(`queued-growth-${bodies}`, page => page.evaluate(encoderCase, { schema: frameSchema, bodies }));
  await check('rest-wake-clock', async page => {
    await page.locator('canvas').focus(); await call(page, 'clock', 'live'); await frames(page, 8);
    const before = await call(page, 'stats'); await page.waitForTimeout(3000);
    assert.equal((await call(page, 'stats')).callbacks, before.callbacks, 'three seconds really at rest');
    await page.keyboard.down('ArrowRight');
    let wakeCallbacks;
    for (let i = 0; i < 200; i++) {
      ({ wakeCallbacks } = await call(page, 'stats'));
      if (wakeCallbacks?.length === 2) break;
      await page.waitForTimeout(10);
    }
    assert.equal(wakeCallbacks?.length, 2, 'two real callbacks after the wake');
    assert.equal(wakeCallbacks[0].ticks, 0, 'first wake callback runs zero ticks');
    assert(wakeCallbacks[1].ticks <= 1, 'second wake callback runs at most one tick');
    await page.keyboard.up('ArrowRight'); await call(page, 'clock', 'held');
    return { restMs: 3000, callbacks: wakeCallbacks };
  });
  await check('held-recovery', async page => {
    const control = await browser.newPage({ viewport: { width: 800, height: 800 } });
    const normalized = bytes => {
      const frame = decodeFrame(Uint8Array.from(bytes), true);
      const visit = value => {
        if (!value || typeof value !== 'object' || ArrayBuffer.isView(value)) return;
        if ('index' in value && 'generation' in value) value.generation = 1;
        for (const child of Object.values(value)) visit(child);
      };
      visit(frame);
      return createHash('sha256').update(encodeFrame(frame)).digest('hex');
    };
    try {
      for (const p of [page, control]) {
        await p.goto(`${origin}/check/index.html?held`); await p.evaluate(() => window.game);
        await call(p, 'advance', 2); await call(p, 'draw', 0.25);
      }
      const expected = await picture(control, await call(control, 'draw', 0.25));
      const before = await call(page, 'stats');
      await call(page, 'lose'); await call(page, 'barrier'); await frames(page, 4);
      const after = await call(page, 'stats');
      assert.equal(after.generation, before.generation, 'idle held loss defers recovery');
      assert.equal(after.submits, before.submits, 'idle held loss submits nothing');
      assert.equal(await picture(page, await call(page, 'draw', 0.25)), expected, 'explicit recovery draw preserves fractional phase');
      assert.equal((await call(page, 'stats')).generation, before.generation + 1, 'requested frame recovers the device');
      const digests = [];
      // Re-creation is checked by its picture. Subsequent wire frames differ only
      // in handle generation, which is normalized before hashing every byte.
      for (const [ticks, phase] of [[0, 0.5], [1, 0.75], [3, 1]]) {
        const pair = [];
        for (const p of [page, control]) {
          await call(p, 'advance', ticks); await call(p, 'draw', phase);
          pair.push(normalized((await call(p, 'stats')).frame));
        }
        assert.equal(pair[0], pair[1], 'held recovery encoded frames match the uninterrupted run'); digests.push(pair[0]);
      }
      return { unsolicitedSubmits: after.submits - before.submits, generation: after.generation, digests };
    } finally { await control.close(); }
  });
  return results;
}
