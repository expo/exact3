import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { devicePage, pointer } from './device-harness.mjs';
import { gameWorker, turns } from './lifecycle-cases.mjs';

const refusalSource = await readFile('game/web/refusal.mjs', 'utf8');
const alphabet = ['press', 'grab', 'grant', 'refuse', 'loss', 'up', 'cancel', 'pause', 'play',
  'future', 'zero', 'tick', 'hide', 'show', 'load paused', 'load playing', 'fatal', 'module', 'close'];
const initial = () => ({ pressed:false, request:false, eligible:false, locked:false, paused:false,
  future:false, hidden:false, ended:false, closed:false, requests:0 });
const wants = s => !s.paused && !s.hidden && !s.ended;

// A browser can settle only its pending request. A release needs a down, a loss a lock.
// A held or running clock may load either save. Rewind has no page control.
function enabled(s, e) {
  if (e === 'grant' || e === 'refuse') return s.request;
  if (e === 'close') return !s.closed;
  if (s.ended) return false;
  if (e === 'press') return !s.pressed && !s.hidden;
  if (e === 'up' || e === 'cancel') return s.pressed;
  if (e === 'loss') return s.locked;
  if (e === 'hide' || e === 'show') return s.hidden === (e === 'show');
  if (e === 'tick' || e === 'zero') return !s.hidden;
  return true;
}
function step(s, e) {
  if (e === 'grab' && wants(s) && !s.request && !s.locked) {
    s.request = s.eligible = true;
    s.requests++;
  }
  if (e === 'grant' || e === 'refuse') {
    s.locked = e === 'grant' && s.eligible;
    s.request = false;
  }
  if (e === 'press') s.pressed = true;
  if (['up','cancel','hide','close','fatal','module'].includes(e)) s.pressed = false;
  if (e === 'hide' || e === 'show') s.hidden = e === 'hide';
  if (e === 'future') s.future = true;
  if (e === 'pause' || e === 'play') s.paused = e === 'pause';
  if (e === 'tick' && !s.paused && s.future) { s.paused = true; s.future = false; }
  if (e.startsWith('load')) { s.paused = e === 'load paused'; s.future = s.locked = s.eligible = false; }
  if (e === 'loss') s.locked = false;
  if (e === 'close') s.closed = true;
  if (['close','fatal','module'].includes(e)) s.ended = true;
  if (!wants(s)) s.locked = s.eligible = false;
}

// The doubles supply DOM lock completions and the Wasm world's pause bit.
// Both generated modules run through their normal message queues.
async function walk(word, held, seed = {}) {
  let paused = false, future = false, requests = 0, owed = false;
  let epoch=0, focused = true, granted = false, motion = 0, liveTicks = 1;
  const applyTick = () => { if (!paused && future) { paused = true; future = granted = false; } };
  const delivered = [];
  const page = await devicePage({pointerLock:true, held,
    mutate: source => (seed.host?.(source) ?? source).replace('// Test control seam.', "input: kind => request('input', {kind, at: performance.now()}),"),
    connect: (built, receive) => gameWorker(seed.worker?.(built['./worker.mjs']) ?? built['./worker.mjs'], {
      refusalSource, receive, wasm: (memory, out) => ({
        devices_epoch: () => epoch, devices_wants: () => +!paused,
        devices_pointer(_, x, y, left, top, phase) { delivered.push(phase); return 0; },
        devices_focus(_, on) { focused = !!on; if (!on) { granted = false; delivered.push('focus loss'); } return 0; },
        devices_lock(_, on) { granted = !!on && focused && !paused; return 0; },
        devices_motion() { if (granted) motion++; return 0; },
        load() { epoch++; paused = !!new Uint8Array(memory.buffer)[8192]; future = granted = false; return 0; },
        input() {
          const [value] = new Uint8Array(memory.buffer, 8192, 1);
          if (value === 2) future = true; else paused = !!value;
          if (paused) granted = false;
          return 0;
        },
        advance(_, n) { if (n) applyTick(); return 0; },
        live() { if (liveTicks) applyTick(); out(new Uint8Array([0,0,0,0,0,liveTicks,0,0,0])); return 0; },
      }),
    }),
  });
  page.worker.port.env.encode = value => Uint8Array.of(value.kind?.[0] ?? 0);
  page.canvas.requestPointerLock = () => { requests++; };
  const s = initial(), path = [];
  for (const e of word) {
    path.push(e);
    const label = path.join(' → '), wasDown = s.pressed, wasLocked = s.locked;
    const from = delivered.length;
    const possible = enabled(s, e);
    if (possible || e === 'close' || e === 'grab' || e === 'up' || e === 'cancel') switch (e) {
      case 'press': case 'up': case 'cancel':
        page.canvas.dispatch({press:'pointerdown',up:'pointerup',cancel:'pointercancel'}[e], pointer(1, +(e === 'press'))); break;
      case 'grab': page.game.grabPointer(); break;
      case 'grant': page.doc.pointerLockElement = page.canvas; page.doc.dispatch('pointerlockchange'); break;
      case 'refuse': page.doc.dispatch('pointerlockerror'); break;
      case 'loss': page.doc.exitPointerLock(); break;
      case 'hide': case 'show': page.doc.hidden = e === 'hide'; page.doc.dispatch('visibilitychange'); break;
      case 'pause': case 'play': case 'future': await page.game.input({name:'Arguments', 0:{pause:1,play:0,future:2}[e]}); break;
      case 'zero': case 'tick':
        if (held) await page.game.advance(+(e === 'tick'));
        else { liveTicks = +(e === 'tick'); page.worker.port.frame(); }
        break;
      case 'load paused': case 'load playing': await page.game.load([+(e === 'load paused')]); break;
      case 'fatal': page.worker.onerror({message:'worker failed', preventDefault() {}}); break;
      case 'module': page.worker.onmessage({data:{type:'failure',error:'module failed'}}); break;
      case 'close':
        try { await page.game.close(); } catch (error) { assert.fail('law 5: ' + label + ': ' + error.message); }
        assert(page.worker.terminated, 'law 5: ' + label); break;
    }
    await turns();
    if (possible) step(s, e);
    if (e.startsWith('load')) owed = false;
    assert.equal(requests, s.requests, 'law 2: ' + label);
    assert.equal(page.doc.pointerLockElement === page.canvas, s.locked, 'law ' + (e === 'grant' ? 2 : 1) + ': ' + label);
    const previous = motion;
    page.canvas.dispatch('mousemove', {movementX:1, movementY:0});
    await turns();
    assert.equal(motion - previous, +s.locked, 'law 3 motion admission: ' + label);
    let down = false;
    for (const phase of delivered.slice(from)) {
      if (phase === 'focus loss') { owed = false; continue; }
      if (phase === 0) { assert(!owed, 'law 4 duplicate down: ' + label); owed = down = true; }
      if (phase >= 2) { assert(owed, 'law 4 unmatched end: ' + label); owed = false; }
    }
    if (possible && e === 'press' && !wasDown) assert.equal(down, !wasLocked, 'law 4 missing down: ' + label);
    if (e === 'fatal' || e === 'module') owed = false; // Its recipient has died.
    if (!s.pressed) assert(!owed, 'law 4 stranded contact: ' + label);
  }
}

const named = {
  'a fresh grant after showing admits motion': ['hide','show','grab','grant'],
  'close cancels an open contact': ['press','close'],
  'a grant during a press ends the absolute contact': ['press','grab','grant','up'],
  'a load replaces the playing world and its grant': ['grab','grant','load playing'],
  'a withdrawn request cannot be granted after showing again': ['grab','hide','show','grant'],
  'a paused load prevents new requests': ['load paused','grab'],
  'a paused load withdraws capture without a tick': ['grab','grant','load paused'],
  'a refused grab during a press ends its contact': ['press','grab','refuse','up'],
  'a suspended request is returned after close': ['grab','hide','close','grant'],
  'close completes after worker failure': ['fatal','close'],
  'a future pause withdraws capture on the consuming turn': ['grab','grant','future','tick'],
};
for (const [name, word] of Object.entries(named)) test(name, async () => {
  for (const held of [true,false]) await walk(word, held);
});

// Traverse the complete alphabet. A browser completion with no request and a
// tick while hidden have no effect. Public grab and close are callable after end.
for (const held of [true,false]) for (const first of alphabet) {
  test(`capture words through length four: ${held ? 'held' : 'live'} ${first}`, async () => {
    let words = 0;
    const shortest = new Map();
    async function visit(prefix) {
      try { await walk(prefix, held); }
      catch (error) {
        if (!(error instanceof assert.AssertionError) || !error.message.startsWith('law ')) throw error;
        const law = error.message.split(':')[0], previous = shortest.get(law);
        if (!previous || prefix.length < previous.length) shortest.set(law, prefix);
      }
      words++;
      if (prefix.length < 4) for (const event of alphabet) await visit([...prefix,event]);
    }
    await visit([first]);
    assert.equal(words, 1 + alphabet.length + alphabet.length ** 2 + alphabet.length ** 3);
    console.log(JSON.stringify({held, first, words, shortest:Object.fromEntries(shortest)}));
    assert.equal(shortest.size, 0);
  }, 60000);
}

// Undo one transition at its real boundary. Each witness must fail its own law.
for (const [name, side, before, after, word, law] of [
  ['demand omitted after load', 'worker', "pointerWanted(true);", "", named['a paused load withdraws capture without a tick'], 1],
  ['pending listener retired at teardown', 'host', 'if (!requesting && abort.signal.aborted)', 'if (abort.signal.aborted)', named['a suspended request is returned after close'], 2],
  ['refusal forgets the contact', 'host', 'const refused = () => {', 'const refused = () => { owner = null;', named['a refused grab during a press ends its contact'], 4],
  ['focus omitted at a new grant', 'worker', "if (event[0]) { wasm.stamp?.(pointer, at); invoke('devices_focus', 1); }", '', named['a fresh grant after showing admits motion'], 3],
  ['close leaves the absolute contact down', 'host', "endContact(); settle('end')", "settle('end')", named['close cancels an open contact'], 4],
  ['stop rejected after failure', 'host', "type === 'stop' ? resolve()", "type === 'stop' ? reject(Error('stop'))", named['close completes after worker failure'], 5],
]) test('capture model refuses ' + name, async () => {
  const mutate = source => { assert(source.includes(before)); return source.replace(before, after); };
  await assert.rejects(walk(word, true, {[side]:mutate}), new RegExp('law ' + law));
});
