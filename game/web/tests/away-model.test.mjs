import assert from 'node:assert/strict';
import { test } from 'bun:test';
import { pack, unpack } from '../store.mjs';
import { bytes, spans, session, source, store } from './away-harness.mjs';
import { turns } from './lifecycle-cases.mjs';

const alphabet = ['frame', 'hide', 'show', 'freeze', 'thaw', 'ask', 'capture', 'persist', 'refuse', 'reload', 'legacy', 'attach', 'present', 'save', 'load', 'advance', 'bare', 'forward', 'back', 'loss', 'recover-ok', 'recover-reject', 'recover-lost'];
const initial = () => ({ now: 0, hidden: false, frozen: false, suspended: false, ready: true, attached: true, presented: true, presenting: false, through: 0, attended: 0, ticks: [], told: [], saved: { wall: 0, told: [] }, manual: { wall: 0, told: [] }, asked: 0, capture: false, flight: null, lost: false, recovering: false, owed: false, repaint: false, failures: 0, dead: false, queue: [] });
const normalize = blob => { const saved = unpack(blob); return { wall: saved.resume.wall ?? saved.resume.page.at, told: spans(saved.save) }; };
const persisted = saved => pack(bytes(saved.told), saved.legacy ? { page: { at: saved.wall } } : { wall: saved.wall });
const edge = s => s.through;

// Conservation allocates elapsed time only at a usable turn. Continuous turns
// attend their interval; an interruption grants no attendance until that turn.
// Observed input must supply the remainder, including before every actual tick.
const sum = values => values.reduce((a, b) => a + b, 0);
function conservation(s, world, ticks, label) {
  assert.equal(sum(world) + s.attended, edge(s), label + ': conservation after event');
  assert(world.every(n => Number.isSafeInteger(n) && n > 0), label + ': positive, disjoint durations');
  assert.deepEqual(ticks.map(sum), s.ticks, label + ': conservation at every tick');
}
function reference(s, event, { live = false, assets = false } = {}, observed) {
  const settle = ticking => {
    // A backward clock retains the excess until wall time catches up.
    const end = Math.max(edge(s), s.now), gap = end - edge(s);
    if (!s.owed) s.attended += gap;
    s.through = end;
    // The model emits no input. It only reads what reached this real turn.
    s.told = [...(ticking ? observed.ticks[s.ticks.length] ?? [] : observed.world)];
    if (ticking) s.ticks.push(end - s.attended);
    s.owed = false;
  };
  const restore = saved => {
    s.through = saved.wall;
    s.told = [...saved.told]; s.attended = saved.wall - sum(saved.told); s.owed = true;
  };
  const capture = () => ({ wall: edge(s), told: [...s.told] });
  const recover = () => {
    if (s.dead || !s.lost || (s.ready ? s.suspended || !(live || s.repaint) : !s.attached || (s.presenting && !s.presented))) return;
    if (++s.failures === 5) s.dead = true;
    else s.recovering = true;
  };
  if (typeof event === 'object') s.now += event.forward;
  if (event === 'forward') s.now++;
  if (event === 'back') s.now = Math.max(0, s.now - 1);
  if (event === 'hide') s.hidden = true;
  if (event === 'show') s.hidden = false;
  if (event === 'freeze') s.frozen = true;
  if (event === 'thaw') s.frozen = false;
  if (['hide', 'show', 'freeze', 'thaw'].includes(event) && s.ready) s.queue.push({ suspend: s.hidden || s.frozen });
  if (event === 'loss' && !s.lost) { s.owed = true; s.lost = true; s.queue.push('recover'); }
  if (event.startsWith?.('recover-') && s.recovering) {
    s.lost = event !== 'recover-ok';
    if (event === 'recover-reject' && !s.ready) { s.dead = true; s.recovering = false; }
    else if (event === 'recover-lost' && (assets || !s.ready)) {
      if (++s.failures === 5) { s.dead = true; s.recovering = false; }
    } else {
      s.recovering = false;
      if (event !== 'recover-reject') s.repaint = true;
      if (s.lost) s.queue.push('recover');
    }
  }
  if (event === 'advance' && s.ready && !live) s.queue.push('advance');
  if (event === 'frame' && s.ready && !s.suspended && !s.lost && !s.dead) s.queue.push('frame');
  if (event === 'ask' && s.ready && !s.dead) { s.asked++; if (s.asked === 1) s.capture = true; }
  if (event === 'capture' && s.capture) { s.queue.push('capture'); s.capture = false; }
  if (['persist', 'refuse'].includes(event) && s.flight) {
    if (event === 'persist') s.saved = s.flight;
    s.flight = null; s.asked--; s.capture = s.asked > 0;
  }
  if (['save', 'load', 'bare'].includes(event) && s.ready) s.queue.push(event);
  if (event === 'close') { s.ready = false; s.asked = 0; s.capture = false; s.flight = null; s.queue = []; }
  if (['reload', 'legacy', 'reopen'].includes(event)) {
    if (event === 'legacy') s.saved = { wall: 0, told: [], legacy: true };
    if (event === 'reopen') s.hidden = false;
    restore(s.saved);
    s.frozen = false; s.suspended = true; s.ready = false; s.attached = false; s.presented = s.presenting = false;
    s.asked = 0; s.capture = false; s.flight = null; s.queue = [];
    s.lost = s.recovering = s.repaint = s.dead = false; s.owed = true; s.failures = 0; s.ticks = [];
  }
  if (event === 'attach') s.attached = true;
  if (event === 'present') s.presented = true;
  if (!s.ready && s.attached && !s.lost) s.presenting = true;
  if (!s.ready && s.attached && s.lost && !s.recovering) recover();
  if (!s.ready && !s.dead && s.attached && s.presented && !s.lost && !s.recovering) {
    s.ready = true; s.suspended = s.hidden || s.frozen; s.repaint = false; s.failures = 0;
  }
  while (!s.recovering && s.queue.length) {
    const next = s.queue.shift();
    if (s.dead) continue;
    if (typeof next === 'object') {
      const returning = s.suspended && !next.suspend;
      s.suspended = next.suspend;
      if (returning) s.owed = true;
      if (!s.suspended) {
        if (s.lost) recover();
      }
    }
    if (next === 'recover') recover();
    if (next === 'advance' && !s.suspended) {
      s.owed = true;
      if (s.lost) { s.repaint = true; recover(); s.queue.unshift('advance'); }
      else settle(true);
    }
    if (next === 'frame' && !s.suspended && !s.lost) {
      settle(live); s.failures = 0; s.repaint = false;
    }
    if (next === 'capture') s.flight = capture();
    if (next === 'save') s.manual = capture();
    if (next === 'load') {
      restore(s.manual);
    }
  }
}

async function walker(options = {}, blobs = new Map([['world', persisted(initial().saved)]])) {
  const expected = initial();
  let s = session({ blobs, ...options }), manual = { bytes: bytes([]), wall: 0 };
  const path = [], refusals = [];
  const refused = error => { if (!/session (?:closed|stopped)/.test(error.message)) refusals.push(error.message); };
  await s.start(); await s.frame(); s.ticks.length = 0; s.delayCapture();
  return {
    expected,
    async close() { await s?.close(); },
    async event(event) {
      path.push(event); expected.saved = normalize(blobs.get('world'));
      const ready = s?.ready();
      if (typeof event === 'object') s?.clock(expected.now + event.forward);
      if (event === 'loss') s?.lose();
      if (event.startsWith?.('recover-')) await s?.complete('recover', event.slice(8));
      if (event === 'forward' || event === 'back') s?.clock(event === 'forward' ? expected.now + 1 : Math.max(0, expected.now - 1));
      if (event === 'hide' || event === 'show') s?.visible(event === 'show');
      if (event === 'freeze') s?.freeze();
      if (event === 'thaw') s?.thaw();
      if (event === 'frame') await s?.frame();
      if (event === 'ask' && ready) s.request('keep').catch(() => {});
      if (event === 'capture') await s?.complete('capture');
      if (event === 'persist' || event === 'refuse') await s?.complete('put', event === 'persist');
      if (event === 'attach' || event === 'present') await s?.complete(event);
      if (event === 'advance' && ready && !options.live) s.request('advance', 1).catch(error => { if (!/session suspended/.test(error.message)) refused(error); });
      if (['save', 'load', 'bare'].includes(event) && ready) {
        s.delayCapture(false);
        if (event === 'save') s.request('save').then(value => { manual = value; }).catch(refused);
        if (event === 'load') s.request('load', manual).catch(refused);
        if (event === 'bare') s.request('load', manual.bytes).then(
          () => refusals.push('a byte-only load was accepted'),
          error => { if (!/fix:.*\{ bytes, wall \}|session (?:closed|stopped)/.test(error.message)) refusals.push(error.message); },
        );
        s.delayCapture();
      }
      if (event === 'close') { await s.close(); s = null; }
      if (['reload', 'legacy', 'reopen'].includes(event)) {
        if (event === 'legacy') blobs.set('world', persisted({ wall: 0, told: [], legacy: true }));
        await s?.close(); s = session({ blobs, now: expected.now, hidden: event === 'reopen' ? false : expected.hidden, ...options });
        await s.complete('module'); s.delayCapture();
      }
      await turns(); reference(expected, event, options, { world: s?.world() ?? [], ticks: s?.ticks ?? [] });
      this.check();
    },
    check(shared = false) {
      const prefix = JSON.stringify(path);
      if (s) conservation(expected, s.world(), s.ticks, prefix);
      if (options.conservationOnly) return;
      assert.deepEqual(refusals, [], prefix + ': manual load refusal');
      const saved = normalize(blobs.get('world'));
      if (shared) expected.saved = saved;
      assert.deepEqual(saved, { wall: expected.saved.wall, told: expected.saved.told }, prefix + ': persisted pair');
      if (!s) return;
      assert.equal(s.ready(), expected.ready, prefix + ': startup completion');
      assert.deepEqual(s.world(), expected.told, prefix + ': admitted input');
      assert.equal(s.captures.length, Number(expected.capture), prefix + ': capture completion');
      assert.equal(s.writes.length, Number(!!expected.flight), prefix + ': put completion');
      if (s.writes.length) assert.deepEqual(normalize(s.writes[0].value), expected.flight, prefix + ': captured pair');
      assert.equal(s.snapshot().wall, edge(expected), prefix + ': installed mark');
      assert.equal(!!s.error(), expected.dead, prefix + ': ' + s.error());
    },
  };
}
async function word(events, options = {}) {
  const walk = await walker(options);
  try { for (const event of events) await walk.event(event); return walk.expected; }
  finally { await walk.close(); }
}
const witnesses = [
  ['forward', 'frame', 'ask', 'capture', 'persist', 'reload', 'forward', 'attach', 'present', 'frame'],
  ['ask', 'ask', 'forward', 'frame', 'capture', 'persist', 'forward', 'frame', 'capture', 'persist'],
  ['ask', 'forward', 'frame', 'capture', 'refuse', 'reload', 'attach', 'present', 'frame'],
  ['forward', 'legacy', 'hide', 'attach', 'forward', 'present', 'show', 'ask', 'capture', 'persist', 'reload', 'attach', 'present', 'frame'],
  ['reload', 'attach', 'hide', 'forward', 'present', 'show', 'frame'],
  ['reload', 'attach', 'freeze', 'forward', 'present', 'thaw', 'frame'],
  ['reload', 'hide', 'attach', 'forward', 'show', 'present', 'frame'],
  ['save', 'hide', 'forward', 'show', 'frame', 'load', 'advance', 'bare', 'ask', 'capture', 'persist', 'reload', 'attach', 'present', 'frame'],
  ['forward', 'frame', 'back', 'frame', 'hide', 'forward', 'forward', 'show', 'frame'],
];

const profiles = [{}, { live: true }, { live: true, assets: true }];
const length = Number(process.env.AWAY_LENGTH ?? 4);
for (const options of profiles) for (const first of alphabet) for (const second of alphabet) test(`conservation words length ${length}: ${JSON.stringify(options)} ${first} ${second}`, async () => {
  let words = 0, transitions = 0;
  async function visit(prefix) {
    await word(prefix, options); words++; transitions += prefix.length;
    if (prefix.length < length) for (const event of alphabet) await visit([...prefix, event]);
  }
  const start = performance.now();
  if (second === alphabet[0]) { await word([first], options); words++; transitions++; }
  await visit([first, second]);
  assert.equal(words, Number(second === alphabet[0]) + Array.from({ length: length - 1 }, (_, i) => alphabet.length ** i).reduce((a, b) => a + b, 0));
  console.log(JSON.stringify({ options, length, first, second, alphabet: alphabet.length, words, transitions, ms: Math.round(performance.now() - start), sharing: false }));
}, 60000);
for (const options of profiles) test(`kept witnesses: ${JSON.stringify(options)}`, async () => {
  for (const witness of witnesses) await word(witness, options);
});

const named = {
  'loss during the first presentation waits for completion': ['reload', 'attach', 'loss', { forward: 3000 }, 'present', 'recover-ok', { forward: 6000 }, 'frame'],
  'startup loss waits for a usable first turn': ['reload', 'loss', { forward: 3000 }, 'attach', 'recover-ok', { forward: 6000 }, 'present', 'frame'],
  'a backward clock retains excess until corrected': [{ forward: 9000 }, 'frame', 'hide', { forward: -6000 }, 'show', 'frame', 'hide', { forward: 6000 }, 'show', 'frame', 'hide', { forward: 3000 }, 'show', 'frame'],
  'show rejects then recovers nine seconds after the mark': ['hide', 'loss', { forward: 3000 }, 'show', 'recover-reject', { forward: 6000 }, 'recover-ok', 'frame', 'ask', 'capture', 'persist'],
  'replacement is lost before its frame': ['hide', 'loss', { forward: 3000 }, 'show', 'recover-ok', 'loss', { forward: 6000 }, 'recover-ok', 'frame', 'ask', 'capture', 'persist'],
  'replacement arrives already lost': ['hide', 'loss', { forward: 3000 }, 'show', 'recover-lost', { forward: 6000 }, 'recover-ok', 'frame'],
  'recovery exhausts its budget': ['ask', 'capture', 'persist', 'hide', 'loss', { forward: 3000 }, 'show', 'recover-reject', 'recover-reject', 'recover-reject', 'recover-reject'],
  'hidden save closes and reopens a day later': ['hide', { forward: 3000 }, 'ask', 'capture', 'persist', 'close', { forward: 86400000 }, 'reopen', 'attach', 'present', 'frame'],
  'visible frames after the last save are replayed on reload': ['ask', 'capture', 'persist', { forward: 3000 }, 'frame', { forward: 6000 }, 'frame', 'reload', 'attach', 'present', 'frame'],
  'minute throttled saves followed by a freeze': ['ask', 'capture', 'persist', { forward: 30000 }, 'frame', { forward: 30000 }, 'frame', 'ask', 'capture', 'persist', { forward: 30000 }, 'frame', 'freeze', { forward: 30000 }, 'ask', 'capture', 'persist', 'close', { forward: 60000 }, 'reopen', 'attach', 'present', 'frame'],
};
const seconds = {
  'loss during the first presentation waits for completion': 9,
  'startup loss waits for a usable first turn': 9,
  'a backward clock retains excess until corrected': 3,
  'show rejects then recovers nine seconds after the mark': 9,
  'replacement is lost before its frame': 9,
  'replacement arrives already lost': 9,
  'recovery exhausts its budget': 0,
  'hidden save closes and reopens a day later': 86403,
  'visible frames after the last save are replayed on reload': 9,
  'minute throttled saves followed by a freeze': 90,
};
for (const assets of [false, true]) for (const [name, events] of Object.entries(named)) test(`named walk: ${name}, assets=${assets}`, async () => {
  const result = await word(events, { live: true, assets, most: 60000 });
  assert.equal(sum(result.told), seconds[name] * 1000, name);
  console.log(JSON.stringify({ name, assets, transitions: events.length, wall: edge(result), told: result.told.reduce((a, b) => a + b, 0), saved: result.saved.wall }));
});

test('named walk: two sessions keep coherent pairs and the last write wins', async () => {
  const blobs = new Map([['world', persisted(initial().saved)]]);
  const walks = await Promise.all([walker({ live: true }, blobs), walker({ live: true, assets: true }, blobs)]);
  const events = [[0, 'hide'], [1, 'forward'], [1, 'frame'], [0, 'forward'], [0, 'forward'], [0, 'show'], [0, 'frame'], [0, 'ask'], [0, 'capture'], [1, 'ask'], [1, 'capture'], [0, 'persist'], [1, 'persist'], [0, 'reload'], [0, 'attach'], [0, 'present'], [0, 'frame']];
  try {
    for (const [slot, event] of events) { await walks[slot].event(event); walks[1 - slot].check(true); }
    assert.deepEqual(normalize(blobs.get('world')), { wall: 1, told: [] });
    assert.deepEqual(walks[0].expected.told, [1]);
    console.log(JSON.stringify({ name: 'two sessions, last write wins', sessions: 2, transitions: events.length, comparisons: events.length * 2 }));
  } finally { await Promise.all(walks.map(w => w.close())); }
});

const mutations = [
  ['restore mark omitted', { worker: source.replace('wall = Number.isSafeInteger(mark) && mark >= 0 ? mark : Date.now()', 'wall = Date.now()') }],
  ['legacy mark omitted', { worker: source.replace('saved?.wall ?? saved?.page?.at', 'saved?.wall') }],
  ['nothing told at a turn', { worker: source.replace('current(); tellAway(); attend();', 'current(); attend();') }],
  ['stale capture mark', { worker: source.replace('bytes: [...output()], wall }', 'bytes: [...output()], wall: 0 }') }],
  ['clock moves backward', { worker: source.replace('wall = Math.max(wall, Date.now())', 'wall = Date.now()') }],
  ['keeper stamps at request time', { keeper: store.replace("const captured = await request('save');", "const asked = Date.now(), captured = await request('save');").replace('resume.wall = captured.wall;', 'resume.wall = asked;') }],
  ['keeper writes after refusal', { keeper: store.replace('await storage.put(name, pack(world?.save ?? [], resume));', 'try { await storage.put(name, pack(world?.save ?? [], resume)); } catch { await storage.put(name, pack(world?.save ?? [], resume)); }') }],
  ['manual mark omitted', { worker: source.replace('wall = data.bytes.wall;', '') }],
];
for (const [seed, options] of mutations) test(`real-boundary model refuses ${seed}`, async () => {
  let refusal;
  for (const witness of witnesses) {
    try { await word(witness, options); } catch (error) { assert(error instanceof assert.AssertionError); refusal = error.message.split('\n')[0]; break; }
  }
  assert(refusal, seed); console.log(JSON.stringify({ seed, refusal }));
}, 60000);

const doors = {
  second: ['hide', 'loss', { forward: 3000 }, 'show', 'hide', { forward: 1000 }, 'recover-ok', { forward: 1000 }, 'show', 'loss', { forward: 4000 }, 'recover-ok', 'frame'],
  load: ['save', 'hide', 'loss', { forward: 3000 }, 'show', 'load', 'recover-reject', { forward: 6000 }, 'recover-ok', 'frame'],
  held: ['hide', 'loss', { forward: 3000 }, 'show', 'advance', { forward: 6000 }, 'recover-ok'],
};
for (const assets of [false, true]) for (const [door, events] of Object.entries(doors)) test(`conservation door ${door}, assets=${assets}`, async () => {
  const result = await word(events, { live: door !== 'held', assets, most: 60000 });
  assert.equal(sum(result.told), 9000, door + ': nine seconds');
  assert.equal(edge(result), 9000, door + ': mark at nine seconds');
});

const conservationSeeds = [
  ['telling at show', 'if (away && returning) waking = true;', 'if (away && returning) { waking = true; tellAway(); }', 'second'],
  ['telling at load', 'wall = data.bytes.wall; waking = true;', 'wall = data.bytes.wall; waking = true; tellAway();', 'load'],
  ['tick before an owed telling', '        usable();', '        advance(data.n); usable();', 'held'],
  ['debt cleared by second show', 'if (away && returning) waking = true;', 'if (away && returning) waking = !waking;', 'second'],
];
for (const assets of [false, true]) for (const [seed, before, after, door] of conservationSeeds) test(`conservation alone refuses ${seed}, assets=${assets}`, async () => {
  const worker = source.replace(before, after); assert.notEqual(worker, source, 'seed changes the worker');
  const events = seed === 'debt cleared by second show' ? [...doors.second.slice(0, 9), { forward: 4000 }, 'frame'] : doors[door];
  await assert.rejects(word(events, { worker, live: door !== 'held', assets, most: 60000, conservationOnly: true }), error => {
    assert(error instanceof assert.AssertionError && /conservation/.test(error.message), error.message);
    console.log(JSON.stringify({ seed, assets, refusal: error.message.split('\n')[0] })); return true;
  });
});
