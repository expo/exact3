import { bindEncoder } from './ring/ring.mjs';
import { decodeReplies } from './ring/shared/replies.mjs';
import { ordinary } from './ordinary.mjs';
import { uploadLaw } from './upload-law.mjs';

onmessage = async ({ data: { canvas, args, warm, frames, seed, idle, stationary, floor, drawFloor, cameraOnly, uploads: countUploads } }) => {
  let device, wasm, pointer;
  try {
    const adapter = await navigator.gpu.requestAdapter();
    if (!adapter || adapter.info.isFallbackAdapter) throw Error('hardware adapter required');
    const raw = await adapter.requestDevice();
    const law = countUploads && uploadLaw(raw);
    let ringAllocations = 0;
    const allocationFrames = [];
    const countAllocation = () => { ringAllocations++; };
    const write = raw.queue.writeBuffer.bind(raw.queue);
    const floorBuffer = floor && raw.createBuffer({ size: 8 * 1024 * 1024, usage: 12 });
    let writes, writeUs, largest;
    if (floor) raw.queue.writeBuffer = (buffer, offset, data) => {
      if (!(data instanceof Uint8Array)) throw Error('upload probe needs byte views');
      const start = performance.now();
      write(buffer, offset, data);
      if (writes) {
        writeUs += (performance.now() - start) * 1000;
        writes.push(data.byteLength);
        if (!largest || data.byteLength > largest.byteLength) largest = data;
      }
    };
    const module = await WebAssembly.compileStreaming(fetch('./fixture.wasm'));
    const bound = bindEncoder(raw, module);
    ({ device, wasm, pointer } = bound);
    const invoke = (name, ...args) => {
      if (wasm[name](pointer, ...args)) throw Error(`${name} refused`);
    };
    const at = wasm.allocate(pointer, args.length);
    new Uint8Array(wasm.memory.buffer, at, args.length).set(args);
    invoke('make'); invoke('attach', 0, 1280, 720, 1);
    await device.attach(0, canvas);
    const drain = async () => {
      while (device.pending()) {
        for (const { body } of decodeReplies(device.poll())) {
          if (['Refused', 'Fault', 'DeviceLost'].includes(body.name)) throw Error(JSON.stringify(body));
        }
        if (device.pending()) await new Promise(resolve => setTimeout(resolve, 0));
      }
    };
    bound.draw(1n, 0, 1); await drain();
    if (law) law.created(new Uint8Array(wasm.memory.buffer, wasm.output(pointer), wasm.output_len(pointer)), wasm.output_arena_len(pointer));
    if (stationary) {
      const output = () => new Uint8Array(wasm.memory.buffer, wasm.output(pointer), wasm.output_len(pointer));
      const camera = () => { invoke('state'); return JSON.parse(new TextDecoder().decode(output())).game.camera; };
      let submitted = 0, scheduled = 0;
      const turn = ordinary({ output, invoke, draw: async phase => { bound.draw(BigInt(++submitted + 1), 0, phase); await drain(); } });
      for (let i = 0; i < warm; i++) await turn(i * 1000 / 60);
      const cameraBefore = camera(), before = submitted;
      // Reset only the instrument's scheduling count after warming the session.
      const settled = ordinary({ output, invoke, draw: async phase => { bound.draw(BigInt(++submitted + 1), 0, phase); await drain(); } });
      const start = performance.now();
      for (let i = 0; i < frames; i++) scheduled = await settled((i + warm) * 1000 / 60);
      const us = (performance.now() - start) * 1000 / frames;
      postMessage({ rows: [[us, 0, 0, us]], turnsPerBlock: frames, submitted: submitted - before, scheduled, cameraBefore, cameraAfter: camera(), adapter: adapter.info.description });
      return;
    }
    const bare = drawFloor && await import('./draw-floor.mjs');
    let captured;
    const rows = [], uploads = [], first = wasm.next_tick(pointer);
    for (let i = 0; i < warm + frames; i++) {
      await new Promise(resolve => requestAnimationFrame(resolve));
      if (floor) { writes = []; writeUs = 0; largest = null; }
      if (law && i >= warm) { law.begin(); ringAllocations = 0; globalThis.ringAllocation = countAllocation; }
      const t0 = performance.now();
      if (seed !== 'skip-advance') {
        if (idle && i >= warm) invoke('live', 0); else invoke('advance', 1n);
      }
      const t1 = performance.now();
      if (bare && i === warm + frames - 1) captured = bare.captureDraw(() => bound.draw(BigInt(i + 2), 0, 1));
      else bound.draw(BigInt(i + 2), 0, 1);
      const t2 = performance.now(), frame = globalThis.frameMicros;
      if (law && i >= warm) {
        globalThis.ringAllocation = null; law.end(); allocationFrames.push(ringAllocations);
        const limit = cameraOnly ? 10 : 11;
        if (ringAllocations > limit) throw Error(`ring-owned submission allocations: ${ringAllocations}, bound ${limit}`);
      }
      if (i >= warm) rows.push([(t1 - t0) * 1000, frame, (t2 - t1) * 1000 - frame, (t2 - t0) * 1000]);
      if (floor) {
        if (!largest || largest.byteLength > floorBuffer.size) throw Error('upload floor needs one bounded upload');
        const start = performance.now();
        if (seed !== 'skip-floor') write(floorBuffer, 0, largest);
        const floorUs = (performance.now() - start) * 1000;
        if (i >= warm) uploads.push({ writes, writeUs, floorUs, floorBytes: largest.byteLength });
        writes = null;
      }
      await drain();
    }
    if (wasm.next_tick(pointer) !== first + BigInt(warm + (idle ? 0 : frames))) throw Error('tick count differs');
    if (rows.length !== frames || rows.some(row => row.some(n => !Number.isFinite(n) || n < 0))) throw Error('incomplete timing');
    if (floor) {
      const readback = raw.createBuffer({ size: largest.byteLength, usage: 9 });
      const encoder = raw.createCommandEncoder();
      encoder.copyBufferToBuffer(floorBuffer, 0, readback, 0, largest.byteLength);
      raw.queue.submit([encoder.finish()]);
      await readback.mapAsync(1);
      const actual = new Uint8Array(readback.getMappedRange());
      if (!actual.every((byte, i) => byte === largest[i])) throw Error('upload floor bytes differ');
      readback.unmap(); readback.destroy();
    }
    const counted = law && await law.check(new Uint8Array(wasm.memory.buffer, wasm.output(pointer), wasm.output_len(pointer)), wasm.output_arena_len(pointer));
    const bareRows = bare && await bare.measureDraw(captured, warm, frames, seed === 'skip-draws');
    postMessage({ rows, ...(bareRows ? { drawFloor: bareRows } : {}), ...(counted ? { counted: { ...counted, ringAllocations: allocationFrames } } : {}), ...(floor ? { uploads } : {}), adapter: adapter.info.description });
  } catch (error) { postMessage({ error: String(error) }); }
  finally { device?.free(); if (wasm && pointer) wasm.session_free(pointer); }
};
