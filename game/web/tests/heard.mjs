import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { DELAY } from '../sound.mjs';

// The sounding page's acceptance (LLP 1183.000 F2, F8; LLP 1183 D10). Each check runs on a
// page of its own; each seed names the behaviour it breaks and the check that refuses it.
export const soundSeeds = ['sound-drop', 'sound-master-stale', 'sound-wait', 'sound-simulation', 'sound-fast', 'sound-hidden', 'sound-eager', 'sound-refusal', 'sound-reopen',
  'sound-swap', 'sound-offset', 'sound-suspend', 'sound-close', 'sound-hidden-open', 'sound-unhooked', 'sound-rollback', 'sound-gesture-early', 'sound-take-closed', 'sound-close-waits',
  'sound-close-import', 'sound-close-unguarded', 'sound-import-unheard', 'sound-console-unheard', 'sound-activation-unread', 'sound-gate-kept'];
export const soundCfg = { 'sound-drop': 'drop-batch', 'sound-wait': 'wait', 'sound-fast': 'fast', 'sound-simulation': 'simulation', 'sound-unhooked': 'unhooked', 'sound-rollback': 'rollback', 'bank-filter': 'bank-filter', 'bank-distance': 'bank-distance' };
const TICK = 800, RATE = 48000;

// In the page: the sound API, and its player's counts read on the audio thread.
const prelude = `
  const game = await window.game, s = await game.sound();
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const hide = value => { Object.defineProperty(document, 'hidden', { configurable: true, get: () => value }); document.dispatchEvent(new Event('visibilitychange')); };
  const until = async (read, test, ms = 5000) => { const end = performance.now() + ms; for (;;) { const v = await read(); if (test(v)) return v; if (performance.now() > end) throw Error('timed out: ' + JSON.stringify(v, (k, x) => typeof x === 'bigint' ? String(x) : x)); await sleep(10); } };
`;
// The host's listeners by type, which closing leaves none of (`change` is the pixel ratio's media query).
const HOST = new Set(['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'lostpointercapture', 'keydown', 'keyup', 'blur', 'pagehide', 'visibilitychange', 'devicechange', 'change']);
/** Records, from before the page's scripts run, the listeners its own scripts add and have not removed or aborted. */
async function listening(page) {
  await page.addInitScript(() => {
    const held = new Set(), add = EventTarget.prototype.addEventListener, remove = EventTarget.prototype.removeEventListener;
    const capture = options => typeof options === 'boolean' ? options : !!options?.capture;
    const name = t => t === window ? 'window' : t === document ? 'document' : t instanceof HTMLCanvasElement ? 'canvas' : t === navigator.mediaDevices ? 'media' : 'other';
    EventTarget.prototype.addEventListener = function (type, fn, options) {
      // Only the page's own scripts, which the stack names by the page's origin: the driver adds listeners here too.
      if (!options?.signal?.aborted && Error().stack.includes(location.origin)) {
        const entry = { target: this, type, fn, capture: capture(options) };
        held.add(entry); if (options?.signal) add.call(options.signal, 'abort', () => held.delete(entry));
      }
      return add.call(this, type, fn, options);
    };
    EventTarget.prototype.removeEventListener = function (type, fn, options) {
      for (const e of held) if (e.target === this && e.type === type && e.fn === fn && e.capture === capture(options)) held.delete(e);
      return remove.call(this, type, fn, options);
    };
    window.listening = () => [...held].map(e => `${name(e.target)}:${e.type}`);
  });
}
const listeners = page => page.evaluate(() => window.listening());
/** A response held until the check answers it: passed on to the server (`arrives`), or failed (`fails`). */
async function hold(page, pattern) {
  let release, asked;
  const answer = new Promise(resolve => release = resolve), requested = new Promise(resolve => asked = resolve);
  await page.route(pattern, async route => { asked(); await ((await answer) === 'fails' ? route.abort() : route.continue()); });
  return { requested, release };
}
// A watchdog for a hang, and nothing else.
const within = (promise, what) => Promise.race([promise, new Promise((_, no) => setTimeout(() => no(Error(`${what}: not within 60 s`)), 60000))]);
/** What a page starts and says: its requests for sound's mixer, the contexts it makes, its errors and what its status shows. */
async function watched(page) {
  const seen = { mixer: [], errors: [] };
  await listening(page);
  page.on('request', r => /mixer\.wasm$/.test(r.url()) && seen.mixer.push(r.url()));
  page.on('pageerror', e => seen.errors.push(String(e)));
  await page.addInitScript(() => {
    window.contexts = 0; window.said = [];
    const Made = window.AudioContext;
    window.AudioContext = class extends Made { constructor(...a) { super(...a); window.contexts++; } };
    addEventListener('DOMContentLoaded', () => {
      const status = document.querySelector('#status');
      new MutationObserver(() => window.said.push(status.textContent)).observe(status, { childList: true, characterData: true, subtree: true });
    });
  });
  return seen;
}
const evaluate = (page, body, arg) => page.evaluate(new Function('arg', `return (async () => { ${prelude} ${body} })()`), arg);
const plain = value => JSON.parse(JSON.stringify(value, (k, x) => typeof x === 'bigint' ? String(x) : x));

/** Check 1 and 7: under the held clock, an OfflineAudioContext renders the worklet's output as fast as it
 * can. It is the processor and module the live context runs, made by the same function, on the held clock.
 * Each phase advances its ticks one at a time, then renders them and reads the player's counts. */
async function held(page, origin, phases) {
  await page.goto(`${origin}/sounding/check/index.html?held`);
  return plain(await evaluate(page, `
    const total = arg.reduce((a, b) => a + b, 0), quanta = Math.ceil(total * ${TICK} / 128) + 1;
    const context = new OfflineAudioContext(2, (quanta + 1) * 128, ${RATE});
    const { node, port } = await s.mixer(context, true);
    // A quantum first, so the processor holds its port before the batches.
    let stop = context.suspend(128 / ${RATE}), ticks = 0;
    const rendering = context.startRendering(); await stop;
    await s.send({ port }); await s.send({ open: ${RATE} });
    const phases = [], begin = performance.now();
    for (const n of arg) {
      for (let i = 0; i < n; i++) await game.advance(1);
      // Every batch has arrived, or the player refused one.
      ticks += n; await until(node.counts, c => c.arrived >= ticks || c.refusals > 0n);
      stop = context.suspend(Math.ceil(ticks * ${TICK} / 128 + 1) * 128 / ${RATE}); context.resume(); await stop;
      phases.push(await node.counts());
    }
    const ms = performance.now() - begin;
    context.resume(); const buffer = await rendering, left = buffer.getChannelData(0), right = buffer.getChannelData(1);
    // Every frame the worklet wrote, left then right, silence included: hashed as the native pin is (data::fnv1a).
    const frames = new Float32Array(2 * left.length); let peak = 0, apart = 0;
    for (let i = 0; i < left.length; i++) { frames[2 * i] = left[i]; frames[2 * i + 1] = right[i]; peak = Math.max(peak, Math.abs(left[i])); apart += Math.abs(left[i] - right[i]) > 0.01; }
    let hi = 0xcbf29ce4, lo = 0x84222325;
    for (const b of new Uint8Array(frames.buffer)) { const p = ((lo ^ b) >>> 0) * 0x1b3; hi = (hi * 0x1b3 + Math.floor(p / 2 ** 32) + (((lo ^ b) << 8) >>> 0)) >>> 0; lo = p >>> 0; }
    const fnv = hi.toString(16).padStart(8, '0') + lo.toString(16).padStart(8, '0');
    return { phases, peak, ms, quanta, fnv, apart, length: left.length };
  `, phases));
}

/** A live page after a gesture: the canvas is clicked, the context runs and the output opened. */
async function live(page, origin, query = '') {
  await page.goto(`${origin}/sounding/check/index.html${query}`);
  await page.evaluate(() => window.game);
  await page.locator('canvas').click();
  await evaluate(page, 'await until(() => s.openings.length, n => n >= 1);');
}

const hex = n => BigInt(n).toString(16).padStart(16, '0');

export async function heardChecks(browser, origin, served, only = []) {
  const pin = (await readFile('game/web/sounding/tests/pin.txt', 'utf8')).trim();
  const heardPin = (await readFile('game/web/sounding/tests/heard.txt', 'utf8')).trim();
  const results = [], record = {};
  const check = async (name, run) => {
    if (only.length && !only.includes(name)) return;
    const page = await browser.newPage();
    const errors = []; page.on('pageerror', e => errors.push(String(e))); if (globalThis.debugPage) page.on('console', m => console.error('console', m.text()));
    try { record[name] = await run(page); results.push({ name, status: 'PASS' }); }
    catch (error) { results.push({ name, status: 'FAIL', reason: `${name}: ${String(error).split('\n')[0]}${errors.length ? ` (page: ${errors[0]})` : ''}` }); }
    finally { await page.close(); }
  };
  // 1. What plays is what the offline mixer renders.
  await check('held', async page => {
    const r = await held(page, origin, [600]), [counts] = r.phases;
    assert.equal(r.fnv, heardPin, `the buffer the worklet wrote (${r.fnv}), both channels of every frame, is what Mixer::render renders for the script`);
    assert(r.apart > 10000, `the moving and circling sources tell the channels apart: ${r.apart} frames`);
    assert.equal(counts.frames, String(600 * TICK), 'the held clock renders the ticks it advances and no more');
    assert(r.peak > 0.1, 'the script is heard in the rendered buffer');
    return { buffer: r.fnv, frames: r.length, apart: r.apart, digest: hex(counts.digest), msPerQuantum: r.ms / r.quanta, quantumMs: 128 / 48, peak: r.peak };
  });
  // Measure the first rendered quantum, including any sound queued before the pause.
  await check('volume', async page => {
    await live(page, origin, '?held');
    const meter = `registerProcessor('peak', class extends AudioWorkletProcessor {
      process([channels]) {
        let peak = 0;
        for (const channel of channels) for (const sample of channel) peak = Math.max(peak, Math.abs(sample));
        this.port.postMessage({ at: currentFrame, peak });
        return true;
      }
    });`;
    const r = await evaluate(page, `
      const context = s.context, peaks = [];
      const url = URL.createObjectURL(new Blob([arg], { type: 'text/javascript' }));
      try { await context.audioWorklet.addModule(url); } finally { URL.revokeObjectURL(url); }
      const meter = new AudioWorkletNode(context, 'peak');
      meter.port.onmessage = e => peaks.push(e.data);
      s.node.connect(meter).connect(context.destination);
      const before = await game.advance(60), save = await game.save();
      const full = await until(() => peaks.at(-1)?.peak, p => p > 0.05);
      const resume = async level => {
        await game.suspend(true);
        await until(() => context.state, state => state === 'suspended');
        const first = Math.round(context.currentTime * context.sampleRate);
        await game.volume('master', level);
        await game.suspend(false);
        const end = first + 16 * 128;
        await until(() => peaks.at(-1)?.at, at => at >= end);
        const blocks = peaks.filter(({ at }) => at >= first && at < end);
        return { peak: Math.max(...blocks.map(b => b.peak)), count: blocks.length, first: blocks[0]?.at === first };
      };
      const muted = await resume(0), quiet = await resume(350);
      const after = await game.state(), same = JSON.stringify(save) === JSON.stringify(await game.save());
      meter.disconnect(); meter.port.close();
      await game.close();
      return { full, muted, quiet, same: same && before.tick === after.tick && before.hash === after.hash };
    `, meter);
    assert(r.muted.first && r.quiet.first && r.muted.count === 16 && r.quiet.count === 16, 'both captures start with the first 16 quanta after resume');
    assert.equal(r.muted.peak, 0, 'a muted resume leaked queued samples');
    assert(r.quiet.peak > 0 && r.quiet.peak <= 0.35, 'the second resume plays at the chosen level');
    assert(r.same, 'volume changed the tick, world hash or save');
    return r;
  });
  // 2. Live output is audible and continuous, through a worker stall that outlasts the delay.
  await check('live', async page => {
    await live(page, origin);
    const r = plain(await evaluate(page, `
      await until(game.state, st => st.tick % 600 >= 70 && st.tick % 600 <= 230, 15000);
      const dest = s.context.createMediaStreamDestination(); s.node.connect(dest);
      // A MediaStreamAudioDestinationNode, read whole by a MediaStreamTrackProcessor: every frame, with its time.
      const reader = new MediaStreamTrackProcessor({ track: dest.stream.getAudioTracks()[0] }).readable.getReader();
      const chunks = [], begin = performance.now(); let stall, press;
      document.querySelector('canvas').addEventListener('keydown', e => { press ??= e.timeStamp; }, { capture: true });
      while (performance.now() - begin < 2000) {
        const { value } = await reader.read(), data = new Float32Array(value.numberOfFrames);
        value.copyTo(data, { planeIndex: 0 }); chunks.push([value.timestamp / 1000, data]); value.close();
        if (!stall && performance.now() - begin > 700) { stall = performance.now(); game.stall(120); }
        // A key press, away from the blips: the tap it plays measures input to sound.
        if (stall && !press && performance.now() - begin > 1200 && (await game.state()).tick % 60 >= 40) {
          const canvas = document.querySelector('canvas');
          canvas.dispatchEvent(new KeyboardEvent('keydown', { code: 'Space', bubbles: true }));
          canvas.dispatchEvent(new KeyboardEvent('keyup', { code: 'Space', bubbles: true }));
        }
      }
      reader.cancel();
      return { chunks: chunks.map(([t, d]) => [t, Array.from(d)]), stall, press, ran: await game.ran(), origin: performance.timeOrigin, counts: await s.node.counts(), openings: s.openings, ledger: await s.send({}) };
    `));
    const samples = r.chunks.flatMap(([, d]) => d), at = i => r.chunks[0][0] + i / 48;
    // The capture holds every frame: each chunk begins where the last ended, give or take the one
    // render quantum its time is rounded to; a chunk lost is 10 ms.
    let n = 0;
    for (const [t, d] of r.chunks) { assert(Math.abs(t - at(n)) < 4, `the capture lost frames at ${t.toFixed(1)} ms: ${(t - at(n)).toFixed(1)} ms, stall at ${r.stall.toFixed(1)}, chunk ${d.length}`); n += d.length; }
    // No gap: every quantum's RMS is a quarter of the median at least, while the hum plays throughout.
    const rms = []; for (let i = 0; i + 128 <= samples.length; i += 128) rms.push(Math.sqrt(samples.slice(i, i + 128).reduce((a, x) => a + x * x, 0) / 128));
    const median = [...rms].sort((a, b) => a - b)[rms.length >> 1], quiet = rms.findIndex(x => x < median / 4);
    assert(median > 0.02, `the hum is heard: median RMS ${median}`);
    assert.equal(quiet, -1, `a gap: the quantum at ${quiet >= 0 ? at(quiet * 128).toFixed(1) : ''} ms is under a quarter of the median RMS`);
    // No discontinuity: every sound is a smooth wave, whose steps are under 0.15 a frame.
    let jump = 0, where = 0; for (let i = 1; i < samples.length; i++) { const d = Math.abs(samples[i] - samples[i - 1]); if (d > jump) [jump, where] = [d, i]; }
    assert(jump <= 0.25, `a discontinuity of ${jump.toFixed(3)} at ${at(where).toFixed(1)} ms`);
    // Each blip is heard within a window of when its tick ran: from it, up to 150 ms after.
    const ran = new Map(r.ran.map(([tick, time]) => [tick - 1, time - r.origin]));
    const blips = [...ran.keys()].filter(t => t % 60 === 30 && ran.get(t) > at(0) && ran.get(t) < at(samples.length) - 200);
    assert(blips.length >= 1, 'a blip is captured');
    const delays = blips.map(t => { const from = Math.max(0, Math.round((ran.get(t) - at(0)) * 48)); const i = samples.findIndex((x, j) => j >= from && Math.abs(x) > 0.3); return at(i) - ran.get(t); });
    // The window: the delay (two ticks), a tick of the worker's jitter, a quantum and the capture's chunk.
    for (const d of delays) assert(d >= 0 && d <= 100, `a blip heard ${d.toFixed(1)} ms after its tick ran, outside 0 to 100`);
    assert(r.press, 'the key was pressed');
    const tap = samples.findIndex((x, j) => at(j) >= r.press && Math.abs(x) > 0.3), input = at(tap) - r.press;
    assert(tap > 0 && input <= 150, `the tap is heard within 150 ms of its key: ${input.toFixed(1)} ms`);
    return { delays, inputToSoundMs: input, jump, medianRms: median, leads: r.counts.leads, counts: r.counts, openings: r.openings, ledger: r.ledger };
  });
  // 3. Each cue once: a rollback that re-simulates three ticks, then a save loaded while a cue plays.
  // The check build exports a test's rollback; a delivery does not.
  await check('once', async page => {
    await live(page, origin, '?held&wasm=rollback.wasm');
    const r = plain(await evaluate(page, `
      const same = async () => { const c = await until(s.node.counts, c => c.next >= c.arrived); const l = await s.send({}); return { played: c.keys.sort(), ledger: l.keys.sort(), beyond: [String(c.beyond), String(l.beyond)], repeated: String(c.repeated), dropped: String(c.dropped), cues: l.cues, history: l.history }; };
      await game.advance(29); await game.rollback({ checkpoint: true });
      await game.advance(3); await game.rollback({ restore: true }); await game.advance(3); await game.rollback({ confirm: true });
      const rollback = await same();
      // The bell at 300 is confirmed, so it plays when the save is made, and the load must not resume it.
      await game.advance(305 - 32); await game.rollback({ confirm: true }); const save = await game.save(); await game.advance(10); const saved = await same();
      await game.load(save); await game.advance(40);
      return { rollback, saved, load: await same() };
    `));
    for (const [name, x] of Object.entries(r)) {
      assert.equal(x.repeated, '0', `${name}: no cue is repeated`);
      // Each cue once is claimed for the keys a ledger holds; the rest are counted.
      assert.equal(x.ledger.length + Number(x.beyond[1]), x.cues, `${name}: the ledger holds or counts every key of its history`);
      assert.deepEqual(x.played, x.ledger, `${name}: the keys the worklet started and dropped are the delivery ledger's`);
      assert.equal(x.beyond[0], x.beyond[1], `${name}: and both count the same beyond what they hold`);
    }
    assert(r.rollback.cues >= 2 && r.load.cues >= 1 && r.load.history > r.rollback.history, 'cues were delivered in each history, and the load began one');
    assert(r.saved.cues > r.rollback.cues && !r.load.played.some(k => r.saved.ledger.includes(k)), 'the bell plays at the save, and the load resumes no cue its history played');
    return r;
  });
  // 4. Late and missing ticks: a worker stalled for 200 ms, on clocks the check holds, so
  // nothing is bound by elapsed time. The audio's is an OfflineAudioContext's, rendered a
  // frame of 768 samples (16 ms) at a time, on the live clock; the worker's admits each frame
  // the ticks its live clock would over the frame's time: at most `cap` (4), and time past
  // that is dropped. The stall is 12.5 frames the worker does not run.
  await check('stall', async page => {
    await page.goto(`${origin}/sounding/check/index.html?held`);
    const r = plain(await evaluate(page, `
      const FRAME = 768, TICK = ${TICK}, CAP = 4, FRAMES = 160, STALL = 60, AWAY = 12.5 * FRAME;
      const context = new OfflineAudioContext(2, (FRAMES + 2) * FRAME, ${RATE});
      const { node, port } = await s.mixer(context, false);
      let at = 128, ticks = 0, remainder = 0;
      const render = async () => { at += FRAME; const stop = context.suspend(at / ${RATE}); context.resume(); await stop; };
      const first = context.suspend(at / ${RATE}), rendering = context.startRendering(); await first;
      await s.send({ port }); await s.send({ open: ${RATE} });
      const admit = async elapsed => {
        remainder += Math.min(elapsed, CAP * TICK);
        const due = Math.min(CAP, Math.floor(remainder / TICK)); remainder -= due * TICK;
        for (let i = 0; i < due; i++) await game.advance(1);
        ticks += due; await until(node.counts, c => c.arrived >= ticks || c.refusals > 0n);
      };
      const frames = []; let before;
      for (let f = 0; f < FRAMES; f++) {
        if (f === STALL) before = await node.counts();
        const stalled = f >= STALL && f < STALL + 13;
        if (!stalled) await admit(f === STALL + 13 ? AWAY : FRAME);
        await render();
        const c = await node.counts(); frames.push(Number(c.arrived - c.next));
      }
      context.resume(); await rendering;
      return { before, after: await node.counts(), frames, ledger: await s.send({}) };
    `));
    const { before, after } = r, delta = name => Number(BigInt(after[name]) - BigInt(before[name]));
    assert.equal(delta('idle'), 0, 'the output does not stop');
    assert(delta('lateBatches') >= 1 && delta('lateBatches') <= 13, `the late counter rises by the batches that missed: ${delta('lateBatches')}`);
    assert.equal(after.repeated, '0', 'nothing plays twice');
    assert.deepEqual(after.keys.sort(), r.ledger.keys.sort(), 'each cue delivered starts once, by key');
    // The lead, read after each frame, is in the rule's band before the stall and again within
    // 500 ms of audio (32 frames) of the return, and stays: a tick of the delay as the clock
    // decides it, which read between renders is from DELAY − 2 up to DELAY + 1.
    const [low, high] = [DELAY - 2, DELAY + 1], within = l => l >= low && l <= high;
    assert(r.frames.slice(10, 60).every(within), `the lead holds its band before the stall: ${r.frames.slice(10, 60)}`);
    const back = 60 + 13, settled = r.frames.findIndex((_, i) => i >= back && r.frames.slice(i).every(within));
    assert(settled >= 0 && settled - back <= 32, `the clock resynchronizes within 32 frames of the return: ${r.frames.slice(back)}`);
    return { late: delta('lateBatches'), starved: delta('starved'), held: delta('held'), resyncs: delta('resyncs'), settledFrames: settled - back, settledMs: (settled - back) * 16, band: [low, high], leads: r.frames.slice(55, 110) };
  });
  // 5. Before a gesture, hidden, paused: nothing renders from the wall clock, and output resumes.
  await check('lifecycle', async page => {
    await page.goto(`${origin}/sounding/check/index.html`);
    const before = plain(await evaluate(page, 'const ledger = await until(() => s.send({}), l => l.dropped >= 1, 15000); return { counts: await s.node.counts(), ledger };'));
    assert.equal(before.counts.frames, '0', 'no sample is rendered before a gesture');
    assert(before.ledger.dropped >= 1, 'cues before the gesture are dropped and counted');
    await page.locator('canvas').click();
    const r = plain(await evaluate(page, `
      const t0 = performance.now(); await until(s.node.counts, c => c.frames > 0n);
      const gesture = performance.now() - t0;
      await until(game.state, st => st.tick % 600 >= 80 && st.tick % 600 <= 300, 15000);
      hide(true); await sleep(200); const hidden = await s.node.counts(); await sleep(1000); const still = await s.node.counts();
      const away = await game.state(); hide(false); const t1 = performance.now();
      await until(s.node.counts, c => c.frames > still.frames + 256n); const returned = performance.now() - t1;
      const back = await game.state();
      const { encode, argumentsShape } = await import('./worker.mjs');
      const args = paused => ({ name: 'Arguments', 0: [...encode({ bodies: 64, rest: false, panic_at: 0n, paused }, argumentsShape)] });
      await game.input(args(true)); await sleep(300); const paused = await s.node.counts(); await sleep(500); const stillPaused = await s.node.counts();
      await game.input(args(false)); const t2 = performance.now();
      await until(s.node.counts, c => c.ticks > stillPaused.ticks + 2n); const unpaused = performance.now() - t2;
      // A context the browser closes is opened again, with the sounds it held, and its latency reported.
      const first = s.node; s.context.close(); const t3 = performance.now();
      await until(() => s.node !== first && s.openings.length, n => n >= 2);
      await until(s.node.counts, c => c.frames > 0n); const reopened = performance.now() - t3; await sleep(250);
      return { gesture, hidden, still, away: away.tick, back: back.tick, returned, paused, stillPaused, unpaused, reopened, openings: s.openings };
    `));
    assert.equal(r.still.frames, r.hidden.frames, 'no sample is rendered while hidden');
    assert(r.back - r.away <= 8, `time away is not played: ${r.back - r.away} ticks on return`);
    assert.equal(r.stillPaused.ticks, r.paused.ticks, 'no tick is rendered while the world is paused');
    assert(BigInt(r.stillPaused.idle) > BigInt(r.paused.idle), 'a pause is silence');
    for (const [what, ms] of [['gesture', r.gesture], ['return', r.returned], ['unpause', r.unpaused], ['reopening', r.reopened]]) assert(ms <= 300, `output resumes within 300 ms of the ${what}: ${ms}`);
    assert(r.openings.length === 2 && r.openings.every(o => o.baseLatency > 0), 'each opening reports its latency');
    return { gestureMs: r.gesture, returnMs: r.returned, unpauseMs: r.unpaused, reopenMs: r.reopened, dropped: before.ledger.dropped, openings: r.openings };
  });
  // 5a. A gesture made as the page says it is ready, before its context exists, opens the output once it does; a cue
  // raised before then waits for it and is heard, not dropped. The gesture is a key on the canvas, which the game hears too.
  await check('early', async page => {
    await listening(page);
    await page.addInitScript(() => {
      let value; Object.defineProperty(window, 'game', { configurable: true, get: () => value, set(started) {
        value = started; started.then(() => { const canvas = document.querySelector('canvas'); for (const type of ['keydown', 'keyup']) canvas.dispatchEvent(new KeyboardEvent(type, { code: 'Space', bubbles: true })); });
      } });
    });
    await page.goto(`${origin}/sounding/check/index.html`);
    const r = plain(await evaluate(page, `
      await until(() => s.context.state, state => state === 'running');
      return { ledger: await until(() => s.send({}), l => l.cues >= 1, 15000), openings: s.openings.length };
    `));
    assert.equal(r.ledger.dropped, 0, `a cue raised before the context existed is kept for it, not dropped: ${r.ledger.dropped} dropped`);
    // The game runs on, raising cues: wait until the worklet played the ones delivered then, and read what it was delivered since.
    const read = plain(await evaluate(page, 'const c = await until(s.node.counts, c => arg.every(k => c.keys.includes(k)), 15000); return { played: c.keys, delivered: (await s.send({})).keys };', r.ledger.keys));
    assert(read.played.every(k => read.delivered.includes(k)), `and the worklet plays only keys delivered: ${JSON.stringify(read)}`);
    assert.deepEqual((await listeners(page)).filter(l => /^window:(pointerdown|pointerup|keydown)$/.test(l)), [], 'the gate, once served, holds no listener');
    return { ledger: { cues: r.ledger.cues, dropped: r.ledger.dropped }, openings: r.openings };
  });
  // 5c. Closing a page whose context waits for an animation frame that does not come (one stubbed for the check)
  // makes none, and ends the worker; a watchdog of ten seconds bounds it.
  await check('close', async page => {
    await page.addInitScript(() => { window.requestAnimationFrame = () => 0; });
    // The page's sound exists, its context waiting for the frame, once it asks for its mixer.
    const made = page.waitForRequest(/mixer\.wasm$/, { timeout: 60000 });
    await page.goto(`${origin}/sounding/check/index.html`);
    await made;
    const r = await page.evaluate(async () => {
      const game = await window.game, hidden = document.hidden, begin = performance.now();
      await Promise.race([game.close(), new Promise((_, no) => setTimeout(() => no(Error('close did not resolve within 10 s')), 10000))]);
      return { hidden, ms: performance.now() - begin };
    });
    assert.equal(r.hidden, false, 'the page shows, so its context waits for a frame');
    for (let i = 0; i < 200 && page.workers().length; i++) await new Promise(resolve => setTimeout(resolve, 50));
    assert.deepEqual(page.workers().map(w => w.url()), [], 'closing ends the worker');
    return { closeMs: r.ms };
  });
  // 5d. Closing while sound's module is still on its way does not wait for it: the worker ends and no listener of the
  // host's remains. The module, once it arrives, starts nothing; one that fails to arrive says nothing of a closed game.
  for (const arrival of ['arrives', 'fails']) await check(`close-held-${arrival}`, async page => {
    const seen = await watched(page), held = await hold(page, /\/sounding\/check\/sound\.mjs$/);
    await page.goto(`${origin}/sounding/check/index.html`);
    await within(held.requested, 'sound\'s module is asked for');
    assert((await listeners(page)).includes('canvas:pointerdown'), 'the host listens before it closes');
    const ms = await page.evaluate(async () => {
      const game = await window.game, begin = performance.now();
      await Promise.race([game.close(), new Promise((_, no) => setTimeout(() => no(Error('close did not resolve within 10 s')), 10000))]);
      return performance.now() - begin;
    });
    for (let i = 0; i < 200 && page.workers().length; i++) await new Promise(resolve => setTimeout(resolve, 50));
    assert.deepEqual(page.workers().map(w => w.url()), [], 'closing ends the worker');
    assert.deepEqual((await listeners(page)).filter(l => HOST.has(l.split(':').at(-1))), [], 'and leaves no listener of the host');
    held.release(arrival);
    // Once the module has arrived or failed, a task and two frames: what its continuation would start has begun.
    const outcome = await page.evaluate(async () => {
      const outcome = await import('/sounding/check/sound.mjs').then(() => 'arrived', () => 'failed');
      await new Promise(resolve => setTimeout(resolve)); await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      return outcome;
    });
    assert.equal(outcome, arrival === 'arrives' ? 'arrived' : 'failed', 'the held module is answered as the check says');
    const after = await page.evaluate(() => ({ contexts: window.contexts, said: window.said }));
    assert.deepEqual([seen.mixer, after.contexts], [[], 0], 'sound\'s module that arrives after closing starts nothing');
    assert.deepEqual([after.said.filter(s => /sound/.test(s)), seen.errors], [[], []], 'and one that fails says nothing of a closed game');
    return { closeMs: ms };
  });
  // 5e. Sound's module that does not load while the game is open is a refusal said once, with its fix; closing then ends all.
  for (const callback of [true, false]) await check(callback ? 'sound-refused' : 'sound-console', async page => {
    const logged = []; page.on('console', message => { if (message.type() === 'error' && /the game.s sound did not load/.test(message.text())) logged.push(message.text()); });
    if (!callback) await page.route('**/sounding/check/index.html', async route => {
      const response = await route.fetch(), html = await response.text();
      const from = 'onError: message => { status.textContent = message; },';
      assert(html.includes(from), 'the check page supplies an error callback');
      await route.fulfill({ response, body: html.replace(from, '') });
    });
    const seen = await watched(page), held = await hold(page, /\/sounding\/check\/sound\.mjs$/);
    held.release('fails');
    await page.goto(`${origin}/sounding/check/index.html`);
    await page.evaluate(() => window.game);
    await page.evaluate(() => import('./sound.mjs').catch(() => {}));
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const said = callback ? (await page.evaluate(() => window.said)).filter(s => /sound/.test(s)) : logged;
    assert(said.length === 1 && /^the game's sound did not load \(.*\); fix: serve sound\.mjs beside host\.mjs/.test(said[0]), `a module that does not load is said once, with its fix: ${JSON.stringify(said)}`);
    assert.deepEqual(seen.errors, [], 'and nowhere else');
    await page.evaluate(async () => (await window.game).close());
    for (let i = 0; i < 200 && page.workers().length; i++) await new Promise(resolve => setTimeout(resolve, 50));
    assert.deepEqual([page.workers().length, (await listeners(page)).filter(l => HOST.has(l.split(':').at(-1)))], [0, []], 'closing then ends the worker and the host\'s listeners');
    return { said: said[0] };
  });
  // 5f. A page the visitor used before `open` began opens its output with no gesture after; its gate never listens.
  await check('activated', async page => {
    await listening(page);
    const held = await hold(page, /\/sounding\/check\/host\.mjs$/);
    await page.goto(`${origin}/sounding/check/index.html`, { waitUntil: 'commit' });
    await within(held.requested, 'the host is asked for');
    // A key, not a click: a click leaves the driver's own listeners on the window.
    await page.keyboard.press('KeyA');
    assert(await page.evaluate(() => navigator.userActivation.hasBeenActive), 'the key before open activates the page');
    held.release('arrives');
    await page.waitForFunction(() => window.game);
    const r = await evaluate(page, 'return (await until(() => [s.context?.state, s.openings.length], ([state, n]) => state === \'running\' && n >= 1))[1];');
    assert.deepEqual((await listeners(page)).filter(l => /^window:(pointerdown|pointerup|keydown)$/.test(l)), [], 'the gate, open from the start, holds no listener');
    return { openings: r };
  });
  // 5b. The session's lifecycle is the sound's: its suspension, its closing, and an opening while hidden.
  await check('owner', async page => {
    await live(page, origin);
    const r = plain(await evaluate(page, `
      await until(s.node.counts, c => c.frames > 0n);
      await game.suspend(true); await sleep(300); const a = await s.node.counts(); await sleep(500); const b = await s.node.counts();
      const state = s.context.state; await game.suspend(false); const t0 = performance.now();
      await until(s.node.counts, c => c.frames > b.frames + 256n); const resumed = performance.now() - t0;
      // A context the browser closes while the page is hidden is opened again; its history begins then.
      hide(true); await sleep(100); const first = s.node; s.context.close();
      await until(() => s.node !== first, x => x); await sleep(300); hide(false); const t1 = performance.now();
      const back = await until(s.node.counts, c => c.frames > 256n || c.refusals > 0n); const shown = performance.now() - t1;
      const context = s.context; await game.close(); await sleep(100);
      return { a, b, state, resumed, back, shown, refusals: s.refusals, closed: context.state };
    `));
    assert(r.a.frames === r.b.frames && r.state === 'suspended', `a suspended session's output renders nothing: ${r.a.frames} then ${r.b.frames}, ${r.state}`);
    assert(r.resumed <= 300, `output resumes within 300 ms of the session's: ${r.resumed}`);
    assert(r.back.refusals === '0' && r.refusals.length === 0 && r.shown <= 300, `an opening while hidden begins its history, so the page plays when it shows: ${r.refusals[0] ?? r.shown}`);
    assert.equal(r.closed, 'closed', 'closing the game closes its context');
    return { resumeMs: r.resumed, shownMs: r.shown };
  });
  // 6. A silent game fetches nothing of sound.
  await check('silent', async page => {
    const before = served.length;
    await page.goto(`${origin}/check/index.html?held`);
    const sound = await page.evaluate(async () => { const game = await window.game; await game.advance(60); return game.sound(); }).catch(String);
    const fetched = served.slice(before);
    assert.deepEqual(fetched.filter(p => /sound(-worker)?\.mjs|worklet\.mjs|mixer\.wasm/.test(p)), [], 'a silent game fetches no sound');
    assert(fetched.some(p => p.endsWith('/fixture.wasm')) && sound === null, `the silent page ran, with no sound: ${sound}`);
    return { fetched: fetched.length };
  });
  // 7. No allocation on the audio thread: native, where an allocator can be counted (game/web/sounding/tests/alloc.rs).
  // The page's sound message, through the delivery's bundles.
  const { ownedCases } = await import('./messages.mjs'), table = JSON.parse(await readFile('game/web/messages.json', 'utf8'));
  await check('messages', page => ownedCases({ page, origin, served }, table, 'sound'));
  // 8. A refusal raised on the audio thread reaches the page once, with the audio crate's sentence
  // (in a delivery, its code and arguments, and the sidecar's sentence), and the game goes on
  // silent: its ticks run and its picture is drawn.
  const refused = async (page, raw) => plain(await evaluate(page, `
    await game.advance(30); await s.send({ raw: arg }); await s.send({ raw: arg });
    await until(() => s.refusals.length, n => n >= 1); await game.advance(30); await sleep(300);
    const drawn = await game.draw(1);
    return { refusals: s.refusals, tick: (await game.state()).tick, drawn: drawn.report.tick, status: document.querySelector('#status').textContent, counts: await s.node.counts() };
  `, raw));
  const reopen = async page => {
    await page.reload(); await page.evaluate(() => window.game); await page.locator('canvas').click();
    await evaluate(page, 'await until(() => s.openings.length, n => n >= 1);');
  };
  const u = (n, bytes) => [...new Uint8Array(new BigUint64Array([BigInt(n)]).buffer)].slice(0, bytes);
  // A batch's head: the wire's version, a history, the sample rate, a tick rate, the first sequence, a count.
  const head = (history, hz, count) => [...u(1, 4), ...u(history, 8), ...u(48000, 4), ...u(hz, 4), ...u(0, 8), ...u(count, 4)];
  await check('refusal', async page => {
    await live(page, origin, '?held');
    const garbage = await refused(page, [1, 2, 3]);
    assert.equal(garbage.refusals.length, 1, 'a refusal is reported once');
    assert.match(garbage.refusals[0], /^the bytes are not a batch of audio commands: /, 'with the sentence');
    assert(garbage.tick >= 60 && garbage.drawn === garbage.tick && garbage.status === 'Ready', 'the game goes on, and is drawn');
    await reopen(page);
    // A history at 30 ticks a second, which the player's renders at 60 refuse.
    const rate = await refused(page, [...head(99, 30, 1), ...u(0, 8), ...u(0, 4), 8]);
    assert.equal(rate.refusals.length, 1, 'a refused render is reported once');
    assert.match(rate.refusals[0], /^the history ticks at 30, not 60: a new tick rate begins a new history$/, 'with the mixer\'s sentence');
    assert(rate.tick >= 60 && rate.drawn === rate.tick && rate.status === 'Ready', 'the game goes on, and is drawn');
    await reopen(page);
    // A new history whose second command is a second `History`: the command is named.
    const twice = await refused(page, [...head(99, 60, 2), ...u(5, 8), ...u(0, 4), 8, ...u(5, 8), ...u(0, 4), 8]);
    assert.equal(twice.refusals.length, 1, 'a refused command is reported once');
    assert.match(twice.refusals[0], /^the command at sequence 1, for tick 5, is refused: a `History` is the first command of its history's first batch$/, 'naming the command');
    assert(twice.tick >= 60 && twice.drawn === twice.tick && twice.status === 'Ready', 'the game goes on, and is drawn');
    return { batch: garbage.refusals[0], render: rate.refusals[0], command: twice.refusals[0] };
  });
  return { results, record };
}
