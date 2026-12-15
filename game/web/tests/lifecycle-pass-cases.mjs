import { recoveryCases } from './lifecycle-recovery-cases.mjs';
import { check, compile, deferred, gameWorker, pageHost, settled, turns } from './lifecycle-cases.mjs';

export const cases = {
  ...recoveryCases,
  async inputCapacity(s) {
    const codec = compile(s.wire, { BRIDGE: true }, '({ encode, encodedSize })');
    const h = await pageHost(s.host, { flags: { BRIDGE: true, EMBED: true }, embed: s.embed,
      env: { ...codec, bridgeWire: {}, decode: () => [{ kind: 5 }] } });
    const receive = data => h.instance().onmessage({ data });
    const inputs = () => h.messages.filter(message => message.type === 'input');
    try {
      receive({ type: 'published', history: 1, bytes: [] });
      check(await h.game.ready, 'the generated embed is ready');
      for (const [count, value] of [[64, 'x'], [32, 'x'.repeat(2044)]]) {
        const before = inputs().length;
        for (let i = 0; i < count; i++) await h.game.send('commands', value);
        const error = await h.game.send('commands', 'retry').then(() => null, reason => reason);
        check(error?.code === 'game.input-capacity' && error.topic === 'commands', 'full tick identifies its topic');
        check(inputs().length === before + count, 'refusal posted nothing');
        receive({ type: 'inputTaken', through: inputs().at(-1).id });
        await h.game.send('commands', 'retry');
        check(inputs().length === before + count + 1, 'the same send crosses on explicit retry');
        receive({ type: 'inputTaken', through: inputs().at(-1).id });
      }
    } finally { await h.game.close(); h.remove(); }
  },
  async refusals(s) {
    for (const bridge of [false, true]) for (const mounted of [false, true]) for (const callback of [false, true]) {
      const h = await pageHost(s.host, { flags: { BRIDGE: bridge, EMBED: mounted }, embed: mounted && s.embed, callback, refuse: true });
      try {
        h.resize(9000); await turns(); h.resize(9001); await turns();
        check(h.errors.length === 2 && h.errors[0].includes('9000') && h.errors[1].includes('9001'), `both refusals reported: bridge=${bridge}, mount=${mounted}, callback=${callback}: ${h.errors}`);
        h.instance().onmessage({ data: { type: 'failure', error: 'fatal' } });
        h.instance().onmessage({ data: { type: 'failure', error: 'fatal' } });
        check(h.errors.filter(e => e === 'fatal').length === 1, 'one report for a fatal failure');
      } finally { await h.game.close(); h.remove(); }
    }
  },
  async closeDuringResize(s) {
    const options = { flags: { EMBED: true }, embed: s.embed };
    for (const delayStop of [false, true]) {
      let expire, terminations = 0;
      const env = {
        setTimeout(fn, ms) { check(ms === 250, 'stop timeout'); expire = fn; return 1; },
        clearTimeout() { expire = undefined; },
      };
      const hold = ['resize', 'input'];
      if (delayStop) hold.push('stop');
      const h = await pageHost(s.host, {
        flags: { EMBED: true, BRIDGE: true }, embed: s.embed, hold, onTerminate: () => terminations++,
        env: { ...env, bridgeWire: {}, decode: () => [{kind:5}] },
      });
      try {
        h.instance().onmessage({ data: { type: 'published', history: 1, bytes: [] } });
        check(await h.game.ready, 'mount started');
        const results = [];
        const watch = promise => promise.then(() => results.push('success'), e => results.push(String(e)));
        watch(h.game.send('commands', 'update'));
        watch(h.game.renderScale({ renderScale: 0.75 }));
        watch(h.game.renderScale({ renderScale: 0.5 }));
        await turns();
        check(h.replies.length === 2, 'a send and one resize in flight and one queued');
        h.game.close(); h.game.close();
        await turns();
        if (delayStop) { expire(); await turns(); }
        check(results.length === 3 && results.every(e => /cancelled|closed/.test(e)), 'retired requests must reject');
        for (const reply of h.replies) reply();
        await turns();
        check(results.length === 3 && !h.errors.length, 'late answers are ignored');
        check(terminations === 1, 'retire once');
      } finally { h.game.close(); h.remove(); }
    }
    const cold = await pageHost(s.host, { ...options, delayStart: true });
    cold.game.close(); cold.replies[0]();
    check(await cold.game.ready === false, 'closed start stays cancelled');
    cold.remove();
    const fresh = await pageHost(s.host, options);
    try {
      check(await fresh.game.ready, 'next mount started');
      check((await fresh.game.renderScale({ renderScale: 0.5 })).ratio === 0.5, 'next mount resizes');
    } finally { fresh.game.close(); fresh.remove(); }
  },
  async closedControls(s) {
    let encoded = 0;
    const h = await pageHost(s.host, { flags: { BRIDGE: true }, encoded: () => encoded++ });
    try {
      await h.game.close(); const count = h.messages.length;
      for (const [name, args] of [['release', ['move']], ['press', ['move']], ['press', ['move']], ['press', ['unknown']], ['release', ['unknown']], ['send', ['commands', 'text']], ['send', ['unknown', null]]]) {
        let error;
        try { await h.game[name](...args); } catch (e) { error = String(e); }
        check(/session closed/.test(error), `closed ${name} refuses first: ${error}`);
      }
      check(encoded === 0 && h.messages.length === count, 'closed controls encode and post nothing');
    } finally { h.remove(); }
  },
  async fifthLoss(s) {
    const w = gameWorker(s.worker, { losses: 6 });
    const id = w.send('start', { canvas: {}, facts: { width: 100, height: 100, ratio: 1 }, options: { held: true } });
    await turns(); await turns();
    check(/lost five times/.test(w.reply(id)?.error), 'fifth loss refuses startup: ' + JSON.stringify({ reply: w.reply(id), recovered: w.recovered(), submits: w.submits(), messages: w.messages }));
    check(w.recovered() === 4 && w.submits() === 5, 'five attempts and four recoveries'); await w.stop();
  },
  async picturedRest(s) {
    for (const assets of [false, true]) {
      const w = gameWorker(s.worker, { rest: true, flags: { ASSETS: assets }, modules: { './assets.mjs': s.assets } });
      await w.start(); w.frame(); await turns();
      w.send('suspend', { value: true }); await turns(); const before = w.submits();
      w.raw.destroy(); await turns();
      check(w.submits() === before, `suspended recovery submits no uploads or draws: assets=${assets}`);
      w.send('suspend', { value: false }); await turns(); w.frame(); await turns();
      check(w.recovered() === 1 && w.submits() === before + (assets ? 2 : 1), 'resume pays exactly one upload and one owed frame');
      const resumed = w.submits(); w.frame(); await turns();
      check(w.submits() === resumed, 'a resting world pays the owed frame once'); await w.stop();
    }
  },
  async startupDevice(s) {
    for (const stage of ['answered', 'unanswered']) {
      const compiled = deferred(), asked = deferred(), events = [];
      const w = gameWorker(s.worker, { compiled, asked: asked.promise, events });
      w.send('start', { canvas: {}, facts: {}, options: {} }); await turns();
      if (stage === 'answered') { asked.resolve(w.raw); await turns(); }
      const stop = w.send('stop');
      check(w.reply(stop), 'stop replies without waiting for an unanswered browser request');
      if (stage === 'answered') check(events.indexOf('destroy') >= 0 && events.indexOf('destroy') < events.indexOf('reply:' + stop), 'answered device destroyed before stop reply');
      asked.resolve(w.raw); compiled.resolve({}); await turns();
      check(events.includes('destroy'), 'late device destroyed if its continuation can still run');
      check(!w.calls.length, 'closed startup constructs no session');
    }
  },
  async diagnosticClose(s) {
    const w = gameWorker(s.worker, { typed: true, refusalSource: s.refusal }); await w.start(true);
    const refusal = w.send('load', { bytes: [] }); await turns(); const stop = w.send('stop'); await turns();
    check(w.reply(stop) && w.reply(refusal), 'close retires a stalled diagnostic without firing its deadline');
    check(w.fetches.filter(f => f.url.includes('.json')).every(f => f.init.signal.aborted), 'diagnostic reads are aborted after close');
    check(!w.calls.some(([, freed]) => freed), 'stalled diagnostic calls no freed wasm');
  },
  async assetTransfer(s) {
    for (const close of [false, true]) {
      const lifetime = new AbortController();
      let requested = 0, cancelled = 0, reading = 0, shown = false, failure;
      const bodies = deferred();
      const env = { fetch: (url, init) => {
        requested++;
        init.signal.addEventListener('abort', () => cancelled++, { once: true });
        return fetch(new URL(new URL(url).pathname, location.origin), init).then(response => ({
          ok: response.ok,
          arrayBuffer() { if (++reading === 2) bodies.resolve(); return response.arrayBuffer(); },
        }));
      } };
      const { make, arrive } = compile(s.assets, env, '({ make, arrive })');
      const h = { pointer: 1, signal: lifetime.signal,
        current() { if (lifetime.signal.aborted) throw Error('stopped'); }, wait: value => value,
        device: { generation: () => 1, lost: () => new Promise(() => {}), poll: () => [] },
        decodeReplies: value => value, wasm: { pictures_facts: () => 1n, arrived: () => true },
        output: () => new Uint8Array(), put() {}, invoke() {},
      };
      const pending = make(h, new Uint8Array()).then(() => arrive(null, async () => { shown = true; return {}; })).catch(error => { failure = error; });
      if (close) { await bodies.promise; lifetime.abort(); }
      await pending;
      check(close ? cancelled === 2 && !shown : !failure && shown, close ? 'closing cancels real streaming fetches' : 'six-second streaming bodies reach the first picture');
      check(requested === 2, 'facts and catalogue requested');
    }
  },
  async assetProgress(s) {
    for (const close of [false, true]) {
      let now = 0, aborted = 0, started = false;
      const timeouts = [], bodies = [], lifetime = new AbortController();
      const env = {
        AbortSignal: { any: AbortSignal.any.bind(AbortSignal), timeout: ms => { const c = new AbortController(); timeouts.push({ at: now + ms, c }); return c.signal; } },
        fetch: async (url, { signal }) => {
          const body = deferred(); bodies.push(body);
          signal.addEventListener('abort', () => { aborted++; body.reject(Error('aborted')); }, { once: true });
          return { ok: true, arrayBuffer: () => body.promise };
        },
      };
      const { make, arrive } = compile(s.assets, env, '({ make, arrive })');
      const host = { pointer: 1, signal: lifetime.signal, current() { if (lifetime.signal.aborted) throw Error('stopped'); }, wait: work => work,
        device: { generation: () => 1, lost: () => new Promise(() => {}), poll: () => [] }, decodeReplies: value => value,
        wasm: { pictures_facts: () => 1n, arrived: () => true }, output: () => new Uint8Array(), put() {}, invoke() {},
      };
      let error;
      const pending = make(host, new Uint8Array()).then(() => arrive(null, async () => { started = true; return {}; })).catch(e => { error = e; });
      await turns();
      // Six explicit seconds of transfer progress; no elapsed-time assertion on a shared host.
      for (let second = 1; second <= 6; second++) { now = second * 1000; for (const t of timeouts) if (t.at <= now) t.c.abort(); await turns(); }
      if (close) { lifetime.abort(); await turns(); check(aborted === 2, 'close aborts both pending asset bodies'); }
      else for (const body of bodies) body.resolve(new Uint8Array(8).buffer);
      await pending;
      check(close ? aborted === 2 && !started : !error && started && aborted === 0, close ? 'close cancels an arriving body' : 'a body arriving beyond five seconds starts the game');
    }
  },
};

export async function startup(s, variant, target = -1) {
  const pauses = [], gate = deferred();
  const w = gameWorker(variant.source, {
    flags: variant.flags, modules: variant.modules, bundle: variant.bundle, typed: variant.typed, sidecars: true, refusalSource: variant.refusalSource, earlyLoss: variant.earlyLoss,
    env: { pause: (id, value) => { const index = pauses.length; pauses.push(id); return index === target ? Promise.resolve(value).then(result => gate.promise.then(() => result)) : value; } },
  });
  const id = w.send('start', { canvas: new OffscreenCanvas(100, 100), facts: { width: 100, height: 100, ratio: 1 }, options: { held: false, bridge: [true, false, false], stored: variant.stored } });
  for (let n = 0; n < 8 && !w.reply(id) && (target < 0 || pauses.length <= target); n++) await turns();
  if (target < 0) check(w.reply(id) && !w.reply(id).error, 'enumerated startup succeeds: ' + JSON.stringify(w.reply(id)));
  else check(pauses.length > target, 'enumerated await reached: ' + target);
  const startedPauses = pauses.slice();
  const posted = { type: 'state', id: 900000 };
  await w.stop(); gate.resolve(); await turns(); await turns();
  let callbackError;
  for (const callback of w.registered) { try { callback(1); } catch (error) { callbackError ??= error; } }
  w.env.onmessage({ data: posted }); w.send('sound', { value: { sounds: true } }); w.send('publishedAck', { history: 0 });
  await turns(); await turns();
  check(!w.calls.some(([, freed]) => freed), `no wasm after free at await ${target} (${pauses[target]}): ${JSON.stringify(w.calls.filter(([, freed]) => freed))}`);
  if (callbackError) throw callbackError;
  return { pauses: startedPauses, callbacks: w.registered.length, timers: w.timed.length, messages: 3, afterFree: w.calls.filter(([, freed]) => freed).length };
}
