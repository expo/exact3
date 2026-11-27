import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { compare, explore } from './recovery-comparison.mjs';
import { events } from './recovery-model.mjs';
import { emitted } from './lifecycle-instrument.mjs';

const sources = Object.fromEntries(await Promise.all(['worker', 'assets', 'refusal'].map(async name => [name, await readFile(`game/web/${name}.mjs`, 'utf8')])));
for (const assets of [false, true]) for (const held of [false, true]) {
  test(`source whole recovery words through length five: held=${held} assets=${assets}`, async () => {
    console.log(JSON.stringify({ source: true, held, assets, alphabet: events.length, ...await explore(sources, held, assets) }));
  }, 60000);
  test(`emitted whole recovery words through length five: held=${held} assets=${assets}`, async () => {
    const bundle = await emitted(assets ? 'game/fixtures/easel/web/dist' : 'game/web/dist');
    console.log(JSON.stringify({ emitted: true, held, assets, alphabet: events.length, ...await explore({ ...sources, bundle }, held, assets) }));
  }, 60000);
}

test('fixed-seed recovery sequences of two hundred events agree with the model', async () => {
  for (const shipped of [false, true]) {
    let seed = 0x6d2b79f5, count = 0;
    for (const assets of [false, true]) {
      const bundle = shipped ? await emitted(assets ? 'game/fixtures/easel/web/dist' : 'game/web/dist') : undefined;
      for (const held of [false, true]) for (let n = 0; n < 64; n++) {
        const sequence = Array.from({ length: 200 }, (_, i) => {
          seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5;
          // Keep most runs open long enough to exercise repeated recovery and reset.
          return events[(seed >>> 0) % (n % 8 === 0 || i >= 190 ? events.length : events.length - 1)];
        });
        await compare({ ...sources, bundle }, held, assets, sequence); count++;
      }
    }
    console.log(JSON.stringify({ shipped, seed: '6d2b79f5', randomSequences: count, randomEvents: count * 200 }));
  }
}, 60000);

test('idle loss work is zero and one requested frame costs one recovery at two sizes', async () => {
  for (const assets of [false, true]) for (const resized of [false, true]) for (const size of [8, 64]) {
    // The model requires zero recovery/upload/draw work for every idle loss,
    // then one recovery, one draw and, with assets, one upload for the request.
    await compare({ ...sources, resized }, true, assets, [...Array(size).fill('loss'), 'request-draw', 'recover-ok', ...(assets ? ['upload-ok'] : []), 'present-ok', ...Array(size).fill('frame')]);
    console.log(JSON.stringify({ assets, resized, idleLosses: size, laterTurns: size, recoveries: 1, frames: 1, uploads: Number(assets) }));
  }
}, 60000);

const exhausted = ['loss', ...Array(4).fill(['recover-ok', 'upload-ok', 'frame', 'present-lost']).flat()];
const seeds = [
  ['latch removed', s => s.replace('++losses >= 5', '++losses === 5').replace('losses >= 5 || ', '').replace('failed = true; stopCallback();', 'stopCallback();'), true,
    ['loss', 'go-live', ...Array(4).fill('recover-reject'), 'go-live']],
  ['idle recoveries counted', s => s.replace(' || (held && !repaint)', ''), true, ['loss']],
  ['recovery while suspended', s => s.replace('!recovering || suspended ||', '!recovering ||'), false, ['suspend', 'loss']],
  ['reset at recovery instead of presentation', s => s.replace('repaint = false; losses = 0;', 'repaint = false;').replace('current(); recovering = false;', 'current(); losses = 0; recovering = false;'), false, exhausted],
  ['second fatal report', s => s.replace("postMessage(record('failure', { error: String(error) }));", "postMessage(record('failure', { error: String(error) })); postMessage(record('failure', { error: String(error) }));"), false, exhausted],
  ['rejected acquisition ignored', s => s.replace('enqueue(recover); return;', 'throw error;'), true, ['loss', 'go-live', 'recover-reject']],
  ['rejected acquisition retried with nothing wanted', s => s.replace(' || (held && !repaint)', ''), false, ['loss', 'hold', 'recover-reject']],
  ['loss during recovery counted twice', s => s.replace('const request = () => ask(options.allowFallback)', 'const request = () => (device.lost().then(retry), ask(options.allowFallback))'), false, ['loss', 'loss', ...Array(4).fill('recover-reject')]],
  ['recovery reschedule removed', s => s.replace('watchLoss(); wake();', 'watchLoss();'), false, ['loss', 'recover-ok', 'upload-ok']],
];
for (const [name, mutate, held, sequence] of seeds) test(`the comparison refuses ${name}`, async () => {
  const worker = mutate(sources.worker); assert.notEqual(worker, sources.worker, name);
  for (const assets of [false, true]) {
    await compare(sources, held, assets, sequence);
    let refusal;
    try { await compare({ ...sources, worker }, held, assets, sequence); }
    catch (error) { assert(error instanceof assert.AssertionError); refusal = error.message; }
    assert(refusal, `comparison must refuse ${name}, assets=${assets}`);
    console.log(JSON.stringify({ seed: name, assets, refusal: refusal.split('\n')[0] }));
  }
}, 60000);

test('the comparison refuses uploading to a replacement already lost', async () => {
  const word = ['loss', 'recover-lost', 'recover-lost'];
  await compare(sources, false, true, word);
  const assets = sources.assets.replace('if (lost) continue;', '');
  assert.notEqual(assets, sources.assets);
  await assert.rejects(compare({ ...sources, assets }, false, true, word), error => error instanceof assert.AssertionError && error.message.includes(word.join(' ')));
  console.log(JSON.stringify({ seed: 'upload to a lost replacement', refusal: word.join(' ') }));
});

// Four replacements lost before presentation, then suspension hides the fifth
// loss. Resuming must exhaust the same budget and report the fatal failure once.
test('the suspended fifth loss reports one fatal on resume, source and emitted', async () => {
  for (const shipped of [false, true]) for (const assets of [false, true]) {
    const bundle = shipped ? await emitted(assets ? 'game/fixtures/easel/web/dist' : 'game/web/dist') : undefined;
    const word = [...Array(4).fill(['loss', 'recover-ok', ...(assets ? ['upload-ok'] : [])]).flat(), 'suspend', 'loss', 'resume'];
    const state = await compare({ ...sources, bundle }, false, assets, word);
    assert(state.dead, 'the fifth loss is fatal on resume');
  }
}, 60000);
