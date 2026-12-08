import { expect, test } from 'bun:test';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

// The JS target's count of held fetches (LLP 1016.000 D9), ts-fetch.js and held.js as they are, over a stand-in
// `fetchWith` whose replies the test lets through: on the page an answer counts for no clock only while every piece of
// work it has out is a held fetch, and counts again for what follows the held reply. In a render an answer's ticket
// counts nothing in `inflight`: `answersAtWork` and `unfinishedIO` report its work, which is what the render waits for.
const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');

test.each([['on the page', false], ['in a render', true]])('an answer is held only while its held fetch is all it awaits, and counts again for the work after it, %s', async (_where, rendering) => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-held-count-'));
  for (const name of ['ts-fetch.js', 'held.js']) cpSync(resolve(ROOT, 'host/web-js', name), resolve(dir, name));
  writeFileSync(resolve(dir, 'admission.js'), `export { fetchTarget, ownWithout, redirectOf, signalDeadline, socketProtocols } from ${JSON.stringify(pathToFileURL(resolve(ROOT, 'host/web-js/admission.js')).href)};
export class FetchError extends Error {} export const overlaying = { on: false }; export const inOverlay = what => new Error(what);
export const fetchWith = (grants, input) => globalThis.heldGates(String(input));\n`);
  writeFileSync(resolve(dir, 'admission-data.js'), 'export const tsGrantSet = {};\n');
  const gates = new Map();
  const hadRender = Object.hasOwn(globalThis, '__exactRender'), render = globalThis.__exactRender;
  globalThis.__exactRender = rendering;
  globalThis.heldGates = input => new Promise(ok => gates.set(input, () => ok(new Response('x'))));
  try {
    const tsf = await import(pathToFileURL(resolve(dir, 'ts-fetch.js')).href);
    expect(tsf.unfinishedIO()).toBe(false);
    const held = await import(pathToFileURL(resolve(dir, 'held.js')).href);
    Object.assign(tsf.answering, { loose: held.looseFetch, heldReply: held.heldReply });
    const inflight = { n: 0 }, owner = {}, call = {}, t = { id: 1, name: 'item', owner, call, waiting: true, promise: new Promise(() => {}) };
    owner.ticket = t;
    held.counted(t, inflight);
    held.trackAnswer(t);
    expect(inflight.n).toBe(rendering ? 0 : 1);
    // In the answer's turn: a held fetch and an ordinary piece of work beside it.
    tsf.answering.call = call;
    const poll = tsf.fetch('https://x.test/changes', { exactHeld: true });
    expect(tsf.unfinishedIO()).toBe(rendering);
    let finish;
    const work = tsf.ordinary(() => new Promise(ok => { finish = ok; }));
    const digest = tsf.crypto.subtle.digest('SHA-256', new Uint8Array(1));
    tsf.answering.call = null;
    expect(inflight.n).toBe(rendering ? 0 : 1);
    expect(held.heldAsks()).toEqual([]);
    expect(held.answersAtWork()).toBe(true);
    await digest;
    finish();
    await work;
    // Only the held fetch out: no clock waits on the answer, and it is named.
    expect(inflight.n).toBe(0);
    expect(held.heldAsks()).toEqual([{ name: 'item', ticket: 1 }]);
    // A fetch tied to no answer (a plain `.then`): held candidates count again while it is out.
    const loose = tsf.fetch('https://x.test/other');
    expect(inflight.n).toBe(rendering ? 0 : 1);
    gates.get('https://x.test/other')();
    await loose;
    expect(inflight.n).toBe(0);
    expect(held.answersAtWork()).toBe(true); // the held fetch, which a render waits for
    // The held reply lands: one reply counted, and the answer's work after it counts again.
    gates.get('https://x.test/changes')();
    await poll;
    expect(tsf.unfinishedIO()).toBe(false);
    expect(held.heldReplies()).toEqual({ item: 1 });
    expect(inflight.n).toBe(rendering ? 0 : 1);
    expect(held.answersAtWork()).toBe(false); // nothing of its own out: a render does not wait for it
    expect(held.heldAsks()).toEqual([]);
    // Superseded while held: unnamed, and its late reply is no reply.
    tsf.answering.call = call;
    const again = tsf.fetch('https://x.test/changes2', { exactHeld: true });
    tsf.answering.call = null;
    owner.ticket = { id: 2 };
    call.settled = true;
    expect(held.heldAsks()).toEqual([]);
    expect(tsf.unfinishedIO()).toBe(rendering);
    gates.get('https://x.test/changes2')();
    await again;
    expect(tsf.unfinishedIO()).toBe(false);
    expect(held.heldReplies()).toEqual({ item: 1 });
    tsf.answering.call = {};
    const detached = tsf.fetch('https://x.test/detached', { exactHeld: true });
    tsf.answering.call.settled = true;
    tsf.answering.call = null;
    expect(tsf.unfinishedIO()).toBe(rendering);
    gates.get('https://x.test/detached')();
    await detached;
    expect(tsf.unfinishedIO()).toBe(false);
    expect(held.heldReplies()).toEqual({ item: 1 });
    const failure = new Error('I/O failed');
    const rejected = tsf.ordinary(() => Promise.reject(failure));
    expect(tsf.unfinishedIO()).toBe(rendering);
    await expect(rejected).rejects.toBe(failure);
    expect(tsf.unfinishedIO()).toBe(false);
    expect(() => tsf.ordinary(() => { throw failure; })).toThrow(failure);
    expect(tsf.unfinishedIO()).toBe(false);
  } finally {
    if (hadRender) globalThis.__exactRender = render; else delete globalThis.__exactRender;
    delete globalThis.heldGates;
    rmSync(dir, { recursive: true, force: true });
  }
});

// A parallel mutation (LLP 1161.000) holds a ticket for each send in flight in `tickets` and leaves its `ticket` null;
// each send's owner is the mutation seen with that send as its ticket while it is in flight (resources.js
// gives each send held.js's `sendOwner`), so each send's held fetch is named, and its reply counted, while it is in
// flight, whichever send concludes first. `edit` mutates held.js's source, for the seed below.
async function parallelSends(edit = []) {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-held-parallel-'));
  cpSync(resolve(ROOT, 'host/web-js/ts-fetch.js'), resolve(dir, 'ts-fetch.js'));
  let source = readFileSync(resolve(ROOT, 'host/web-js/held.js'), 'utf8');
  for (const [from, to] of edit) {
    const parts = source.split(from);
    if (parts.length !== 2) throw new Error(`seed anchor in held.js must match once: ${from}`);
    source = parts.join(to);
  }
  writeFileSync(resolve(dir, 'held.js'), source);
  writeFileSync(resolve(dir, 'admission.js'), `export { fetchTarget, ownWithout, redirectOf, signalDeadline, socketProtocols } from ${JSON.stringify(pathToFileURL(resolve(ROOT, 'host/web-js/admission.js')).href)};
export class FetchError extends Error {} export const overlaying = { on: false }; export const inOverlay = what => new Error(what);
export const fetchWith = (grants, input) => globalThis.heldGates(String(input));\n`);
  writeFileSync(resolve(dir, 'admission-data.js'), 'export const tsGrantSet = {};\n');
  const gates = new Map();
  globalThis.heldGates = input => new Promise(ok => gates.set(input, () => ok(new Response('x'))));
  try {
    const tsf = await import(pathToFileURL(resolve(dir, 'ts-fetch.js')).href);
    const held = await import(pathToFileURL(resolve(dir, 'held.js')).href);
    Object.assign(tsf.answering, { loose: held.looseFetch, heldReply: held.heldReply });
    const inflight = { n: 0 }, owner = { parallel: true, ticket: null, tickets: [] };
    const sends = [1, 2].map(id => ({ id, name: 'upload', call: {}, waiting: true, promise: new Promise(() => {}) }));
    for (const t of sends) t.owner = held.sendOwner(owner, t);
    owner.tickets = [...sends];
    const polls = sends.map(t => {
      held.counted(t, inflight);
      held.trackAnswer(t);
      tsf.answering.call = t.call;
      const poll = tsf.fetch(`https://x.test/send-${t.id}`, { exactHeld: true });
      tsf.answering.call = null;
      return poll;
    });
    // What held.js says at each step: the uncounted fetches, the held asks by ticket, the held tickets' ids, the
    // replies counted, and whether answers are at work.
    const seen = () => ({ inflight: inflight.n, asks: held.heldAsks(), tickets: held.heldTickets().map(t => t.id), replies: held.heldReplies(), atWork: held.answersAtWork() });
    const out = { sent: seen() };
    // The second send's reply lands first, and that send concludes: the first is still held and named.
    gates.get('https://x.test/send-2')();
    await polls[1];
    owner.tickets = [sends[0]];
    sends[1].waiting = false;
    held.counted(sends[1], inflight);
    out.secondDone = seen();
    // Then the first's: its reply is counted too, and once it concludes nothing is held.
    gates.get('https://x.test/send-1')();
    await polls[0];
    out.firstReplied = held.heldReplies();
    owner.tickets = [];
    sends[0].waiting = false;
    held.counted(sends[0], inflight);
    out.firstDone = seen();
    return out;
  } finally {
    delete globalThis.heldGates;
    rmSync(dir, { recursive: true, force: true });
  }
}

const PARALLEL = {
  sent: { inflight: 0, asks: [{ name: 'upload', ticket: 1 }, { name: 'upload', ticket: 2 }], tickets: [1, 2], replies: {}, atWork: true },
  secondDone: { inflight: 0, asks: [{ name: 'upload', ticket: 1 }], tickets: [1], replies: { upload: 1 }, atWork: true },
  firstReplied: { upload: 2 },
  firstDone: { inflight: 0, asks: [], tickets: [], replies: { upload: 2 }, atWork: false },
};
test("a parallel mutation's overlapping sends are each held and named until each concludes, out of order", async () => {
  expect(await parallelSends()).toEqual(PARALLEL);
});

// Seed: a send whose owner is the mutation itself, whose `ticket` stays null: neither send is named or held, and
// neither reply counted.
test("seed: a held count that ignores a parallel mutation's tickets is refused", async () => {
  const seeded = await parallelSends([['export const sendOwner = (m, t) => Object.create(m, { ticket: { get: () => (m.tickets.includes(t) ? t : null) } });', 'export const sendOwner = m => m;']]);
  const none = { inflight: 0, asks: [], tickets: [], replies: {}, atWork: false };
  expect(seeded).toEqual({ sent: none, secondDone: none, firstReplied: {}, firstDone: none });
});
