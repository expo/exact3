# `exact-ts-build` (`app.ts` -> `.ibc`) and static-web `app_data_esm` enforce mismatched export and syntax admission rules on the same `app.ts`

**Status:** Closed
**Resolution:** Source-mapped `contract-ts-admission` diagnostics back to original `app.ts:line:col` in `js/ts-build/src/admit.rs` with actionable hints for dynamic indexing (`switch`/`if`/`Map.get`/`.at(i)`), and added clear remediation guidance to `contract-ts-exports` in `js/ts-build/src/lib.rs`. Verified by `admission_refusal_maps_back_to_source_location_and_hints_dynamic_indexing` and `exact-js-ts-build --test corpus`.
**Systems:** js/ts-build (`lib.rs`), js/admit (`lib.rs`), web (`app_data_esm.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1208 (`ca4b44109`)

Verification: verified by running at `f7adcab36`.

A single-source Contract + TypeScript app (`app.contract` + `app.ts`) is compiled by two different pipelines depending on target:
- **Static web (`web/src/app_data_esm.rs`):** requires every Contract resource to exist as a named export in `app.ts`, allows extra helper exports, and admits normal pure ES2020 expressions.
- **Native iOS/mobile (`js/ts-build/src/lib.rs:348-360` + `js/admit/src/lib.rs:299`):**
  1. Refuses the entire build with `contract-ts-exports` if `app.ts` exports *any* extra helper function not directly named as a `resource` in `app.contract` (`app.ts exports undeclared export(s): formatMetric, formatTimestamp`).
  2. Refuses ordinary pure TypeScript indexing like `const map: Record<string, string> = ...; map[key]` or computed member access (`arr[idx]` where `idx` isn't syntactically obvious as a numeric literal/loop var) with `contract-ts-admission: unresolved dynamic computed member/property key is build-refused` (with no source line/column in `app.ts`, reporting `app.ts:0:0 ... at bundle line 15`).

### Reachable trigger
1. Author an `app.ts` containing an exported helper function (`export function formatMetric(...)`) or a plain lookup map (`PALETTES[mode]`) alongside the resource functions called by `app.contract`.
2. Build for web with `exact --static-web build` (succeeds), then build for iOS with `contract build app.contract -o app.plan --target ios` (fails with `contract-ts-exports` or `contract-ts-admission` at `app.ts:0:0`).

### Actual vs. expected
- **Actual:** Valid pure TypeScript apps that build cleanly on static-web fail `exact-ts-build` on iOS with `app.ts:0:0` diagnostics, and `contract-ts-admission` cites a line in the intermediate esbuild bundle rather than the original `app.ts` location.
- **Expected:**
  1. Align export admission between `web/src/app_data_esm.rs` and `js/ts-build/src/lib.rs` (or treat extra pure exports in `app.ts` as a warning / tree-shakeable helper rather than a hard build error, or emit an explicit fix telling authors to drop `export` on internal helpers).
  2. Map `contract-ts-admission` diagnostics back to `app.ts:line:col` via the esbuild source map and suggest an admitted replacement (e.g. `switch`/`Map.get` for dynamic object lookup, `.at(i)` for array indexing).
