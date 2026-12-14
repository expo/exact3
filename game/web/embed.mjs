import { open } from './host.mjs';
import { publications } from './schema.mjs';
import { publication } from './plain.mjs';

const textBytes = value => new TextEncoder().encode(value).length;

/** Mounts one built world and returns its non-waiting page boundary. */
export function mount(canvas, options = {}) {
  let closed = false, started = false, failed = false, delivered = false, scheduled = false, calling = false, sequence = 0;
  let next = {}, game, acknowledge, generation = 0, assembling = true;
  const converters = Object.fromEntries(Object.entries(publications).map(([name, shape]) => [name, publication(shape, name).convert]));
  const controller = new AbortController();
  let resolveReady, rejectReady;
  const ready = new Promise((resolve, reject) => { resolveReady = resolve; rejectReady = reject; });
  const report = reason => { if (!closed) (options.onError ?? console.error)(String(reason)); };
  const refuse = reason => { options.onRefused?.(String(reason)); return false; };
  const settle = () => { if (started && delivered && !closed) resolveReady(true); };
  const credit = () => { const done = acknowledge; acknowledge = undefined; done?.(); };
  const deliver = () => {
    scheduled = false;
    if (closed || assembling) return;
    if (failed) return credit(); // a start that failed delivers no record; the worker still gets its credit
    sequence++; calling = true;
    try { options.onRecord?.({ ...next }, sequence); }
    catch (error) { report(error); }
    finally { calling = false; credit(); delivered = true; settle(); }
  };
  const packet = (rows, done, { history, complete }) => {
    if (closed || failed) return done();
    if (history < generation) return done();
    if (history > generation) {
      acknowledge?.(); acknowledge = undefined;
      generation = history; next = {}; assembling = true;
    }
    let changed = false, candidate = { ...next };
    for (const [name, value, withdrawn] of rows) {
      try {
        if (withdrawn) delete candidate[name];
        else candidate[name] = converters[name](value);
        changed = true;
      } catch (error) { report(error); }
    }
    next = candidate;
    if (complete) assembling = false;
    if (assembling || (!changed && !complete)) return done();
    acknowledge = done;
    if (!scheduled) { scheduled = true; requestAnimationFrame(deliver); }
  };
  const { keyTarget, onRecord: _, onError: __, onRefused: ___, ...args } = options;
  if (options.onMessage) args.onMessage = (topic, value) => {
    if (!closed && !failed) options.onMessage(topic, value);
  };
  const opening = open(canvas, { ...args, keyTarget, signal: controller.signal, onPacket: packet, onError: options.onError && report });
  opening.then(opened => { game = opened; started = true; settle(); }, error => { if (!closed) { failed = true; if (!error.reported) report(error); rejectReady(error); } });
  const post = text => {
    if (closed) return refuse('the world is closed; fix: mount a world before posting');
    if (!started || !delivered) return refuse('the world is not ready; fix: wait for ready before posting');
    if (typeof text !== 'string') return refuse('a command is not text; fix: post a string');
    if (textBytes(text) > 65536) return refuse('a command exceeds 65536 bytes; fix: post less text');
    try { game.send(EMBED_COMMAND, text).catch(refuse); return true; }
    catch (error) { return refuse(error); }
  };
  const close = () => {
    if (closed) return;
    closed = true; controller.abort();
    if (!calling) acknowledge?.();
    if (!calling) acknowledge = undefined;
    resolveReady(false);
  };
  const live = () => {
    if (closed) throw Error('the world is closed; fix: mount a world before using it');
    if (!started || !delivered) throw Error('the world is not ready; fix: wait for ready');
    return game;
  };
  return {
    ready, post, close,
    async send(topic, payload) { return live().send(topic, payload); },
    ...(/*embedFrames*/false ? { async onFrame(listener) { return live().onFrame(listener); } } : {}),
    async renderScale(next) { return live().renderScale(next); },
  };
}
