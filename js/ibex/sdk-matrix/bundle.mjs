// Build admission inputs with the pinned package graph and one ESM chunk per entry.
import { mkdir } from "node:fs/promises";
import { resolve } from "node:path";
import { rolldown } from "rolldown";
import matrix from "./matrix.toml";

const directory = import.meta.dir;
const root = resolve(directory, "../../..");
const output = resolve(process.argv[2]);
await mkdir(output, { recursive: true });
for (const { name, entry } of matrix.bundle) {
  const app = entry.endsWith(".ts");
  const cwd = app ? root : directory;
  const input = resolve(cwd, app ? entry : "entry.mjs");
  const specifier = JSON.stringify(entry);
  const build = await rolldown({
    cwd,
    input,
    platform: matrix.platform,
    external: matrix.external,
    // The contract suites write the app's server origin before building it;
    // an entry that declares the origin declares it exactly once.
    plugins: app ? [{
      name: "fixture-origin",
      transform(code, id) {
        if (id !== input || !code.includes("__PULL_ORIGIN__")) return null;
        const marker = "'__PULL_ORIGIN__'";
        if (code.split(marker).length !== 2) throw new Error(`${entry}: expected one ${marker}`);
        return code.replace(marker, "'https://fixture.invalid'");
      },
    }] : [{
      name: "sdk-namespace",
      resolveId(id) { if (id === input) return input; },
      load(id) {
        if (id === input) return `export * from ${specifier}; import * as sdk from ${specifier}; export default sdk;`;
      },
    }],
  });
  await build.write({ format: matrix.format, file: resolve(output, name + ".mjs"), codeSplitting: false });
  await build.close();
}
