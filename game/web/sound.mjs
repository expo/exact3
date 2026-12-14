// The page's part of sound (LLP 1183.000 F8), fetched only by a game that registers it:
// `page` is the one owner of the AudioContext: its gesture, visibility, suspension, closing and reopening.
import { decodeRefusal, readSidecar } from './refusal.mjs';
/** A page session's reading of refusals from the audio thread: a development build's sentence, or a code and its
 * arguments, whose sentence is the sidecar's, fetched at the session's first and kept across its reopenings. */
export const sentences = (load = () => readSidecar(new URL('./refusals.json', import.meta.url))) => {
  let table;
  return async bytes => {
    if (bytes[0] !== 0) return new TextDecoder().decode(bytes);
    try { const read = await (table ??= load()); return decodeRefusal(bytes, read).replace(/0x[0-9a-f]{16}/g, id => read.names?.[id] ? `\`${read.names[id]}\`` : id); }
    catch { table = undefined; return `${new TextDecoder().decode(bytes.subarray(1, 6))}: the refusal table could not be read; fix: reload the page`; }
  };
};
/** The ticks the live clock stays behind the newest it holds: the worker's measured jitter is one tick of
 * lead, wherever in the worker's period the clock decides, and one more is the tick it renders. */
export const DELAY = 2;

/** A mixer node on a context, on the live clock or the held one, and the port its batches arrive on. */
export async function mixer(context, module, sounds, hz, held, sentence, current = () => true) {
  await context.audioWorklet.addModule(new URL('./worklet.mjs', import.meta.url));
  if (!current()) return null;
  const node = new AudioWorkletNode(context, 'exact-mixer', { numberOfInputs: 0, outputChannelCount: [2],
    processorOptions: { module, sounds, rate: context.sampleRate, hz, delay: DELAY, held } });
  const channel = new MessageChannel();
  node.port.postMessage({ port: channel.port1 }, [channel.port1]);
  node.connect(context.destination);
  node.port.onmessage = ({ data }) => {
    if (data.refused) sentence(data.refused.subarray(0, data.length)).then(text => node.onrefused?.(text));
  };
  // Test mixer seam.
  return { node, port: channel.port2 };
}

/** The page's sound, returned at once. Its mixer module and the game's sounds are fetched at once; its context is made
 * after the page's next animation frame, at once while hidden, or when the page hides first, since making one can hold
 * the page's thread a fifth of a second; closing first makes none. A gesture is the gate's (`host.mjs`), heard from the
 * start: one made before the context exists opens the output once it does. `ready` resolves to this once the context's
 * output is linked to the worker, or it was closed before. */
export function page(request, listen, held, gate, settings) {
  let volume = settings?.volumes.master ?? 1000;
  const abort = new AbortController();
  const refusals = [], openings = [], sentence = sentences(() => readSidecar(new URL('./refusals.json', import.meta.url), abort.signal));
  let module, sounds, hz, context, node, linked, told, reported, begin, gestured = gate.gestured, suspended = false, closed = false, closing;
  const send = value => closed ? Promise.reject(Error('sound closed; fix: open a new game')) : request('sound', { value }, value.port ? [value.port] : []);
  const loaded = Promise.all([WebAssembly.compileStreaming(fetch(new URL('./mixer.wasm', import.meta.url), { signal: abort.signal })), request('sound', { value: { sounds: true } })])
    .then(([compiled, read]) => { if (closed) return; module = compiled; ({ sounds, hz } = read); });
  // The output runs after a gesture, while the page shows and the session is not suspended; nothing else runs or stops it.
  const apply = async () => {
    if (closed || !node) return;
    const opened = context;
    const run = gestured && !document.hidden && !suspended && !closed;
    node.port.postMessage({ hidden: !run });
    if (!run) return context.suspend();
    // A resume the browser refuses leaves the output suspended for the gate's next gesture, served once it runs (`host.mjs`).
    await opened.resume().catch(() => {});
    if (closed || opened !== context || opened.state !== 'running') return;
    gate.serve?.();
    if (reported === context) return;
    // The output's latency is known once audio flows: read again after 200 ms.
    const opening = { baseLatency: context.baseLatency, outputLatency: context.outputLatency, sampleRate: context.sampleRate }, now = reported = context;
    openings.push(opening); setTimeout(() => { if (!closed && context === now) opening.outputLatency = now.outputLatency; }, 200);
  };
  // The worker opens the output once a gesture was made and a context linked, once a context: with the context's port
  // when the gesture came first, so no tick between the two is taken from a linked output that is not open.
  const tell = async port => {
    if (closed) return;
    const opened = context;
    const opening = gestured && linked && told !== linked;
    if (opening) told = linked;
    if (port || opening) await send({ ...port && { port }, ...opening && { open: linked.sampleRate } });
    if (!closed && opened === context) await apply();
  };
  // A context that the browser closes is opened again, with the sounds it holds; once gestured, each
  // opening begins the stream's history, whether or not the page shows.
  const open = async () => {
    const opened = context = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
    const current = () => !closed && context === opened;
    if (opened.state === 'running') await opened.suspend();
    if (!current()) return;
    // A context whose worklet does not load is closed, first or on reopening; the error is still said.
    const made = await mixer(opened, module, sounds, hz, held, sentence, current).catch(error => { if (current()) { context = undefined; opened.close().catch(() => {}); } throw error; });
    if (!current()) { made?.node.disconnect(); made?.port.close(); return; }
    node = made.node; node.port.postMessage({ held, volume }); node.onrefused = text => { refusals.push(text); console.error(text); };
    opened.onstatechange = () => { if (opened.state === 'closed' && current()) { opened.onstatechange = null; node.disconnect(); node = null; linked = null; open().catch(report); } };
    linked = opened; await tell(made.port);
  };
  const shown = new Promise(go => {
    if (document.hidden) return go();
    const frame = requestAnimationFrame(() => go());
    begin = () => { cancelAnimationFrame(frame); go(); };
  });
  const report = error => { if (!closed) console.error(`${error}; fix: reload the game to reopen sound`); };
  gate.wake = () => { if (closed) return; if (gestured) return void apply().catch(report); gestured = true; tell().catch(report); };
  listen(document, 'visibilitychange', () => { if (document.hidden) begin?.(); });
  listen(document, 'visibilitychange', () => { apply().catch(report); });
  listen(navigator.mediaDevices ?? window, 'devicechange', () => context && openings.push({ baseLatency: context.baseLatency, outputLatency: context.outputLatency, device: true }));
  const controller = {
    refusals, openings, send, mixer: (on, held) => loaded.then(() => mixer(on, module, sounds, hz, held, sentence)),
    get context() { return context; }, get node() { return node; },
    volume(name, level) {
      if (closed) throw Error('sound closed; fix: open a new game');
      if (name !== 'master' && settings) return;
      if (name !== 'master' || !Number.isInteger(level) || level < 0 || level > 1000) throw Error('invalid volume; fix: set master to an integer from 0 through 1000');
      volume = level;
      node?.port.postMessage({ volume });
    },
    clock: value => { if (closed) return; held = value; node?.port.postMessage({ held: value }); },
    suspend: value => { suspended = value; return apply(); },
    close: () => {
      if (closed) return closing;
      closed = true; abort.abort(); gate.wake = null; begin?.();
      if (context) context.onstatechange = null;
      node?.disconnect(); node?.port.close();
      return closing = context?.close() ?? Promise.resolve();
    },
  };
  controller.ready = Promise.all([loaded, shown]).then(() => closed || open()).then(() => controller);
  controller.ready.catch(report);
  return controller;
}
