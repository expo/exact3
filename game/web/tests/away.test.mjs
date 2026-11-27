import assert from 'node:assert/strict';
import { test } from 'bun:test';
import { page, unpack } from '../store.mjs';
import { session, source } from './away-harness.mjs';
import { turns } from './lifecycle-cases.mjs';

test('the keeper captures queued worlds at capture time and persists each in one write', async () => {
  const blobs = new Map(), captures = [];
  let now = 1, finish;
  const storage = { get: async n => blobs.get(n), drop: async n => blobs.delete(n), close() {},
    async put(n, bytes) { if (finish) await finish; blobs.set(n, bytes); } };
  const keeper = await page({}, { save: 'world', settings: 'settings' }, storage);
  const controls = keeper.controls({ request: async () => { captures.push(now); return { bytes: [now], wall: now }; }, held: new Set(), contacts: new Map() });
  let release; finish = new Promise(r => { release = r; });
  const first = controls.keep(); await turns();
  now = 2; const second = controls.keep(); await turns();
  now = 3; release(); finish = null; await first; await second;
  assert.deepEqual(captures, [1, 3]);
  assert.deepEqual(unpack(blobs.get('world')).resume.wall, 3);
  assert.deepEqual([...unpack(blobs.get('world')).save], [3]);
});

// Work is exactly ceil(span / most) input admissions at two eightfold sizes.
async function cost(worker = source) {
  for (const span of [16, 128]) {
    const s = session({ worker });
    try {
      await s.start(); await s.frame(); s.visible(false); await turns(); s.clock(span); s.visible(true); await turns(); await s.frame();
      assert.equal(s.world().length, span / 2, 'one message per declared span');
      assert.equal(s.world().reduce((a, b) => a + b, 0), span);
    } finally { await s.close(); }
  }
}
test('away work is one input per declared span at eightfold sizes', () => cost());
test('excess away admissions are refused by the same counted check', async () => {
  await assert.rejects(cost(source.replace('now - wall, away.most', 'now - wall, away.most / 2')), /one message per declared span/);
});

async function pausedFrames(worker = source) {
  const s = session({ worker });
  try {
    await s.start(); await s.frame();
    assert.equal(s.frames.size, 1, 'an attended paused world keeps a frame scheduled');
    for (const now of [5, 9]) { s.clock(now); await s.frame(); assert.equal((await s.request('save')).wall, now); }
    s.visible(false); await turns(); assert.equal(s.frames.size, 0);
    s.clock(17); s.visible(true); await turns(); await s.frame();
    assert.deepEqual(s.world(), [2, 2, 2, 2], 'only the hidden interval is told');
  } finally { await s.close(); }
}
test('visible paused frames attend to time without a tick', () => pausedFrames());
test('dropping the paused attention callback is refused', async () => {
  await assert.rejects(pausedFrames(source.replace('(away || !held || repaint)', '(!held || repaint)')), /keeps a frame scheduled/);
});
