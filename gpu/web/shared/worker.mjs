import { decodeReplies } from './replies.mjs';

/** One ordered session. Frame ids remain outstanding until a terminal batch is posted. */
export function serve(create, host = globalThis) {
  let session, callback, started = false, stopped = false, failureReported = false, state = 'starting', chain = Promise.resolve();
  const outstanding = new Map();
  const post = (data, transfer = []) => { try { host.postMessage(data, transfer); } catch (error) { fail(error); throw error; } };
  const terminal = (id, kind, reason) => ({ id, terminal: kind, submitMs: outstanding.get(id)?.submitMs, ...(reason ? { reason } : {}) });
  const cancel = reason => {
    const terminals = [...outstanding.keys()].map(id => terminal(id, 'cancelled', reason));
    if (terminals.length) post({ terminals });
    outstanding.clear();
  };
  const fail = error => {
    if (stopped) return;
    state = 'failed';
    if (callback !== undefined) host.cancelAnimationFrame(callback);
    callback = undefined;
    const reason = `${error}; fix: recover or restart the worker`;
    // A non-transfer fallback can still report a failed transferable post.
    if (!failureReported) {
      failureReported = true;
      try { host.postMessage({ state, error: reason }); } catch { /* The receiving endpoint is closed. */ }
    }
    const terminals = [...outstanding.keys()].map(id => terminal(id, 'cancelled', reason));
    try { if (terminals.length) host.postMessage({ terminals }); } catch { /* The receiving endpoint is closed. */ }
    outstanding.clear();
  };
  const enqueue = action => { chain = chain.then(action).catch(fail); };
  const schedule = () => {
    if (!stopped && state === 'ready' && callback === undefined && (outstanding.size || session.pending()))
      callback = host.requestAnimationFrame(() => { callback = undefined; enqueue(poll); });
  };
  const poll = () => {
    if (state !== 'ready' || stopped) return;
    const bytes = session.poll(), replies = decodeReplies(bytes), terminals = [];
    const lost = replies.some(r => r.body.name === 'DeviceLost');
    for (const r of replies) if (outstanding.has(r.submission) && ['Committed', 'Fault', 'Refused'].includes(r.body.name)) {
      const id = r.submission, body = r.body;
      if (!terminals.some(t => t.id === id)) terminals.push(terminal(id, lost ? 'cancelled' : body.name === 'Committed' ? 'committed' : 'refused', body.reason ?? body.refusal?.reason));
    }
    if (lost) for (const id of outstanding.keys()) if (!terminals.some(t => t.id === id)) terminals.push(terminal(id, 'cancelled', 'device lost; fix: recover and rebuild'));
    if (replies.length) post({ replies: bytes.buffer, terminals }, [bytes.buffer]);
    for (const t of terminals) outstanding.delete(t.id);
    if (lost) { state = 'failed'; post({ state, reason: 'device lost; fix: recover and rebuild' }); }
    schedule();
  };
  const ready = () => {
    failureReported = false; state = 'ready'; post({ ready: true, state, adapter: session.adapter() });
    const generation = session.generation();
    session.lost().then(() => enqueue(() => { if (!stopped && state === 'ready' && session.generation() === generation) poll(); })).catch(fail);
    schedule();
  };
  host.onmessage = ({ data }) => {
    const type = data.type ?? (data.canvas ? 'start' : 'frame');
    if (type === 'stop') {
      if (stopped) { post({ stopped: true }); return; }
      stopped = true; state = 'stopped';
      try {
        cancel('page stopped; fix: start a new worker');
        // A wasm device can be borrowed by an unfinished recovery or surface edit.
        chain.finally(() => { session?.free(); session = undefined; }).catch(fail);
        post({ stopped: true });
      }
      finally { if (callback !== undefined) host.cancelAnimationFrame(callback); callback = undefined; host.close(); }
      return;
    }
    if (stopped) { post({ refused: type, state, reason: 'worker stopped; fix: start a new worker' }); return; }
    if (type === 'start') {
      if (started) { enqueue(() => post({ refused: 'start', state, reason: 'session already started; fix: recover or restart' })); return; }
      started = true;
      enqueue(async () => { post({ state }); session = await create(data.canvas); if (!stopped) ready(); });
      return;
    }
    if (type === 'frame') {
      if (typeof data.id !== 'bigint' || data.id < 0n || data.id > 0xffffffffffffffffn) {
        post({ terminals: [terminal(data.id, 'refused', 'invalid submission id; fix: use a u64 bigint')] }); return;
      }
      if (outstanding.has(data.id)) { post({ refused: 'frame', id: data.id, state, reason: 'duplicate submission id; fix: use a fresh id' }); return; }
      outstanding.set(data.id, data);
      enqueue(() => {
        if (!outstanding.has(data.id)) return;
        if (state !== 'ready' || stopped) {
          post({ terminals: [terminal(data.id, 'refused', 'worker unavailable; fix: recover or restart')] }); outstanding.delete(data.id); return;
        }
        try {
          const begin = performance.now(); session.submit(data.id, new Uint8Array(data.frame));
          // Timing is carried with the eventual terminal reply, never as an acceptance acknowledgement.
          data.submitMs = performance.now() - begin;
        } catch (error) {
          post({ terminals: [terminal(data.id, 'refused', String(error))] }); outstanding.delete(data.id);
        }
        schedule();
      });
      return;
    }
    enqueue(async () => {
      if (stopped) return;
      if (type === 'recover') {
        if (!session) { post({ refused: type, state, reason: 'session absent; fix: restart' }); return; }
        const previousState = state; state = 'recovering'; post({ state });
        try { await session.recover(); if (!stopped) ready(); }
        catch (e) { if (stopped) return; if (state === 'recovering') state = previousState; post({ refused: type, state, reason: String(e) }); schedule(); }
        return;
      }
      if (type === 'wake') { poll(); return; }
      try {
        if (type === 'attach') await session.attach(data.surface, data.canvas);
        else if (type === 'resize') await session.resize(data.surface, data.width, data.height);
        else if (type === 'detach') session.detach(data.surface);
        else throw Error('unknown message; fix: use start, frame, recover, attach, resize, detach or stop');
        if (!stopped) post({ done: type, surface: data.surface, state });
      } catch (e) { if (!stopped) post({ refused: type, surface: data.surface, state, reason: String(e) }); }
    });
  };
  return { state: () => state };
}
