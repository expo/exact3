// The guest calls mark_call only around the eleventh checked answer.
const fs = require("node:fs");
const { performance } = require("node:perf_hooks");
const [path, job] = process.argv.slice(2);
const expected = { j4: 37000846n, j5: 69285224n }[job];
let start;
let elapsed;
function markCall(begin) {
    if (begin === 1 && start === undefined) {
        start = performance.now();
    } else if (begin === 0 && elapsed === undefined && start !== undefined) {
        elapsed = performance.now() - start;
    } else {
        throw Error("invalid timing boundary");
    }
}
const imports = { env: { mark_call: markCall } };
const instance = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(path)), imports);
const fuel = instance.exports.warm_fuel(Number(job.slice(1)));
if (fuel !== expected || !(elapsed > 0)) throw Error(`${job} fuel ${fuel}, clock ${elapsed}`);
console.log(`warm,${elapsed.toFixed(9)},0,0,0`);
