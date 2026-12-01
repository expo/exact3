// Observe the camera the pass receives. Its world-to-clip matrix leads the 336-byte uniform.
export async function preflightBurst(queue, frame, device, decodeReplies, firstId) {
  const { writeBuffer, submit } = queue;
  const own = Object.getOwnPropertyDescriptors(queue);
  const cameras = [];
  let matrix, submissions;
  try {
    queue.writeBuffer = function (buffer, offset, data, start = 0, length) {
      const stride = data.BYTES_PER_ELEMENT ?? 1;
      const size = length === undefined ? data.byteLength - start * stride : length * stride;
      if (offset === 0 && size === 336) {
        const at = (data.byteOffset ?? 0) + start * stride;
        matrix = new Uint8Array(data.buffer ?? data, at, 64).slice();
      }
      return writeBuffer.apply(this, arguments);
    };
    queue.submit = function (buffers) {
      const result = submit.call(this, buffers);
      if (buffers.length) {
        submissions++;
        if (!matrix) throw Error('missing camera matrix before queue submission; check the pass uniform');
        cameras.push(matrix);
      }
      return result;
    };
    for (let i = 0; i < 2; i++) {
      matrix = undefined;
      submissions = 0;
      frame();
      if (submissions !== 1) throw Error('expected one queue submission per burst draw; check both draws');
    }
    const committed = [];
    while (device.pending()) {
      await device.settled();
      for (const { submission, body } of decodeReplies(device.poll())) {
        if (body.name === 'Committed') committed.push(submission);
        if (['Fault', 'Refused', 'DeviceLost'].includes(body.name)) throw Error(`burst submission ${submission}: ${body.reason ?? body.refusal?.reason ?? body.name}`);
      }
    }
    if (committed.length !== 2 || committed[0] !== firstId || committed[1] !== firstId + 1n)
      throw Error('missing burst commit; check the two submission identities');
    if (cameras[0].every((byte, i) => byte === cameras[1][i]))
      throw Error('repeated camera matrix; advance and submit both camera poses');
  } finally {
    for (const key of ['writeBuffer', 'submit']) {
      if (own[key]) Object.defineProperty(queue, key, own[key]);
      else delete queue[key];
    }
  }
}

export async function measure({ wasm, pointer, invoke, bound, raw, drain, decodeReplies, warm, frames, burst }) {
  const raf = () => new Promise(resolve => requestAnimationFrame(resolve));
  const initial = wasm.next_tick(pointer);
  let sequence = 1;
  function frame() {
    const start = performance.now();
    invoke('advance', 1n);
    const tick = performance.now();
    bound.draw(BigInt(++sequence), 0, 1);
    const end = performance.now(), call = globalThis.frameMicros;
    return [(tick - start) * 1000, call, (end - tick) * 1000 - call, (end - start) * 1000];
  }
  async function next(message) {
    const pending = new Promise(resolve => { onmessage = ({ data }) => resolve(data); });
    postMessage(message);
    return pending;
  }
  for (let i = 0; i < warm; i++) {
    await raf();
    frame();
    await drain();
  }
  if (burst) await preflightBurst(raw.queue, frame, bound.device, decodeReplies, BigInt(sequence + 1));
  await raw.queue.onSubmittedWorkDone();
  let command = await next({ ready: true });
  for (;;) {
    const rows = [], timestamps = [];
    let count = 0;
    const before = sequence, start = performance.now();
    if (command.mode === 'rest') {
      do {
        await raf();
        count++;
      } while (performance.now() - start < command.ms);
    } else {
      for (let i = 0; i < frames; i++) {
        timestamps.push(await raf());
        rows.push(frame());
        if (command.mode === 'burst') rows.push(frame());
        await drain();
        count++;
      }
    }
    await raw.queue.onSubmittedWorkDone();
    const ms = performance.now() - start;
    const expected = command.mode === 'rest' ? 0 : frames * (command.mode === 'burst' ? 2 : 1);
    if (wasm.next_tick(pointer) !== initial + BigInt(sequence - 1) || rows.length !== sequence - before || rows.length !== expected)
      throw Error('tick or timing row count differs');
    command = await next({ mode: command.mode, count, rows, ms, gaps: timestamps.slice(1).map((v, i) => v - timestamps[i]) });
  }
}
