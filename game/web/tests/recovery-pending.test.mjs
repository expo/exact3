import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';
import { compare } from './recovery-comparison.mjs';
import { events } from './recovery-model.mjs';
import { emitted } from './lifecycle-instrument.mjs';
const sources = Object.fromEntries(await Promise.all(['worker', 'assets', 'refusal'].map(async name => [name, await readFile(`game/web/${name}.mjs`, 'utf8')])));

test('acquisition refusals release queued controls and exhaust the shared budget', async () => {
  for (const shipped of [false, true]) {
    let sequences = 0, replayedEvents = 0;
    for (const assets of [false, true]) {
      const bundle = shipped ? await emitted(assets ? 'game/fixtures/easel/web/dist' : 'game/web/dist') : undefined;
      for (const rejection of ['reject', 'absent']) for (const held of [false, true]) {
        for (const start of [['loss', 'go-live'], ['suspend', 'loss', 'go-live', 'resume']]) {
          for (const control of [[], ['hold'], ['suspend']]) {
            const word = [...start, ...control, ...Array(5).fill('recover-reject'), 'go-live', 'resume', 'recover-ok', 'upload-ok', 'frame', 'present-ok'];
            await compare({ ...sources, bundle, rejection }, held, assets, word);
            sequences++; replayedEvents += word.length;
          }
        }
      }
    }
    console.log(JSON.stringify({ shipped, acquisitionWords: sequences, replayedEvents, shared: false }));
  }
}, 60000);

test('every event can arrive between an operation and each of its completions', async () => {
  for (const shipped of [false, true]) {
    let sequences = 0, replayedEvents = 0;
    for (const assets of [false, true]) for (const held of [false, true]) {
      const bundle = shipped ? await emitted(assets ? 'game/fixtures/easel/web/dist' : 'game/web/dist') : undefined;
      const prefixes = [
        [['loss', 'request-draw'], ['recover-ok', 'recover-reject', 'recover-lost']],
        [['request-draw'], ['present-ok', 'present-lost']],
        ...(assets ? [[['loss', 'request-draw', 'recover-ok'], ['upload-ok', 'upload-lost']]] : []),
      ];
      for (const [prefix, outcomes] of prefixes) for (const event of events) for (const outcome of outcomes) {
        const word = [...prefix, event, outcome, 'recover-ok', 'upload-ok', 'frame', 'present-ok'];
        await compare({ ...sources, bundle }, held, assets, word);
        sequences++; replayedEvents += word.length;
      }
    }
    console.log(JSON.stringify({ shipped, interleavedWords: sequences, replayedEvents, shared: false }));
  }
}, 60000);
