import assert from 'node:assert/strict';
import { test } from 'bun:test';
import { pack } from '../store.mjs';
import { bytes, session, source, host } from './away-harness.mjs';
import { turns } from './lifecycle-cases.mjs';

const kept = resume => pack(bytes([]), resume);
export async function migration(options = {}) {
  const s = session({ saved: kept({ page: { at: 1 } }), now: 9, ...options });
  try {
    await s.start(); await s.frame(); assert.deepEqual(s.world(), [2, 2, 2, 2], 'legacy stamp tells the complete gap');
    const saving = s.request('keep'); await turns(); await s.complete('put'); await saving;
    const saved = s.unpack(s.saved()); assert.equal(saved.resume.wall, 9, 'the next keep holds wall');
    const next = session({ saved: s.saved(), now: 9, ...options });
    try { await next.start(); await next.frame(); assert.deepEqual(next.world(), [2, 2, 2, 2], 'migration tells only once'); } finally { await next.close(); }
  } finally { await s.close(); }
}
export async function startup(kind, options = {}) {
  const s = session({ saved: kept({ wall: 0 }), now: 1, ...options });
  try {
    await s.complete('module'); await s.complete('attach');
    assert.deepEqual(s.world(), [], 'nothing is told before the first frame completes');
    if (kind === 'hide') s.visible(false);
    if (kind === 'freeze') s.freeze();
    s.clock(9); await s.complete('present'); await s.opened;
    if (kind !== 'visible') {
      await s.frame();
      assert.deepEqual(s.world(), [], 'hidden startup preserves the gap');
      if (kind === 'freeze') s.thaw(); else s.visible(true);
      await turns();
    }
    await s.frame();
    assert.deepEqual(s.world(), [2, 2, 2, 2, 1], 'the whole load interval is told at wake');
    s.visible(true); await turns(); assert.equal(s.world().length, 5, 'one telling on wake');
  } finally { await s.close(); }
}
export async function manual(options = {}) {
  const s = session({ saved: kept({ wall: 0 }), ...options });
  try {
    await s.start(); await s.frame(); const saved = await s.request('save'); assert.equal(saved.wall, 0, 'public save carries the mark');
    s.visible(false); await turns(); s.clock(8); s.visible(true); await turns(); await s.frame();
    assert.deepEqual(s.world(), [2, 2, 2, 2]);
    await assert.rejects(s.request('load', saved.bytes), /fix:.*\{ bytes, wall \}/, 'bare worlds name the paired form');
    await assert.rejects(s.request('load', { bytes: [0], wall: 0 }));
    assert.equal((await s.request('save')).wall, 8, 'failed load keeps the installed mark');
    await s.request('load', saved); await s.frame();
    assert.deepEqual(s.world(), [2, 2, 2, 2], 'paired load tells from its own mark before wake');
    assert.equal((await s.request('save')).wall, 8);
  } finally { await s.close(); }
}
test('legacy page time migrates through startup and the real keeper', () => migration());
for (const kind of ['hide', 'freeze', 'visible']) test(`${kind} during startup preserves all time until wake`, () => startup(kind));
test('manual saves and loads carry a world and mark together', () => manual());

const seeds = [
  ['legacy mark omitted', migration, { worker: source.replace('saved?.wall ?? saved?.page?.at', 'saved?.wall') }],
  ['startup mark omitted', options => startup('visible', options), { worker: source.replace('wall = Number.isSafeInteger(mark) && mark >= 0 ? mark : Date.now()', 'wall = Date.now()') }],
  ['startup attends while hidden', options => startup('hide', options), { worker: source.replace('suspended = true; attending = true; device.hold(true);', 'suspended = !!options.hidden; attending = true; attend(); device.hold(held || suspended);') }],
  ['freeze unobserved', options => startup('freeze', options), { tracking: text => text.replace("listen(document, 'freeze', () => { frozen = true; visibility(); });", '') }],
  ['tell before arrival', options => startup('visible', options), { worker: source.replace('const sound = SOUND', 'waking = true; tellAway(); const sound = SOUND') }],
  ['unpaired public save', manual, { page: host.replace("request('save')/* PAGE_SAVE */", "request('save').then(saved => saved.bytes)/* PAGE_SAVE */") }],
  ['manual mark installed before load', manual, { worker: source.replace("put(Uint8Array.from(away ? data.bytes.bytes : data.bytes)); invoke('load'); if (away) { wall = data.bytes.wall;", "if (away) wall = data.bytes.wall; put(Uint8Array.from(away ? data.bytes.bytes : data.bytes)); invoke('load'); if (away) {") }],
];
for (const [name, check, options] of seeds) test(`the boundary check refuses ${name}`, async () => {
  assert(options.worker !== source || options.page !== host);
  await assert.rejects(check(options), error => error instanceof assert.AssertionError);
});

test('paired-load validation checks both fields before changing the world', async () => {
  const s = session();
  try {
    await s.start();
    for (const bytes of [null, {}, [-1], [256], [0.5]]) await assert.rejects(s.request('load', { bytes, wall: 0 }), /fix:.*\{ bytes, wall \}/);
    for (const wall of [undefined, null, -1, 0.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1, '0']) await assert.rejects(s.request('load', { bytes: [], wall }), /fix:.*\{ bytes, wall \}/);
    assert.deepEqual(await s.request('save'), { bytes: bytes([]), wall: 0 });
  } finally { await s.close(); }
});
test('a page without away keeps its public byte save and byte load', async () => {
  const s = session({ away: false });
  try {
    await s.start(); await s.frame(); assert.deepEqual(await s.request('save'), bytes([]));
    await s.request('load', bytes([7])); assert.deepEqual(await s.request('save'), bytes([7]));
  } finally { await s.close(); }
});
test('a freeze before the first startup await is retained', async () => {
  const s = session();
  try {
    s.freeze(); await s.complete('module'); s.clock(8); await s.complete('attach'); await s.complete('present');
    await s.opened; assert.deepEqual(s.world(), []); s.thaw(); await turns(); await s.frame(); assert.deepEqual(s.world(), [2, 2, 2, 2]);
  } finally { await s.close(); }
});

export async function recoveryWake({ outcome = 'reject', ...options } = {}) {
  const s = session({ live: true, most: 2000, delayArrival: true, ...options });
  const pending = label => {
    assert.deepEqual(s.world(), [], label + ': wake tells nothing yet');
    assert.equal(s.snapshot().wall, 0, label + ': wake preserves the mark');
    assert.equal(s.ticks.length, 0, label + ': wake precedes the first tick');
  };
  try {
    await s.start();
    const kept = s.request('keep'); await turns(); await s.complete('put'); await kept;
    s.visible(false); await turns(); s.lose(); await turns();
    s.clock(3000); s.visible(true); await turns(); pending('show');
    await s.complete('recover', outcome === 'before-frame' ? 'ok' : outcome); pending('first replacement ' + outcome);
    if (outcome === 'before-frame') { await s.complete('upload'); s.lose(); await turns(); pending('replacement lost before frame'); }
    s.clock(9000); await s.complete('recover'); pending('replacement before arrival');
    await s.complete('upload'); pending('replacement before frame');
    await s.frame();
    assert.deepEqual(s.world(), [2000, 2000, 2000, 2000, 1000], 'the recovery interval is included at wake');
    assert.equal(s.snapshot().wall, 9000, 'the completed wake owns its whole interval');
    assert.deepEqual(s.ticks, [s.world()], 'the first tick follows the complete telling');
    await s.frame(); s.visible(true); await turns();
    assert.equal(s.world().length, 5, 'the wake tells once');
    const saving = s.request('keep'); await turns(); await s.complete('put'); await saving;
    const saved = s.unpack(s.saved());
    assert.equal(saved.resume.wall, 9000, 'the next keep preserves the completed wake');
    assert.deepEqual(saved.save, Uint8Array.from(bytes(s.world())));
  } finally { await s.close(); }
}
for (const assets of [false, true]) for (const outcome of ['reject', 'lost', 'before-frame']) {
  test(`recovery wake waits through ${outcome}, assets=${assets}`, () => recoveryWake({ assets, outcome }));
}

for (const assets of [false, true]) test(`exhausted recovery leaves the last keep coherent, assets=${assets}`, async () => {
  const s = session({ live: true, assets, most: 2000 });
  try {
    await s.start(); const kept = s.request('keep'); await turns(); await s.complete('put'); await kept;
    s.visible(false); await turns(); s.lose(); await turns(); s.clock(3000); s.visible(true); await turns();
    for (let n = 0; n < 4; n++) { s.clock(3000 + n * 2000); await s.complete('recover', 'reject'); }
    assert.match(String(s.error()), /lost five times/);
    assert.deepEqual(s.world(), [], 'exhaustion never tells an unfinished wake');
    assert.equal(s.snapshot().wall, 0, 'exhaustion never attends');
    assert.equal(s.ticks.length, 0);
    assert.equal(s.unpack(s.saved()).resume.wall, 0);
    assert.deepEqual(s.unpack(s.saved()).save, Uint8Array.from(bytes([])));
    await assert.rejects(s.request('keep'), /stopped or failed/);
  } finally { await s.close(); }
});

for (const assets of [false, true]) for (const [name, before, after, refusal] of [
  ['telling at show', 'if (away && returning) waking = true;', 'if (away && returning) { waking = true; tellAway(); }', /show: wake tells nothing yet/],
  ['telling after a rejected acquisition', 'enqueue(recover); return;', 'tellAway(); enqueue(recover); return;', /first replacement reject: wake tells nothing yet/],
]) test(`wake check refuses ${name}, assets=${assets}`, async () => {
  const worker = source.replace(before, after); assert.notEqual(worker, source);
  await assert.rejects(recoveryWake({ worker, assets }), refusal);
  console.log(JSON.stringify({ seed: name, assets, refusal: String(refusal) }));
});

async function keeperFailure(options = {}) {
  const s = session({ keeperError: true, ...options });
  try { await assert.rejects(s.opened, /keeper unavailable/); assert.equal(s.aborted(), true, 'failed startup releases early listeners'); }
  finally { await s.close(); }
}
test('a keeper refusal removes visibility listeners registered before startup', () => keeperFailure());
test('leaving early listeners after a keeper refusal is rejected', async () => {
  await assert.rejects(keeperFailure({ tracking: text => text.replace('abort.abort(); worker.terminate(); throw error; }), keys', 'worker.terminate(); throw error; }), keys') }), /failed startup releases early listeners/);
});
