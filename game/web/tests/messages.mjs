import assert from 'node:assert/strict';
import { mkdir, rm, writeFile } from 'node:fs/promises';
import { call, frames } from './browser.mjs';
import { assertMinifiedJs, bundleJs } from '../build.mjs';

const cleanRefusal = value => String(value)
  .split('\n')[0]
  .replace(/^(?:(?:page\.)?evaluate:\s*|Error:\s*)+/, '')
  .replace(/^poisoned session:\s*/, '');

/** On-demand split fixture: an entry and a dynamically imported module sharing live bindings directly and via a shared chunk. */
export const splitFixtureDirect = {
  './entry.mjs': 'export let clicks = 0; export function bumpClicks() { clicks += 1; return clicks; } export function readClicks() { return clicks; } export async function loadOnDemand() { const m = await import("./sound.mjs"); return m.activate(); }',
  './sound.mjs': 'import { clicks, bumpClicks } from "./entry.mjs"; export function activate() { const before = clicks; bumpClicks(); return { before, after: clicks, readLive: () => clicks }; }',
};

export const splitFixtureShared = {
  './shared.mjs': 'export let level = 1; export function addLevel(n) { level += n; return level; }',
  './entry.mjs': 'import { level, addLevel } from "./shared.mjs"; export let clicks = 0; export function bumpClicks() { clicks += 1; return clicks; } export function readState() { return { level, clicks }; } export function bumpShared(n) { return addLevel(n); } export async function loadOnDemand() { const m = await import("./sound.mjs"); return m.activate(); }',
  './sound.mjs': 'import { level, addLevel } from "./shared.mjs"; import { clicks, bumpClicks } from "./entry.mjs"; export function activate() { const before = { level, clicks }; addLevel(10); bumpClicks(); return { before, after: { level, clicks }, readLive: () => ({ level, clicks }) }; }',
};

/** Builds both live-binding split fixtures in the check's directory, loads them in the browser, and verifies on-demand fetching and live bindings. */
export async function splitBundleCase(browser, origin, directory, served) {
  const results = {};
  for (const [name, sources] of [['direct', splitFixtureDirect], ['shared', splitFixtureShared]]) {
    const built = await bundleJs('./entry.mjs', sources);
    const emitted = built.chunks.map(c => c.file);
    const dir = `${directory}/check/split-${name}`;
    await rm(dir, { recursive: true, force: true });
    await mkdir(dir, { recursive: true });
    for (const c of built.chunks) {
      assertMinifiedJs(c.file, c.code, emitted);
      await writeFile(`${dir}/${c.file}`, c.code);
    }
    const soundPath = `/check/split-${name}/sound.mjs`;
    const countSound = () => served.filter(p => p === soundPath).length;
    const page = await browser.newPage();
    try {
      const beforeLoad = countSound();
      await page.goto(`${origin}/check/index.html?held&rest`);
      const loaded = await page.evaluate(async ({ base, isShared }) => {
        const entry = await import(`${base}/entry.mjs`);
        entry.bumpClicks();
        if (isShared) entry.bumpShared(2);
        return isShared ? entry.readState() : { clicks: entry.readClicks() };
      }, { base: `${origin}/check/split-${name}`, isShared: name === 'shared' });
      assert.equal(countSound() - beforeLoad, 0, `${name}: sound.mjs must not be fetched before loadOnDemand()`);
      assert.deepEqual(loaded, name === 'shared' ? { level: 3, clicks: 1 } : { clicks: 1 });
      const live = await page.evaluate(async ({ base, isShared }) => {
        const entry = await import(`${base}/entry.mjs`);
        const res = await entry.loadOnDemand();
        const entryAfter = isShared ? entry.readState() : { clicks: entry.readClicks() };
        entry.bumpClicks();
        if (isShared) entry.bumpShared(4);
        const liveAfterEntry = res.readLive();
        return { before: res.before, after: res.after, entryAfter, liveAfterEntry };
      }, { base: `${origin}/check/split-${name}`, isShared: name === 'shared' });
      assert.equal(countSound() - beforeLoad, 1, `${name}: sound.mjs must be fetched once on demand`);
      if (name === 'shared') {
        assert.deepEqual(live.before, { level: 3, clicks: 1 }, 'shared: sound sees live bindings mutated before load');
        assert.deepEqual(live.after, { level: 13, clicks: 2 }, 'shared: sound updates live bindings');
        assert.deepEqual(live.entryAfter, { level: 13, clicks: 2 }, 'shared: entry sees sound live mutations');
        assert.deepEqual(live.liveAfterEntry, { level: 17, clicks: 3 }, 'shared: sound sees later entry live mutations');
      } else {
        assert.equal(live.before, 1, 'direct: sound sees entry live binding mutated before load');
        assert.equal(live.after, 2, 'direct: sound updates entry live binding');
        assert.deepEqual(live.entryAfter, { clicks: 2 }, 'direct: entry sees sound live mutation');
        assert.equal(live.liveAfterEntry, 3, 'direct: sound sees later entry live mutation');
      }
      results[name] = { chunks: emitted, live };
    } finally {
      await page.close();
    }
  }
  return results;
}

// Exercise both sides of the development protocol on the same held worker.
async function developmentTrace(ctx) {
  if (ctx.developmentTrace) return ctx.developmentTrace;
  const page = await ctx.browser.newPage();
  try {
    await page.addInitScript(() => {
      window.commandRequests = []; window.commandReplies = [];
      const Worker = window.Worker;
      window.Worker = class extends Worker {
        constructor(...args) { super(...args); this.addEventListener('message', e => window.commandReplies.push(e.data)); }
        postMessage(message, ...rest) { window.commandRequests.push(message); super.postMessage(message, ...rest); }
      };
    });
    await page.goto(`${ctx.origin}/index.html?held`);
    await page.evaluate(() => window.game);
    const topic = 'check.command', bytes = [2, 3, 5], before = await call(page, 'save');
    const accepted = await call(page, 'development', topic, bytes);
    assert.equal(accepted.ok, true);
    assert.notDeepEqual(await call(page, 'save'), before, 'the message is pending');
    const delivered = await page.evaluate(async () => {
      const game = await window.game;
      let sample;
      await game.onFrame(value => { sample = value; });
      const deadline = performance.now() + 5000;
      while (!sample && performance.now() < deadline) {
        await game.draw(1);
        await new Promise(requestAnimationFrame);
      }
      await game.onFrame(null);
      return sample;
    });
    const trace = await page.evaluate(() => ({ requests: window.commandRequests, replies: window.commandReplies }));
    const sent = trace.requests.find(r => r.type === 'development');
    assert.equal(sent.topic, topic); assert.deepEqual(sent.bytes, bytes);
    assert(trace.replies.some(r => r.type === 'reply' && r.id === sent.id && r.error === ''), 'the answer retains its request id');
    const subscriptions = trace.requests.filter(r => r.type === 'watchFrames');
    assert.deepEqual(subscriptions.map(r => r.value), [true, false]);
    for (const request of subscriptions) {
      assert(trace.replies.some(r => r.type === 'reply' && r.id === request.id && r.error === ''));
    }
    const stats = trace.replies.find(r => r.type === 'frameStats');
    assert(stats?.value.frames > 0 && stats.value.fps > 0);
    assert.equal(stats.value.intervals.length, stats.value.frames);
    assert.deepEqual(delivered, stats.value);
    return ctx.developmentTrace = { development: accepted, watchFrames: subscriptions, frameStats: stats };
  } finally { await page.close(); }
}

/** Table-derived message coverage: every message and every field in messages.json must be named here. */
export const messageDrivers = {
  // Run on a page that plays by its game's own bindings (`devices`), as Grey box's check does.
  device: {
    fields: ['id', 'event', 'at'],
    async run(ctx) {
      await ctx.page.focus('canvas');
      await ctx.page.keyboard.down('KeyW');
      await ctx.page.keyboard.up('KeyW');
      assert.equal(await call(ctx.page, 'barrier'), undefined, 'key events settle without error');
    },
  },
  pointerWanted: {
    fields: ['value','world'],
    async run(ctx) {
      const changes = await ctx.page.evaluate(async () => {
        const game = await window.game;
        const post = Worker.prototype.postMessage;
        let worker;
        Worker.prototype.postMessage = function (...args) { worker = this; return post.apply(this, args); };
        try { await game.barrier(); } finally { Worker.prototype.postMessage = post; }
        const values = [];
        const changed = ({data}) => { if (data.type === 'pointerWanted') values.push([data.value,data.world]); };
        worker.addEventListener('message', changed);
        try {
          for (const paused of [1, 0]) {
            // Grey box arguments are the pause bit, the None tag and the extra beacon count.
            worker.postMessage({type:'input', id:0, kind:{name:'Arguments', 0:[paused,0,0,0,0,0,0]}, at:0});
            await game.barrier();
          }
          return values;
        } finally { worker.removeEventListener('message', changed); }
      });
      assert(Number.isInteger(changes[0]?.[1]));
      assert.deepEqual(changes,[[false,changes[0][1]],[true,changes[0][1]]]);
    },
  },
  rebind: {
    fields: ['id', 'rows'],
    async run(ctx) {
      assert.equal(await call(ctx.page, 'rebind', 'act KeyF'), undefined, 'a row it reads is taken');
      await assert.rejects(call(ctx.page, 'rebind', 'act KeySpace'), /unknown physical control `KeySpace`/, 'a control it does not know is refused, and named');
    },
  },
  watchFrames: {
    fields: ['id', 'value'],
    async run(ctx) { return (await developmentTrace(ctx)).watchFrames; },
  },
  frameStats: {
    fields: ['value'],
    async run(ctx) { return (await developmentTrace(ctx)).frameStats; },
  },
  development: {
    fields: ['id', 'topic', 'bytes'],
    async run(ctx) { return (await developmentTrace(ctx)).development; },
  },
  start: {
    fields: ['id', 'canvas', 'facts', 'options'],
    async run(ctx) {
      await ctx.page.goto(`${ctx.origin}/index.html?held&rest&bodies=64`);
      await ctx.page.evaluate(() => window.game);
      const s = await call(ctx.page, 'state');
      const d = await call(ctx.page, 'draw', 1);
      assert.deepEqual(d.report.pixels, [544, 544], 'start facts set canvas size');
      assert(d.report.rectangles.length >= 64, 'start options.bodies reached worker');
      return { tick: s.tick, hash: s.hash, pixels: d.report.pixels, rectangles: d.report.rectangles.length };
    },
  },
  state: {
    fields: ['id'],
    async run(ctx) {
      const s = await call(ctx.page, 'state');
      return { tick: s.tick, hash: s.hash, x: s.x, pointer: s.pointer, cap: s.cap };
    },
  },
  advance: {
    fields: ['id', 'n'],
    async run(ctx) {
      const s = await call(ctx.page, 'advance', 5);
      assert.equal(s.tick, 5, 'advance reads n');
      return { tick: s.tick, hash: s.hash };
    },
  },
  draw: {
    fields: ['id', 'phase'],
    async run(ctx) {
      const d = await call(ctx.page, 'draw', 0.25);
      assert.equal(d.report.phase, 0.25, 'draw reads phase');
      return { digest: d.digest, hash: d.hash, tick: d.report.tick, phase: d.report.phase, pixels: d.report.pixels, colours: d.report.colours.length };
    },
  },
  input: {
    fields: ['id', 'kind', 'at'],
    async run(ctx) {
      const before = await call(ctx.page, 'state');
      await ctx.page.locator('canvas').focus();
      await ctx.page.keyboard.down('ArrowRight');
      await call(ctx.page, 'advance', 1);
      await ctx.page.keyboard.up('ArrowRight');
      const afterKey = await call(ctx.page, 'state');
      assert(afterKey.x > before.x, 'input reads key kind');
      await ctx.page.locator('canvas').click({ position: { x: 100, y: 80 } });
      await call(ctx.page, 'advance', 1);
      const afterClick = await call(ctx.page, 'state');
      assert.deepEqual(afterClick.pointer, [100 * 64, 80 * 64], 'input reads pointer kind');
      return { moved: afterKey.x > before.x, x: afterKey.x, pointer: afterClick.pointer, hash: afterClick.hash };
    },
  },
  resize: {
    fields: ['id', 'facts'],
    async run(ctx) {
      await ctx.page.locator('canvas').evaluate(c => { c.style.width = '408px'; c.style.height = '340px'; });
      await frames(ctx.page, 3);
      await call(ctx.page, 'barrier');
      const d = await call(ctx.page, 'draw', 1);
      assert.deepEqual(d.report.pixels, [408, 340], 'resize reads facts');
      return { pixels: d.report.pixels };
    },
  },
  suspend: {
    fields: ['id', 'value'],
    async run(ctx) {
      const before = await call(ctx.page, 'suspend', true);
      await assert.rejects(call(ctx.page, 'advance', 1), /session suspended/, 'suspend(true) reads value');
      await call(ctx.page, 'suspend', false);
      const after = await call(ctx.page, 'advance', 1);
      assert.equal(after.tick, before.tick + 1, 'suspend(false) reads value');
      return { refusedWhileSuspended: true, tickDelta: after.tick - before.tick, hash: after.hash };
    },
  },
  save: {
    fields: ['id'],
    async run(ctx) {
      ctx.savedState = await call(ctx.page, 'state');
      ctx.savedBytes = await call(ctx.page, 'save');
      assert(Array.isArray(ctx.savedBytes) && ctx.savedBytes.length > 16, 'save returns bytes');
      return { length: ctx.savedBytes.length, magic: String.fromCharCode(...ctx.savedBytes.slice(0, 8)), bytes: ctx.savedBytes };
    },
  },
  looks: {
    fields: ['id', 'bytes'],
    async run(ctx) {
      await ctx.page.addInitScript(() => {
        window.lookRequests = [];
        const post = Worker.prototype.postMessage;
        Worker.prototype.postMessage = function (data, ...rest) { if (data.type === 'looks') window.lookRequests.push(data); return post.call(this, data, ...rest); };
      });
      await ctx.page.goto(`${ctx.origin}/index.html?held`);
      const result = await ctx.page.evaluate(async () => {
        const game = await window.game, before = await game.state(), save = await game.save();
        const bytes = [...new Uint8Array(await (await fetch('./looks')).arrayBuffer())];
        await game.looks(bytes);
        const after = await game.state(), saved = await game.save();
        await game.close();
        return { before, after, save, saved, bytes, request: window.lookRequests[0] };
      });
      assert(Number.isSafeInteger(result.request.id) && result.request.id > 0);
      assert.deepEqual(result.request.bytes, result.bytes);
      assert.deepEqual(result.after, result.before);
      assert.deepEqual(result.saved, result.save);
      return { id: result.request.id, bytes: result.bytes.length };
    },
  },
  load: {
    fields: ['id', 'bytes'],
    async run(ctx) {
      await call(ctx.page, 'advance', 3);
      const rewound = await call(ctx.page, 'load', ctx.savedBytes);
      assert.equal(rewound.tick, ctx.savedState.tick, 'load reads bytes and restores tick');
      assert.equal(rewound.hash, ctx.savedState.hash, 'load reads bytes and restores hash');
      return { tick: rewound.tick, hash: rewound.hash };
    },
  },
  barrier: {
    fields: ['id'],
    async run(ctx) {
      const result = await call(ctx.page, 'barrier');
      assert.equal(result, undefined, 'barrier settles without error');
      return { ok: true };
    },
  },
  reply: {
    fields: ['id', 'result', 'error'],
    async run(ctx) {
      let error = '';
      await assert.rejects(call(ctx.page, 'load', []), e => { error = cleanRefusal(e); return true; });
      assert.equal(error, 'the bytes are not a save of this engine; fix: load a compatible save', 'reply carries error string');
      return { error };
    },
  },
  clock: {
    fields: ['id', 'value'],
    async run(ctx) {
      await call(ctx.page, 'clock', 'live');
      await assert.rejects(call(ctx.page, 'advance', 1), /clock live/, 'clock(live) reads value');
      await call(ctx.page, 'clock', 'held');
      const s = await call(ctx.page, 'advance', 1);
      assert(Number.isSafeInteger(s.tick), 'clock(held) reads value');
      return { refusedWhileLive: true, resumedHeld: true };
    },
  },
  stop: {
    fields: ['id'],
    async run(ctx) {
      await call(ctx.page, 'close');
      return { stopped: true };
    },
  },
  // Owned by sound (messages.json): run on the sounding page, by its checks (heard.mjs).
  sound: {
    fields: ['id', 'value'],
    async run(ctx) {
      const before = ctx.served.length, fetched = () => ctx.served.slice(before).includes('/sounding/worklet.mjs');
      await ctx.page.goto(`${ctx.origin}/sounding/index.html?held`);
      await ctx.page.evaluate(() => window.game);
      // The page asks the worker for the sounds (`value.sounds`), and adds the worklet with what it replies.
      for (let i = 0; i < 300 && !fetched(); i++) await new Promise(r => setTimeout(r, 10));
      assert(fetched(), 'sound reads value, and its reply holds the sounds');
      return { worklet: true };
    },
  },
  publishedAck: {
    fields: ['id', 'history'],
    async run(ctx) { await messageDrivers.published.run(ctx); return ctx.bridgeTrace.publishedAck; },
  },
  inputTaken: {
    fields: ['through'],
    async run(ctx) { await messageDrivers.published.run(ctx); return ctx.bridgeTrace.inputTaken; },
  },
  published: {
    fields: ['bytes', 'history'],
    async run(ctx) {
      if (ctx.bridgeTrace) return ctx.bridgeTrace;
      await ctx.page.addInitScript(() => {
        window.hostRows = []; window.bridgeRequests = []; window.bridgeReplies = [];
        const Worker = window.Worker;
        window.Worker = class extends Worker {
          constructor(...args) { super(...args); this.addEventListener('message', e => { if (e.data.type === 'published') window.hostRows.push(e.data); window.bridgeReplies.push(e.data); }); }
          postMessage(message, ...rest) { window.bridgeRequests.push(message); super.postMessage(message, ...rest); }
        };
      });
      await ctx.page.goto(`${ctx.origin}/bridge/index.html?held`);
      await ctx.page.evaluate(() => window.game);
      const first = await ctx.page.evaluate(() => window.hostRows[0]);
      assert.equal(first.history, 1);
      assert.deepEqual(first.bytes, [2, 0, 0, 0, 0, 5, 0, 0, 0, ...new TextEncoder().encode('count'), 8, 0, 0, 0, ...new Array(8).fill(0), 5, ...new Array(8).fill(0)]);
      await call(ctx.page, 'send', 'add', { amount: 7 });
      await call(ctx.page, 'advance', 1); await call(ctx.page, 'draw', 1);
      assert.equal(await ctx.page.locator('#count').textContent(), 'Count: 7');
      assert.equal(await ctx.page.locator('#event').textContent(), 'added: 7');
      await call(ctx.page, 'load', await call(ctx.page, 'save'));
      await call(ctx.page, 'barrier');
      const trace = await ctx.page.evaluate(() => ({ requests: window.bridgeRequests, replies: window.bridgeReplies }));
      const publishedAck = trace.requests.find(r => r.type === 'publishedAck');
      assert.equal(publishedAck.history, first.history);
      for (const request of [publishedAck]) assert(trace.replies.some(r => r.type === 'reply' && r.id === request.id && r.error === ''));
      const sent = trace.requests.find(r => r.type === 'input' && r.kind.name === 'Message'), inputTaken = trace.replies.find(r => r.type === 'inputTaken');
      assert.equal(inputTaken.through, sent.id);
      return ctx.bridgeTrace = { bytes: first.bytes.length, publication: 7, message: 7, publishedAck, inputTaken };

    },
  },
  failure: {
    fields: ['error'],
    async run(ctx) {
      const doomed = await ctx.browser.newPage({ viewport: { width: 800, height: 800 } });
      try {
        await doomed.goto(`${ctx.origin}/index.html?held&panic=1`);
        await doomed.evaluate(() => window.game);
        const pattern = ctx.profile === 'development'
          ? /fixture panic at tick 1/
          : ctx.aborts
            ? /E0003: the game stopped; run the development build to read why/
            : /E0001: game panicked/;
        await assert.rejects(call(doomed, 'advance', 1), pattern);
        await doomed.waitForFunction(() => !['Starting…', 'Ready'].includes(document.querySelector('#status').textContent));
        const status = await doomed.locator('#status').textContent();
        assert.match(status, pattern, 'failure message reached host onError');
        ctx.failureStatus = status;
        return { triggered: true };
      } finally {
        await doomed.close();
      }
    },
  },
};

/** Refuses any message or field in messages.json not covered by a round-trip driver. */
export function assertMessagesCovered(messages, drivers = messageDrivers) {
  assert.deepEqual(
    Object.keys(drivers).sort(),
    Object.keys(messages).sort(),
    'every message in messages.json must have a round-trip check; fix: add a driver in game/web/tests/messages.mjs',
  );
  for (const [name, { '@capability': _, ...schema }] of Object.entries(messages)) {
    assert.deepEqual(
      [...drivers[name].fields].sort(),
      Object.keys(schema).sort(),
      `message ${name} must check every declared field of messages.json`,
    );
  }
}

/** Runs the messages `capability` owns (none: those no capability owns) on the page that has it; their replies by name. */
export async function ownedCases(ctx, table, capability, order = []) {
  const owned = Object.keys(table).filter(name => (table[name]['@capability'] ?? null) === capability);
  const replies = {};
  for (const name of [...order.filter(n => owned.includes(n)), ...owned.filter(n => !order.includes(n))]) replies[name] = await messageDrivers[name].run(ctx);
  return replies;
}

/** The capabilities whose page is a game's, and the check that runs their messages there: `game/web/check.mjs` runs the rest. */
export const RUN_BY_A_GAME = { devices: 'game/fixtures/greybox/web/check.mjs', pointerLock: 'game/fixtures/greybox/web/check.mjs' };

/** Refuses a message of messages.json that no page ran: each runs on the page of the capability that owns it. `elsewhere` is the capabilities another check runs. */
export function assertMessagesRun(table, ran, elsewhere = []) {
  const owner = name => table[name]['@capability'] ?? '';
  const missed = Object.keys(table).filter(name => !elsewhere.includes(owner(name)) && !(ran[owner(name)] ?? []).includes(name));
  assert.deepEqual(missed, [], `messages no page ran: ${missed.join(', ')}; fix: run each on the page of its @capability (game/web/tests/messages.mjs, heard.mjs)`);
}

/** Runs every message in messages.json no capability owns through the emitted /index.html, /host.mjs and /worker.mjs bundles. */
export async function messageCases(browser, origin, messages, profile, aborts) {
  assertMessagesCovered(messages, messageDrivers);
  const page = await browser.newPage({ viewport: { width: 800, height: 800 }, deviceScaleFactor: 1 });
  const ctx = { browser, origin, page, profile, aborts };
  try {
    // Run in deterministic lifecycle order while still iterating every key from messages.json.
    const order = ['start', 'state', 'advance', 'draw', 'input', 'resize', 'suspend', 'save', 'load', 'barrier', 'reply', 'clock', 'stop', 'failure'];
    const replies = await ownedCases(ctx, messages, null, order);
    return { replies, failureStatus: ctx.failureStatus };
  } finally {
    if (!page.isClosed()) await page.close();
  }
}

/** Verifies that both nightly and stable deliveries ran the complete browser check group with their distinct panic expectations. */
export function assertDeliveryReportComplete(report) {
  const requiredChecks = ['refusals', 'receipt-overflow', 'messages', 'split', 'picture', 'repeat', 'input', 'rest', 'backlog', 'resize', 'loss', 'panic', 'save', 'durable-store'];
  for (const [label, run, panicPattern] of [
    ['nightly', report, /E0003: the game stopped/],
    ['stable', report.stable, /E0001: game panicked/],
  ]) {
    assert(run && typeof run === 'object', `${label} delivery report missing`);
    for (const check of requiredChecks) {
      assert(Array.isArray(run.checks) && run.checks.includes(check), `${label} delivery missing acceptance check ${check}`);
    }
    assert(Array.isArray(run.fixes) && run.fixes.some(r => r.name === 'encoder-surface' && r.status === 'PASS'), `${label} delivery missing encoder-token / fix2 checks`);
    assert(Array.isArray(run.round) && run.round.some(r => r.name === 'panic-message' && r.status === 'PASS'), `${label} delivery missing round checks`);
    assert(run.visibility && run.visibility.hidden === true, `${label} delivery missing lifecycle visibility check`);
    assert.match(String(run.panic ?? ''), panicPattern, `${label} delivery panic expectation mismatch: ${run.panic}`);
  }
}
