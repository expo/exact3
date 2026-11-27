// The conformance matrix's browser ESM build, with the two services supplied
// by the native test host. The fixtures' TypeScript files are direct inputs.
import { rolldown } from "rolldown";
import { resolve, join } from "node:path";
import matrix from "../../../conformance/matrix.toml";
const dest = resolve(process.argv[2]);
for (const [name, source] of Object.entries({
    J4: "js/quickjs/examples/score/j4.mjs",
    J5: "js/quickjs/examples/score/j5.mjs",
    J6: "js/quickjs/examples/score/j6.mjs",
    letters: "apps/web-fixture/data/app.ts",
    bell: "contract/cli/tests/bell/app/app.ts",
    tide: "contract/cli/tests/tide/app/app.ts",
})) {
    const entry = resolve(source);
    const bundle = await rolldown({
        input: entry, platform: matrix.platform,
        plugins: [{
            name: "fixture-services",
            resolveId(id, importer) {
                if (id === "@fixture/bell") return "\0bell";
                if (importer === entry && ["zod", "marked", "effect/Effect", "effect/Scheduler"].includes(id))
                    return this.resolve(id, resolve("js/conformance/entry.mjs"), { skipSelf: true });
            },
            load(id) { if (id === "\0bell") return "export const silence=({tag})=>hostCall(1,tag)"; },
            banner() {
                // The effect never constructs a URL or emits a log. Its default
                // services capture console and use URL in an instanceof test.
                if (name === "J5") return 'class URL { constructor() { throw new Error("unexpected URL construction"); } } const console = new Proxy({}, {get: (_, method) => () => {throw new Error("unexpected console call " + String(method))}});';
                if (name === "tide") return "const fetch=url=>hostCall(2,url).then(body=>({text:()=>Promise.resolve(body)}));";
            },
        }],
    });
    try { await bundle.write({file:join(dest,name+".mjs"),format:matrix.format,codeSplitting:false}); }
    finally { await bundle.close(); }
}
