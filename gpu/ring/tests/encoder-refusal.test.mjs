import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'bun:test';

const source = await readFile('gpu/ring/ring.mjs', 'utf8');
function acceptance(text) {
  const memory = new WebAssembly.Memory({ initial: 1 });
  let calls = 0;
  class Module {}
  class Instance {
    constructor() {
      this.exports = { memory, session_new: () => 1, frame: () => { calls++; return 1; }, output: () => 0,
        output_len: () => 0, output_arena_len: () => 0, output_staged: () => 0 };
    }
  }
  // Only the compiled wasm and raw WebGPU boundary are doubled. The shipped
  // constructor, encoder binding and draw refusal all run unchanged.
  const bind = new Function('WebAssembly', 'readCommand', `${text.replace(/^import .*;$/gm, '').replaceAll('export ', '').replaceAll('import.meta.url', '"https://example.test/ring.mjs"')}\nreturn bindEncoder;`)({ Module, Instance, Memory: WebAssembly.Memory }, () => {});
  const reason = Error('E0112: invalid phase; fix: use 0 through 1');
  const binding = bind({ lost: new Promise(() => {}) }, new Module(), { refused: () => reason });
  assert.throws(() => binding.draw(1n, 0, -0.25), error => error === reason, 'the shipped binding preserves the captured refusal');
  assert.equal(calls, 1);
}
test('the shipped encoder reports its captured refusal', () => acceptance(source));
test('a discarded encoder refusal is refused', () => {
  const from = 'if(refused)throw refused();';
  assert(source.includes(from), 'seed exists');
  assert.throws(() => acceptance(source.replace(from, '')), /shipped binding preserves/);
});
