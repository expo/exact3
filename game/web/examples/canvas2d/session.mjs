// The same exports and generated wire shapes as the worker-backed page.
import { decode, encode } from '../../wire.mjs';

export function openSimulation(module, schema) {
  let wasm = new WebAssembly.Instance(module).exports;
  const session = wasm.session_new(1, 1n);
  if (!session) throw Error('Could not open a fresh game instance');
  const text = new TextDecoder();
  const output = () => new Uint8Array(wasm.memory.buffer, wasm.output(session), wasm.output_len(session));
  const call = (name, ...args) => {
    if (!wasm) throw Error('The simulation is closed');
    if (wasm[name](session, ...args) !== 0) {
      const bytes = new Uint8Array(wasm.memory.buffer, wasm.message(session), wasm.message_len(session));
      throw Error(name + ': ' + text.decode(bytes));
    }
  };
  const put = bytes => {
    const at = wasm.allocate(session, bytes.length);
    if (!at) throw Error('Could not allocate the game input');
    new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
  };
  const close = () => {
    if (wasm) wasm.session_free(session);
    wasm = null;
  };
  try {
    // This game has unit arguments followed by the seed.
    put(encode(BigInt(schema.seed), 'U64'));
    call('make');
    const bridge = wasm.bridge_new(session, true);
    const records = new Map();
    const read = () => {
      call('bridge_take', bridge);
      // Decode before the next call can replace the output or grow Wasm memory.
      const bytes = output();
      for (const row of bytes.length ? decode(bytes, schema.bridgeWire) : []) {
        if (row.kind === 5) continue;
        if (row.kind === 3) records.delete(row.name);
        else if (row.kind === 0) {
          records.set(row.name, decode(Uint8Array.from(row.payload), schema.publications[row.name]));
        } else throw Error('Cannot read publication ' + row.name + ' (kind ' + row.kind + ')');
      }
      return records.get('sprite');
    };
    return {
      step(ticks) {
        call('advance', BigInt(ticks));
        return read();
      },
      key(action, down) {
        if (!schema.actions.includes(action)) throw Error('Undeclared action ' + action);
        const kind = {name: down ? 'Pressed' : 'Released', 0: action};
        put(encode({at: wasm.next_tick(session), player: 0, kind}, schema.input));
        call('input');
      },
      checkpoint() {
        call('hash');
        return {tick: Number(wasm.next_tick(session)), ...records.get('sprite'), hash: text.decode(output())};
      },
      close,
    };
  } catch (error) {
    close();
    throw error;
  }
}
