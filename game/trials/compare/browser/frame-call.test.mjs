import assert from 'node:assert/strict';
import { test, expect } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { timedFrame } from './frame-call.mjs';

const ring = await readFile(new URL('../../../../gpu/ring/ring.mjs', import.meta.url), 'utf8');

function frameBlock(source) {
  const match = source.match(/this\.#live\(\);if\(this\.#dead\)fail\([^\n]*?\);\s*([\s\S]*?)\s*const bytes=new Uint8Array\(memory\.buffer,output\(pointer\)/);
  assert(match, 'the frame block must extend through its refusal');
  return match[1];
}

const refusal = new Error('frame refused'), fallback = new Error('encoder failed');
function run(block, status, hasRefusal) {
  let now = 40;
  const calls = [], clock = [], scope = {};
  const performance = { now() { clock.push(now); return now; } };
  const frame = (...args) => { calls.push(args); now += 0.625; return status; };
  const refused = () => { calls.push('refused'); now += 9; return refusal; };
  const fail = message => { calls.push(message); throw fallback; };
  const draw = new Function('pointer', 'view', 'phase', 'frame', 'refused', 'fail', 'performance', 'globalThis', block);
  let thrown;
  try { draw(17, 3, 0.25, frame, hasRefusal ? refused : undefined, fail, performance, scope); }
  catch (error) { thrown = error; }
  return { calls, thrown, clock, micros: scope.frameMicros };
}

function check(timed) {
  for (const [status, hasRefusal] of [[0, true], [7, true], [7, false]]) {
    const reference = run(frameBlock(ring), status, hasRefusal);
    const actual = run(timed, status, hasRefusal);
    assert.deepEqual(actual.calls.filter(Array.isArray), [[17, 3, 0.25]], 'one frame call with its arguments');
    assert.deepEqual(actual.calls, reference.calls, 'frame arguments, call count and refusal path');
    if (status === 0) assert.deepEqual(actual.calls, [[17, 3, 0.25]], 'no refusal on success');
    assert.equal(reference.thrown, status === 0 ? undefined : hasRefusal ? refusal : fallback);
    assert.equal(actual.thrown, reference.thrown, 'same thrown refusal');
    assert.equal(actual.micros, 625, 'frame duration in microseconds');
    assert.deepEqual(actual.clock, [40, 40.625], 'clock reads bracket the frame');
  }
}

const timed = frameBlock(timedFrame(ring));
const duration = 'globalThis.frameMicros=(performance.now()-t)*1000;';
test("the clock brackets the ring's frame call on success and refusal", () => check(timed));

test('the frame check refuses constant timing, an unconditional refusal and late timing', () => {
  for (const [seed, reason] of [
    [timed.replace(duration, 'globalThis.frameMicros=0;'), /frame duration/],
    [timed.replace('if(frameStatus!==0)', ''), /refusal path/],
    [timed.replace(duration, '') + duration, /frame duration/],
  ]) {
    assert.notEqual(seed, timed);
    assert.throws(() => check(seed), reason);
  }
});

test('a ring that makes the call another way, or twice, is refused by name', () => {
  expect(() => timedFrame(ring.replace('frame(pointer,view,phase)', 'frame(pointer,view)'))).toThrow('calls the encoder for a frame once');
  expect(() => timedFrame(ring + ring)).toThrow('calls the encoder for a frame once');
});
