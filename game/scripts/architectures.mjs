import { assertBunVersion } from '../web/bun-pin.mjs';
assertBunVersion();
// The history a drive is run as (LLP 1183.001 A3), by its place among these: one world to the
// last pin; saved and loaded back at its start and at every pin; or started again after a run.
const HISTORIES = ['uninterrupted', 'loaded', 'restarted'], history = HISTORIES.indexOf(process.argv[4] ?? HISTORIES[0]);
if (process.argv.length < 4 || process.argv.length > 5 || history < 0) {
  console.error(`usage: architectures.mjs <wasm> <drive-file> [${HISTORIES.join('|')}]`);
  process.exit(2);
}
const moduleBytes = await Bun.file(process.argv[2]).arrayBuffer();
const drive = new Uint8Array(await Bun.file(process.argv[3]).arrayBuffer());
const { instance } = await WebAssembly.instantiate(moduleBytes, {});
const { memory, exact_scenario_drive_alloc: alloc, exact_scenario_drive: run, exact_scenario_drive_free_bytes: freeBytes, exact_scenario_drive_free_words: freeWords } = instance.exports;
// A game that expands `exact_game_scenario::drive_exports!` is driven through a buffer.
const buffered = instance.exports.exact_scenario_drive_buffer ? (() => {
  const { exact_scenario_drive_buffer: buffer, exact_scenario_drive_release: release, exact_scenario_drive_input: input, exact_scenario_drive_history: name, exact_scenario_drive_run: runBuffer, exact_scenario_drive_pins: pins, exact_scenario_drive_refusal: refusal, exact_scenario_drive_refusal_len: refusalLen } = instance.exports;
  const b = buffer(drive.length);
  // The buffer is released once the pins or the refusal are copied out of it.
  try {
    const at = input(b) >>> 0;
    if (at !== 0) new Uint8Array(memory.buffer, at, drive.length).set(drive);
    name(b, history);
    const n = runBuffer(b) >>> 0;
    if (n === 0xffff_ffff) throw new Error(`the drive was refused: ${new TextDecoder().decode(new Uint8Array(memory.buffer, refusal(b) >>> 0, refusalLen(b)))}`);
    return Array.from(new BigUint64Array(memory.buffer, pins(b) >>> 0, 3 * n), value => BigInt.asUintN(64, value));
  } finally {
    release(b);
  }
})() : null;
const assertSameInput = (actual, expected) => {
  if (actual.length !== expected.length || !actual.every((byte, index) => byte === expected[index])) throw new Error('wasm input differs from the encoded native drive');
};
if (!buffered && history) throw new Error(`this module's hand-written drive exports run one history, and the ${HISTORIES[history]} one was asked for; fix: let exact_game_web::export! give the module its drive exports`);
const words = buffered ?? (() => {
const input = alloc(drive.length);
new Uint8Array(memory.buffer, input, drive.length).set(drive);
const copied = new Uint8Array(memory.buffer, input, drive.length);
assertSameInput(copied, drive);
if (drive.length !== 0) {
  const altered = drive.slice();
  altered[0] ^= 1;
  let refused = false;
  try { assertSameInput(altered, drive); } catch { refused = true; }
  if (!refused) throw new Error('altered wasm drive input was accepted');
}
const result = BigInt.asUintN(64, run(input, drive.length));
const output = Number(result & 0xffff_ffffn);
const length = Number(result >> 32n);
const words = Array.from(new BigUint64Array(memory.buffer, output, length), value => BigInt.asUintN(64, value));
freeWords(output, length);
freeBytes(input, drive.length);
return words;
})();
const hex = value => `0x${BigInt.asUintN(64, value).toString(16).padStart(16, "0")}`;
if (hex(-1n) !== '0xffffffffffffffff') throw new Error('unsigned wasm hash normalization failed');
for (let index = 0; index < words.length; index += 3) {
  console.log(`${words[index]} ${hex(words[index + 1])} ${hex(words[index + 2])}`);
}
