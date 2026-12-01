import { assertBunVersion } from '../../../web/bun-pin.mjs';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

assertBunVersion();
const { instance } = await WebAssembly.instantiate(await readFile(process.argv[2]), {});
const address = instance.exports.arena_pins();
const source = await readFile(new URL('./support/pins.rs', import.meta.url), 'utf8');
const pins = [...source.matchAll(/pub const \w+: u64 = (0x[0-9a-f_]+);/g)]
  .map(([, hex]) => BigInt(hex.replaceAll('_', '')));
const table = new DataView(instance.exports.memory.buffer, address, 8 * pins.length);
const values = Array.from({ length: pins.length }, (_, i) => table.getBigUint64(8 * i, true));
assert.deepEqual(values, pins);
for (const value of values) console.log(value.toString(16).padStart(16, '0'));
