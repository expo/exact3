import assert from 'node:assert/strict';

// The trial compiles these functions from the ordinary worker, including its
// draw decision and scheduling decision. No timing hook enters a delivery.
export function ordinaryWorker(source, seed = '') {
  const between = (start, end) => {
    assert.equal(source.split(start).length, 2, start);
    return source.slice(source.indexOf(start), source.indexOf(end, source.indexOf(start)));
  };
  let live = between('const schedule = () => {', 'const wake =');
  if (seed === 'force-draw') {
    const decision = 'if (turned.draw || repaint) await draw(';
    assert.equal(live.split(decision).length, 2, decision);
    live = live.replace(decision, 'if (true) await draw(');
  }
  // The worker's other state as a page in view holds it: not held, not away, nothing lost, no bridge.
  return `export function ordinary({ output, invoke, draw }) {
    let held = false, suspended = false, failed = false, stopped = false, recovering = false, repaint = false, callback, scheduled = 0;
    const away = null, BRIDGE = false, ran = () => {}, usable = () => {}, publish = () => {}, enqueue = fn => fn();
    const requestAnimationFrame = () => { scheduled++; return 0; };
    ${between('const turn = () =>', 'async function draw(')}
    ${live}
    return async now => { callback = undefined; await live(now); return scheduled; };
  }`;
}

export function stationaryAcceptance({ frames, submitted, scheduled, cameraBefore, cameraAfter }) {
  assert.equal(frames, 120, 'stationary reading covers 120 turns');
  assert(cameraBefore !== undefined, 'stationary camera is observed');
  assert.deepEqual(cameraAfter, cameraBefore, 'stationary camera stays fixed');
  assert.equal(submitted, 0, 'ordinary worker submits no frame at rest');
  assert.equal(scheduled, 0, 'ordinary worker schedules no callback at rest');
}
