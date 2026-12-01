import { test } from 'bun:test';
import assert from 'node:assert/strict';
import { perFrame } from './reading.mjs';

function window(ms, renderer, gpu, worker) {
  const usage = (factor, cpu, time) => ({
    ins: factor * 10, cycles: factor * 20, cpu, threads: { worker: [time] }
  });
  return {
    ms, count: 2,
    begin: { 2: usage(100, 100, 100), 3: usage(200, 200, 200) },
    end: { 2: usage(100 + renderer, 100 + renderer, 100 + worker), 3: usage(200 + gpu, 200 + gpu, 200) }
  };
}

test('the two process deltas subtract resting rates before summing a frame', () => {
  const sample = { draw: window(200, 40, 30, 12000), rest: window(100, 5, 8, 1000), pids: [2, 3], thread: 'worker', tb: 10 };
  function check(row) {
    assert.deepEqual(perFrame(row), {
      renderer: { instructions: 150, cycles: 300, us: 0.15 },
      gpu: { instructions: 70, cycles: 140, us: 0.07 },
      sum: { instructions: 220, cycles: 440, us: 0.22 },
      workerUs: 5
    }, 'rest-adjusted frame');
  }
  check(sample);
  assert.throws(() => check({ ...sample, rest: { ...sample.rest, ms: sample.draw.ms } }), /rest-adjusted frame/);
  assert.throws(() => check({ ...sample, pids: [2, 2] }), /distinct renderer and GPU/);
  assert.throws(() => check({ ...sample, tb: 1 }), /rest-adjusted frame/);
});

test('missing counters, stopped clocks and incomplete windows refuse a reading', () => {
  const sample = { draw: window(200, 40, 30, 12000), rest: window(100, 5, 8, 1000), pids: [2, 3], thread: 'worker', tb: 10 };
  function refuses(change, cause) {
    const seed = structuredClone(sample);
    change(seed);
    assert.throws(() => perFrame(seed), cause);
  }
  for (const pid of sample.pids) for (const field of ['ins', 'cycles', 'cpu']) {
    refuses(s => { s.draw.end[pid][field] = s.draw.begin[pid][field] = 0; }, /did not advance/);
    refuses(s => { s.draw.end[pid][field] = s.draw.begin[pid][field]; }, /did not advance/);
    refuses(s => { delete s.rest.begin[pid][field]; }, /missing or invalid/);
  }
  for (const key of ['draw', 'rest']) {
    for (const ms of [0, -1, Infinity, NaN]) refuses(s => { s[key].ms = ms; }, /duration/);
    for (const count of [0, 1.5, Infinity]) refuses(s => { s[key].count = count; }, /count/);
    for (const side of ['begin', 'end']) {
      refuses(s => { delete s[key][side]; }, /missing.*process/);
      refuses(s => { delete s[key][side][3]; }, /missing.*process 3/);
      refuses(s => { delete s[key][side][2].threads.worker; }, /worker/);
      refuses(s => { delete s[key][side][3].threads; }, /thread snapshot/);
      refuses(s => { s[key][side][2].threads.other = []; }, /thread snapshot/);
    }
  }
  refuses(s => { s.rest.end[2].ins = 0; }, /went backwards/);
  refuses(s => { s.tb = Infinity; }, /timebase/);
});
