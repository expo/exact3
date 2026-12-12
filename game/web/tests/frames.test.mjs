import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { compile, gameWorker, turns } from './lifecycle-cases.mjs';
import { protocolOf } from '../build.mjs';

const read = file => readFile('game/web/' + file, 'utf8');
const source = await read('worker.mjs'), refusalSource = await read('refusal.mjs');
const table = JSON.parse(await read('messages.json'));
const record = compile(await read('record.mjs'), { messages: protocolOf(table, ['development']) }, 'record');
const picture = submission => ({ submission, body: { name: 'Presentation' } });
const pass = (submission, pass, nanos) => ({ submission, body: { name: 'PassTime', pass, nanos } });

async function check(worker) {
  let now = 0, batch = [];
  const h = gameWorker(worker, { refusalSource, env: { MARKS: true, performance: { now: () => now, mark() {} } } });
  h.device.pending = () => batch.length > 0;
  h.device.poll = () => batch.splice(0);
  const reports = () => h.messages.filter(m => m.type === 'frameStats').map(m => record(m.type, m).value);
  const tick = async (at, ...replies) => { now = at; batch = replies; h.frame(); await turns(); };
  const request = async (type, value) => {
    const id = h.send(type, { value });
    await turns();
    assert.equal(h.reply(id)?.error, '');
  };
  await h.start();
  await tick(0, picture(1n));
  await tick(500, picture(2n));
  assert.deepEqual(reports(), []);
  await request('watchFrames', true);
  await tick(510, picture(3n));
  await tick(610, picture(4n));
  await tick(700, { body: { name: 'Committed' } });
  await tick(810, pass(4n, 0, 1000000n), pass(4n, 1, 2000000n), picture(5n));
  assert.deepEqual(reports(), []);
  await tick(1010, pass(5n, 0, null), picture(6n));
  assert.equal(reports().length, 1);
  const [sample] = reports();
  assert.deepEqual(sample.intervals, [100, 200, 200]);
  assert.equal(sample.frames, 3);
  assert.equal(sample.fps, 6);
  assert.deepEqual(sample.passes, { 0: 1, 1: 2 });
  assert.equal(sample.gpuMs, 3);
  assert.equal(sample.gpuFrames, 1);
  await request('suspend', true);
  await request('suspend', false);
  await tick(5000, picture(7n));
  assert.equal(reports().length, 1);
  await tick(5500, picture(8n));
  assert.equal(reports()[1].gpuMs, null);
  await request('watchFrames', false);
  await tick(6000, picture(9n));
  await tick(6500, picture(10n));
  assert.equal(reports().length, 2);
  await h.stop();
}

test('development reports only worker pictures and joins late GPU replies by submission', async () => {
  const meter = await read('../dev/frames.mjs');
  await check(meter + source);
  for (const [from, to] of [["'Presentation'", "'Committed'"], ['1e6', '1e3'], ['meter?.reset()', 'undefined']]) {
    const seeded = (meter + source).replace(from, to);
    assert.notEqual(seeded, meter + source);
    await assert.rejects(check(seeded), assert.AssertionError);
  }
  assert(!Object.hasOwn(protocolOf(table), 'frameStats'));
  assert(!Object.hasOwn(protocolOf(table), 'watchFrames'));
});

test('the host forwards reports only to its current development listener', async () => {
  const source = (await read('host.mjs')).replace('PAGE_KEYS_SETUP', 'const keys = {};');
  for (const development of [true, false]) {
    let worker;
    const requests = [];
    class Worker {
      constructor() { worker = this; }
      postMessage(data) {
        requests.push(structuredClone(data));
        queueMicrotask(() => this.onmessage({ data: { type: 'reply', id: data.id, result: {}, error: '' } }));
      }
      terminate() {}
    }
    const env = {
      MARKS: development, BRIDGE: false, LOOKS: false, SOUND: false, GAMEPAD: false, ASSETS: false, EMBED: false,
      Worker, performance, navigator: {}, window: new EventTarget(), document: Object.assign(new EventTarget(), { querySelector: () => null }),
      record: (type, data) => ({ type, ...data }), devicePixelRatio: 1, matchMedia: () => new EventTarget(),
      ResizeObserver: class { observe() {} disconnect() {} },
    };
    const canvas = Object.assign(new EventTarget(), { getBoundingClientRect: () => ({ width: 100, height: 50 }), transferControlToOffscreen: () => ({}) });
    const game = await compile(source, env, 'open')(canvas);
    if (development) {
      assert.throws(() => game.onFrame(true), /fix: pass a function or null/);
      const samples = [];
      const report = () => worker.onmessage({ data: record('frameStats', { value: { fps: 15 } }) });
      await game.onFrame(sample => samples.push(sample));
      report();
      await game.onFrame(null);
      report();
      assert.deepEqual(samples, [{ fps: 15 }]);
      assert.deepEqual(requests.filter(m => m.type === 'watchFrames').map(m => m.value), [true, false]);
    } else assert.equal(game.onFrame, undefined);
    await game.close();
  }
});
