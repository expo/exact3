import { openSimulation } from './session.mjs';

const canvas = document.querySelector('canvas');
const context = canvas.getContext('2d');
const score = document.querySelector('#score');
const button = document.querySelector('button');
const replay = document.querySelector('#replay');
const schema = CANVAS_SCHEMA;
const module = await WebAssembly.compile(Uint8Array.from(atob(CANVAS_WASM), c => c.charCodeAt(0)));

function draw({x, cell, score: collected}) {
  context.fillStyle = '#172c35';
  context.fillRect(0, 0, 256, 64);
  context.fillStyle = '#e8bb53';
  for (let coin = collected + 1; coin <= 7; coin++) context.fillRect(coin * 32 + 12, 36, 8, 8);
  const left = x * 32 + 6;
  context.fillStyle = '#9addd1';
  context.fillRect(left, 24, 20, 16);
  context.fillRect(left + 4, 16, 12, 8);
  context.fillRect(left + cell * 4, 40, 5, 6);
  context.fillRect(left + 15 - cell * 4, 40, 5, 6);
  score.textContent = String(collected);
}

function play() {
  const sim = openSimulation(module, schema);
  const listeners = new AbortController();
  const options = {signal: listeners.signal};
  const keys = new Map([['ArrowLeft', 'left'], ['ArrowRight', 'right']]);
  const held = new Set();
  let raf, last, remainder = 0;
  const release = () => {
    for (const action of held) sim.key(action, false);
    held.clear();
    last = undefined;
    remainder = 0;
  };
  const key = event => {
    const action = keys.get(event.code);
    if (!action) return;
    event.preventDefault();
    const down = event.type === 'keydown';
    if (down === held.has(action)) return;
    if (down) held.add(action); else held.delete(action);
    sim.key(action, down);
  };
  const frame = time => {
    if (last !== undefined) remainder += (time - last) * schema.tickRate / 1000;
    last = time;
    const due = Math.floor(remainder);
    remainder -= due;
    if (due > 0) draw(sim.step(Math.min(8, due)));
    raf = requestAnimationFrame(frame);
  };
  draw(sim.step(0));
  replay.textContent = '';
  window.addEventListener('keydown', key, options);
  window.addEventListener('keyup', key, options);
  window.addEventListener('blur', release, options);
  document.addEventListener('visibilitychange', release, options);
  raf = requestAnimationFrame(frame);
  return () => {
    cancelAnimationFrame(raf);
    listeners.abort();
    replay.textContent = JSON.stringify(sim.checkpoint());
    sim.close();
  };
}

let close;
function stop() {
  close?.();
  close = undefined;
  button.textContent = 'Play';
}
button.addEventListener('click', () => {
  if (close) stop();
  else {
    close = play();
    button.textContent = 'Close';
  }
});
window.addEventListener('pagehide', stop);
button.disabled = false;
