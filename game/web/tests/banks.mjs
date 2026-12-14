import '../bun-pin.mjs';
// Which mixer the sounding page loads, and what it then plays, for each way its sounds come to it: registered
// with no filter and no distance model, or decoded from bytes that set one. A case builds the page and runs it
// with no browser, as its worker and its audio thread do: the built `fixture.wasm` gives the sounds and each
// tick's batch through the page's `sound-worker.mjs`, and the page's `worklet.mjs` renders them through its
// `mixer.wasm`. The player's digest of the script's ten seconds is the pin `sounding/tests/native.rs` shows to
// be the hum through its filter or the buzz by its model. A development page is built unoptimised, so a
// function's name is in a module wherever its code is, and the build's own check of what `mixer_plain` links
// reads all of it. The seeded case loads the plain mixer under a bank with a filter: the audio thread refuses.
//
// Usage: bun game/web/tests/banks.mjs [case ...]
import assert from 'node:assert/strict';
import { readFile, rm } from 'node:fs/promises';
import { resolve } from 'node:path';
import { encode } from '../wire.mjs';
import { DELAY, sentences } from '../sound.mjs';

const RATE = 48000, TICKS = 600, QUANTUM = 128;
const development = ['--development'], filter = ['--seed', 'bank-filter'], distance = ['--seed', 'bank-distance'];
export const cases = {
  dry: { flags: [], module: 'mixer_plain', pin: 'dry' },
  'dry-development': { flags: development, module: 'mixer_plain', pin: 'dry' },
  filter: { flags: filter, module: 'mixer', pin: 'filter' },
  'filter-development': { flags: [...filter, ...development], module: 'mixer', pin: 'filter' },
  distance: { flags: distance, module: 'mixer', pin: 'distance' },
  'distance-development': { flags: [...distance, ...development], module: 'mixer', pin: 'distance' },
  'seeded-plain': { flags: [...filter, '--seed-plain-mixer'], module: 'mixer_plain', refused: 'the sound `hum` sets a filter or a distance model, and this mixer plays neither: make it with `Mixer::new`, or build the page again' },
};

async function output(args, env = {}) {
  const child = Bun.spawn(args, { stdout: 'pipe', stderr: 'inherit', env: { ...process.env, ...env } });
  const text = await new Response(child.stdout).text();
  assert.equal(await child.exited, 0, args.join(' '));
  return text;
}

/** The page in `dist` run through the script: what its audio thread counted, heard and said. */
async function heard(dist, schema, start) {
  const read = name => readFile(`${dist}/${name}`);
  const { instance: { exports: e } } = await WebAssembly.instantiate(await read('fixture.wasm'), {});
  const session = e.session_new(1, 1n);
  const made = Buffer.concat([encode(start, schema.argumentsShape), encode(schema.seed, 'U64')]);
  new Uint8Array(e.memory.buffer, e.allocate(session, made.length), made.length).set(made);
  assert.equal(e.make(session), 0, 'the page starts');
  const sound = (await import(`${dist}/sound-worker.mjs`)).worker(e, session, schema.tickRate);
  const { sounds, hz } = sound.message({ sounds: true });
  // The audio thread's globals: a processor's port keeps what it posts.
  let Processor;
  Object.assign(globalThis, {
    currentFrame: 0, registerProcessor: (_, made) => { Processor = made; },
    AudioWorkletProcessor: class { constructor() { this.port = { said: [], postMessage(data) { this.said.push(data); } }; } },
  });
  await import(`${dist}/worklet.mjs`);
  const processorOptions = { module: await WebAssembly.compile(await read('mixer.wasm')), sounds, rate: RATE, hz, delay: DELAY, held: true };
  const node = new Processor({ processorOptions }), listener = new Processor({ processorOptions });
  const ports = [node, listener].map(mixer => {
    const port = {};
    mixer.port.onmessage({ data: { port } });
    return port;
  });
  sound.message({ port: { postMessage(data) { for (const port of ports) port.onmessage({ data }); } }, open: RATE });
  for (let tick = 0; tick < TICKS; tick++) { assert.equal(e.advance(session, 1n), 0, `tick ${tick} runs`); sound.take(); }
  const left = new Float32Array(QUANTUM), right = new Float32Array(QUANTUM);
  const quiet = [new Float32Array(QUANTUM), new Float32Array(QUANTUM)];
  let loud = 0, gain = 1;
  for (let frame = 0; frame < TICKS * RATE / hz; frame += QUANTUM) {
    // No render callback runs between hiding and showing this listener.
    if (frame === 8 * QUANTUM || frame === 24 * QUANTUM) {
      const volume = frame === 8 * QUANTUM ? 0 : 350;
      for (const data of [{ hidden: true }, { volume }, { hidden: false }]) listener.port.onmessage({ data });
      gain = Math.fround(volume / 1000);
    }
    node.process(null, [[left, right]]);
    listener.process(null, [quiet]);
    for (const [i, channel] of [left, right].entries()) {
      const bad = channel.findIndex((sample, j) => quiet[i][j] !== Math.fround(sample * gain));
      assert.equal(bad, -1, `listener gain ${gain} at frame ${frame + bad}, channel ${i}`);
    }
    loud += left.some(x => x !== 0) || right.some(x => x !== 0);
  }
  node.port.onmessage({ data: { count: 1 } });
  listener.port.onmessage({ data: { count: 1 } });
  assert.deepEqual(listener.port.said.at(-1).values, node.port.said.at(-1).values, 'listener volume changed the mix digest or timing');
  const { values } = node.port.said.at(-1).values, refusal = node.port.said.find(data => data.refused);
  const sentence = sentences(async () => JSON.parse(await read('refusals.json')));
  return {
    frames: Number(values[0]), digest: BigInt.asUintN(64, BigInt(values[14])).toString(16).padStart(16, '0'), loud,
    refused: refusal ? await sentence(refusal.refused.subarray(0, refusal.length)) : null,
  };
}

if (import.meta.main) {
  const named = process.argv.slice(2);
  for (const name of named) assert(name in cases, `no case ${JSON.stringify(name)}; fix: name one of ${Object.keys(cases).join(', ')}`);
  const tests = 'game/web/sounding/tests';
  const pins = { dry: (await readFile(`${tests}/pin.txt`, 'utf8')).trim(), ...Object.fromEntries((await readFile(`${tests}/banks.txt`, 'utf8')).trim().split('\n').map(line => line.split(' '))) };
  const source = await output(['cargo', 'run', '--quiet', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-web-sounding', '--example', 'schema']);
  const schema = await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'));
  const start = (await import('../sounding/page.mjs')).default.start({});
  for (const name of named.length ? named : Object.keys(cases)) {
    const { flags, module, pin, refused } = cases[name], dist = resolve('game/target/banks', name);
    await rm(dist, { recursive: true, force: true });
    await output([process.execPath, 'game/web/build.mjs', '--game', 'sounding', ...flags], { GAME_WEB_DIST: dist, ...(flags.includes('--development') ? { CARGO_PROFILE_DEV_OPT_LEVEL: '0' } : {}) });
    const built = JSON.parse(await readFile(`${dist}/bytes.json`, 'utf8')).mixer.module;
    const page = await heard(dist, schema, start);
    if (refused) {
      assert.equal(page.refused, refused, `${name}: the audio thread refuses the sounds`);
      assert.equal(page.loud, 0, `${name}: a refused player is silent`);
    } else {
      assert.equal(page.refused, null, `${name}: the audio thread refuses nothing`);
      assert.equal(page.frames, TICKS * RATE / schema.tickRate, `${name}: the script's frames are rendered`);
      assert.equal(page.digest, pins[pin], `${name}: the page plays the pinned ${pin} script`);
    }
    assert.equal(built, module, `${name}: the page loads ${built}`);
    console.log(JSON.stringify({ case: name, mixer: built, ...page }));
  }
}
