import assert from 'node:assert/strict';
import { gameWorker, turns } from './lifecycle-cases.mjs';
import { events, started, step, wanted } from './recovery-model.mjs';

// Only device/wasm boundaries are substituted. Source and emitted workers run
// their own queues and asset modules. No continuations are shared.
export async function driver(sources, held, assets) {
  class OffscreenCanvas {}
  const w = gameWorker(sources.worker, {
    refusalSource: sources.refusal, rest: false,
    flags: { ASSETS: assets }, modules: { './assets.mjs': sources.assets },
    bundle: sources.bundle, canvas: new OffscreenCanvas(),
    env: { OffscreenCanvas, pause: (_, value) => value },
  });
  await w.start(held);
  if (sources.resized) { w.send('resize', { facts: { width: 120, height: 100, ratio: 1 } }); await turns(); }
  w.delay();
  const counts = () => ({ recoveries: w.recovered(), frames: w.submits() - w.uploads(), uploads: w.uploads(),
    fatal: w.messages.filter(m => m.type === 'failure').length,
    refusals: w.messages.filter(m => m.type === 'reply' && m.error).length });
  return {
    snapshot: () => ({ scheduled: !!w.frames.size, pending: w.pending() }),
    async event(event) {
      const before = counts();
      if (event === 'loss') w.raw.destroy();
      if (event === 'suspend' || event === 'resume') w.send('suspend', { value: event === 'suspend' });
      if (event === 'request-draw') w.send('draw', { phase: 1 });
      if (event === 'hold' || event === 'go-live') w.send('clock', { value: event === 'hold' ? 'held' : 'live' });
      if (event === 'close') w.send('stop');
      if (event === 'frame') w.frame();
      const [kind, outcome] = event.split('-');
      if (['recover', 'upload', 'present'].includes(kind)) w.complete(kind, outcome === 'reject' ? sources.rejection ?? outcome : outcome);
      await turns(); await turns();
      const after = counts();
      return Object.fromEntries(Object.keys(before).map(k => [k, after[k] - before[k]]));
    },
    close: () => w.stop(),
  };
}

export async function compare(sources, held, assets, sequence) {
  const d = await driver(sources, held, assets);
  let state = started(held), fatal = 0;
  try {
    for (let i = 0; i < sequence.length; i++) {
      const event = sequence[i], expected = step(state, event, assets), actual = await d.event(event);
      const path = sequence.slice(0, i + 1).join(' '), context = `held=${held} assets=${assets}: ${path}`;
      assert.deepEqual(actual, expected.emits, context);
      fatal += actual.fatal;
      assert(fatal <= 1, `one fatal: ${context}`);
      const worker = d.snapshot();
      if (wanted(expected.state)) assert(worker.scheduled || worker.pending.length, `wanted frame has work: ${context}`);
      if (!expected.state.closed) assert.deepEqual(worker, { scheduled: expected.state.scheduled, pending: expected.state.operation ? [expected.state.operation] : [] }, `pending work: ${context}`);
      state = expected.state;
    }
    return state;
  } finally { await d.close(); }
}

// Every enabled word is restarted and run in full. External requests are always
// enabled; a completion is enabled only while its operation is pending.
export async function explore(sources, held, assets, depth = 5, prefix = []) {
  let sequences = 0, replayedEvents = 0;
  async function visit(word) {
    const state = await compare(sources, held, assets, word); sequences++; replayedEvents += word.length;
    if (word.length < depth) for (const event of events.filter(e => !e.includes('-') || ['request-draw', 'go-live'].includes(e) || e.startsWith(state.operation + '-'))) await visit([...word, event]);
  }
  await visit(prefix);
  return { sequences, replayedEvents, shared: false };
}
