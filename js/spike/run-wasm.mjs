// Runs the spike's target check built for wasm32-unknown-unknown and prints
// its answer: 0 when every row equals the native table.
const bytes = await Bun.file(process.argv[2]).arrayBuffer();
const mod = await WebAssembly.compile(bytes);
console.log("imports", WebAssembly.Module.imports(mod).map(i => i.module + "." + i.name).join(" ") || "none");
console.log("exports", WebAssembly.Module.exports(mod).map(e => e.name).join(" "));
const { instance } = await WebAssembly.instantiate(bytes, {});
const t = performance.now();
const code = instance.exports.main(0, 0);
console.log("main", code, "in", Math.round(performance.now() - t), "ms");
process.exit(code === 0 ? 0 : 1);
