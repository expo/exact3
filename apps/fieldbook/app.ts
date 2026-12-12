import type { TypeScriptSources } from "./app.contract";
import { writingStats as analyze } from "./writing";

export const writingStats: TypeScriptSources["writingStats"] = analyze;
