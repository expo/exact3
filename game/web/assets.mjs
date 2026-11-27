// A page's pictures from files (LLP 1183.006 B6, B7): the facts a world starts
// from, the catalogue, and each record of `start` by its digest, fetched from
// `assets/` beside this module. The session checks each against its digest and
// refuses the game's start, naming the record, when one is refused or absent.
const fetched = name => fetch(new URL(`./assets/${name}`, import.meta.url), { signal: h.signal })
  .then(r => r.ok ? r.arrayBuffer() : null).then(b => b && new Uint8Array(b)).catch(() => null);
let h, lost = false, built = 1, id = 1n << 63n;
const saw = replies => (lost ||= replies.some(r => r.body.name === 'DeviceLost' || /device lost/.test(r.body.refusal?.reason)), replies);
const watch = (g = h.device.generation()) => h.device.lost().then(() => { if (!h.signal?.aborted) lost ||= g === h.device.generation(); });
// Recovers a lost device, whoever read its notice, and rebuilds the session in its
// generation, which then arrives again (LLP 1183.006 B8).
async function whole() {
  h.current();
  saw(h.decodeReplies(h.device.poll()));
  if (lost) { h.retry(); await h.wait(h.device.recover()); lost = false; watch(); }
  if (h.device.generation() !== built) h.invoke('rebuild', built = h.device.generation());
}
export async function make(host, bytes) {
  h = host; watch(); const { wasm, pointer, put, invoke, output } = h;
  const [facts, catalogue] = await h.wait(Promise.all([fetched('facts'), fetched('catalogue')]));
  h.current();
  if (!facts || !catalogue) throw Error(`assets/${facts ? 'catalogue' : 'facts'} did not arrive; fix: serve the directory the bake wrote as assets/ beside the page`);
  // The facts are content the world starts from: one entry, under its key, before the arguments.
  const made = new Uint8Array(16 + facts.length + bytes.length), view = new DataView(made.buffer);
  view.setUint32(0, 1, true); view.setBigUint64(4, wasm.pictures_facts(pointer), true); view.setUint32(12, facts.length, true);
  made.set(facts, 16); made.set(bytes, 16 + facts.length);
  put(made); invoke('make'); put(catalogue); invoke('shelve');
  const o = output(), wanted = [...Array(o.length / 8)].map((_, i) => new DataView(o.buffer, o.byteOffset).getBigUint64(i * 8, true));
  const records = await h.wait(Promise.all(wanted.map(d => fetched(`records/${d.toString(16).padStart(16, '0')}`))));
  records.forEach((record, i) => { if (!record) invoke('absent'); put(record); invoke('record', wanted[i]); });
}
/** Attaches the canvas (`attach`, if given), writes `start` to the device a step at a time, then shows a frame (`show`, if given, which gives nothing it did not show), again from a recovered device until one is shown: what it showed, and each upload's SHA-256. */
export async function arrive(attach, show) {
  const uploads = [];
  for (;;) {
    await whole();
    if (attach) { try { await h.wait(attach()); attach = null; } catch (error) { h.current(); saw(h.decodeReplies(h.device.poll())); if (!lost) throw error; } continue; }
    h.current();
    if (h.wasm.arrived(h.pointer)) {
      const shown = show && await show().catch(error => { if (!/device lost/.test(error.message)) throw error; });
      if (show && (!shown || lost)) continue;
      return { ...shown, uploads: (await Promise.all(uploads)).map(d => [...new Uint8Array(d)].map(b => b.toString(16).padStart(2, '0')).join('')) };
    }
    h.invoke('advance', 0n); await whole();
    if (lost) continue;
    h.invoke('upload');
    const bytes = h.output().slice(); h.device.submit_bytes(++id, bytes); uploads.push(crypto.subtle.digest('SHA-256', bytes));
    while (!lost && h.device.pending()) {
      h.current();
      const failed = saw(h.decodeReplies(h.device.poll())).find(r => ['Refused', 'Fault'].includes(r.body.name));
      if (failed && !lost) throw Error(failed.body.reason ?? failed.body.refusal.reason);
      await h.wait(h.device.settled());
    }
  }
}
