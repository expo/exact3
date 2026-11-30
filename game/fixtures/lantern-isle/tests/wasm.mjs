import { assertBunVersion } from '../../../web/bun-pin.mjs';
import assert from 'node:assert/strict';
import { histories, world } from './support/pins.mjs';

assertBunVersion();

function start(module) {
  const w = new WebAssembly.Instance(module).exports;
  const session = w.session_new(1, 1n);
  assert(session);
  const call = (name, ...args) => assert.equal(w[name](session, ...args), 0, name);
  const output = () => new Uint8Array(w.memory.buffer, w.output(session), w.output_len(session)).slice();
  const put = bytes => {
    const at = w.allocate(session, bytes.length);
    new Uint8Array(w.memory.buffer, at, bytes.length).set(bytes);
  };
  // One false pause flag, then the little-endian seed.
  put(Uint8Array.of(0, 7, 0, 0, 0, 0, 0, 0, 0));
  call('make');
  return {
    state() {
      call('state');
      return JSON.parse(new TextDecoder().decode(output()));
    },
    advance: n => call('advance', BigInt(n)),
    save() { call('save'); return output(); },
    load(bytes) { put(bytes); call('load'); },
    close() { w.session_free(session); },
  };
}

export async function runWasm(bytes) {
  const module = await WebAssembly.compile(bytes);
  return histories(() => start(module));
}

if (import.meta.main) {
  await runWasm(await Bun.file(process.argv[2]).arrayBuffer());
  console.log(`Three Wasm runs agree at tick 60: ${world[2]}`);
}
