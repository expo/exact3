import { expect, test } from 'bun:test';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

// A new runner (`ops(list, true)`, a boot) starts MIDI afresh (midi-glue.js `end`): the inputs the last runner opened
// stop listening, what they heard and was not yet delivered is dropped, and a request is answered with the ports as
// they are now, `unavailable` included, rather than with nothing. Web MIDI is a stand-in with one input and one
// output. `edit` mutates midi-glue.js's source, for the seeds below; each anchor must match once.
async function boot(edit = []) {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-midi-glue-'));
  let source = readFileSync(resolve(import.meta.dir, '../midi-glue.js'), 'utf8');
  for (const [from, to] of edit) {
    const parts = source.split(from);
    if (parts.length !== 2) throw new Error(`seed anchor must match once: ${from}`);
    source = parts.join(to);
  }
  writeFileSync(resolve(dir, 'midi-glue.js'), source);
  try {
    await import(pathToFileURL(resolve(dir, 'midi-glue.js')).href);
    const install = globalThis.exact.installMidi;
    const input = { id: 'in', name: 'Keys', state: 'connected', onmidimessage: null, close() { this.closed = true; } };
    const output = { id: 'out', name: 'Synth', state: 'connected', send() {} };
    const access = { inputs: new Map([['in', input]]), outputs: new Map([['out', output]]) };
    const nav = { requestMIDIAccess: async () => access, permissions: { query: async () => ({ state: 'prompt' }) } };
    const frames = [], delivered = [];
    const midi = install({ log() {}, origin: () => 0, deliver: d => delivered.push(d), nav, now: () => 0, frame: f => frames.push(f), hidden: () => false });
    midi.ops([{ op: 'request' }]);
    await new Promise(ok => setTimeout(ok, 0));
    midi.ops([{ op: 'open', inputs: ['in'] }]);
    const out = { listening: !!input.onmidimessage };
    // A note arrives for the old runner and waits for the next frame; then a new runner boots.
    input.onmidimessage({ data: [0x90, 60, 100], timeStamp: 5 });
    delivered.length = 0;
    midi.ops([], true);
    out.afterBoot = { listening: !!input.onmidimessage, closed: !!input.closed };
    // The old runner's frame is withheld. The new runner asks: it is told the ports as they are.
    const stale = frames.splice(0);
    midi.ops([{ op: 'request' }]);
    out.ports = delivered.filter(d => d.ports).map(d => [d.ports.state, d.ports.inputs?.length ?? 0]);
    // It follows the input's clock: a tick goes within its batch time, not at a frame the old runner asked for.
    midi.ops([{ op: 'open', inputs: ['in'], clock: ['in'] }]);
    const messages = () => delivered.filter(d => d.messages).flatMap(d => d.messages.map(m => m[2]));
    input.onmidimessage({ data: [0xf8], timeStamp: 0 });
    await new Promise(ok => setTimeout(ok, 120));
    out.tick = messages();
    // A note for the new runner asks for a frame; the old runner's, when it comes, flushes nothing.
    input.onmidimessage({ data: [0x90, 62, 100], timeStamp: 1 });
    const before = delivered.length;
    for (const f of stale) f();
    out.staleDelivered = delivered.length - before;
    for (const f of frames.splice(0)) f();
    out.fresh = messages().slice(out.tick.length);
    // With no Web MIDI: `unavailable` at install, and once more at the first request after a boot.
    const none = [];
    const off = install({ log() {}, origin: () => 0, deliver: d => none.push(d.ports?.state), nav: {}, now: () => 0, frame: () => {} });
    off.ops([{ op: 'request' }]);
    off.ops([], true);
    off.ops([{ op: 'request' }, { op: 'request' }]);
    out.unavailable = none;
    return out;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const expected = {
  listening: true,
  afterBoot: { listening: false, closed: true },
  ports: [['granted', 1]],
  tick: [[0xf8]],
  staleDelivered: 0,
  fresh: [[0x90, 62, 100]],
  unavailable: ['unavailable', 'unavailable'],
};

test("a new runner's MIDI hears no input the last one opened, gets nothing it heard, and is told the ports", async () => {
  expect(await boot()).toEqual(expected);
});

// Seeds: a boot that keeps the last runner's inputs and inbox; a request that tells a granted runner nothing.
test('seed: a boot that leaves the last runner listening is refused', async () => {
  const seeded = await boot([['    inbox.length = 0;\n    open.clear(); clockIn.clear(); listen();\n', '']]);
  expect([seeded.afterBoot, seeded.tick]).toEqual([{ listening: true, closed: false }, [[0x90, 60, 100], [0xf8]]]);
});
test("seed: a boot that leaves the old runner's frame pending is refused", async () => {
  const seeded = await boot([['    boots++; flushing = false;\n', '']]);
  // The tick waits for a frame that is withheld, and that frame, when it comes, flushes the new runner's inbox.
  expect([seeded.tick, seeded.staleDelivered, seeded.fresh]).toEqual([[], 1, [[0xf8], [0x90, 62, 100]]]);
});
test('seed: a request after access that reports nothing is refused', async () => {
  const seeded = await boot([['      } else if (access) report();\n', '      } else if (access) {}\n']]);
  expect(seeded.ports).toEqual([]);
});
