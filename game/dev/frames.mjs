// A Presentation follows a commit with a picture. Timestamp readbacks can arrive
// in a later poll, so keep them with their submission until the sample closes.
export function frameMeter(report) {
  let last, start;
  const frames = new Map();
  function reset() {
    start = last = undefined;
    frames.clear();
  }
  function read(replies) {
    for (const { submission, body } of replies) {
      if (body.name !== 'Presentation') continue;
      const now = performance.now();
      if (last !== undefined) frames.set(submission, { interval: now - last, passes: [] });
      start ??= now;
      last = now;
    }
    for (const { submission, body } of replies) {
      if (body.name === 'PassTime') frames.get(submission)?.passes.push(body);
    }
    if (!frames.size || last - start < 500) return;
    const elapsed = last - start;
    start = last;
    const intervals = Array.from(frames.values(), frame => frame.interval);
    let gpuFrames = 0, total = 0;
    const passes = {};
    for (const frame of frames.values()) {
      if (!frame.passes.length || frame.passes.some(p => p.nanos === null)) continue;
      gpuFrames++;
      for (const { pass, nanos } of frame.passes) {
        const ms = Number(nanos) / 1e6;
        passes[pass] = (passes[pass] ?? 0) + ms;
        total += ms;
      }
    }
    for (const pass in passes) passes[pass] /= gpuFrames;
    report({ frames: frames.size, fps: frames.size * 1000 / elapsed, intervals, gpuFrames, gpuMs: gpuFrames ? total / gpuFrames : null, passes });
    frames.clear();
  }
  return { read, reset };
}
