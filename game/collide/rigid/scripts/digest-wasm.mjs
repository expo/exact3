import { assertBunVersion } from '../../../web/bun-pin.mjs';
assertBunVersion();
// Loads the digest example built for wasm32 and prints the fixed script's digest.
const bytes = await Bun.file(process.argv[2]).arrayBuffer();
const { instance } = await WebAssembly.instantiate(bytes, {});
const digest = BigInt.asUintN(64, instance.exports.source_digest());
console.log("0x" + digest.toString(16).padStart(16, "0"));
