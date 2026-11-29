// A fresh instance and ten checked warmup calls, as in the native reading.
import { readFileSync } from "node:fs";
import { performance } from "node:perf_hooks";

const [modulePath, job] = process.argv.slice(2);
const bytes = readFileSync(`input/${job}.exbc`);
const answer = job === "j4" ? 49_995_000 : job === "j5" ? 10_000 :
  Number(readFileSync(`input/${job}.answer`, "utf8"));
const { instance } = await WebAssembly.instantiate(readFileSync(modulePath), {});
const { memory, input, ready, turn, fuel } = instance.exports;
const address = input(bytes.length);
new Uint8Array(memory.buffer, address, bytes.length).set(bytes);
ready(job === "j4" || job === "j5");
for (let i = 0; i < 10; ++i) {
  if (turn() !== answer) throw new Error(`wrong warmup answer on ${job}`);
}
const before = fuel();
const start = performance.now();
if (turn() !== answer) throw new Error(`wrong timed answer on ${job}`);
const elapsed = performance.now() - start;
console.log(`warm,${elapsed},${fuel() - before}`);
