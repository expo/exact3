# `exact --static-web build` rejects general `app.ts` data modules outside the single hardcoded counter form

**Status:** Closed
**Resolution:** Implemented the in-process TypeScript-to-ESM static-web carrier in `web/src/app_data_esm.rs` (`oxc_parser` parsing + static purity admission + TypeScript type stripping + fail-closed `.mjs` validation + content-hashed `assets/app.<hash12>.mjs` emission + transactional `appEsmSync()` dispatch with shape decoding and `P9` zero-byte isolation for apps without `app.ts`), while preserving zero-JS baking for `Count::read`. Verified by `exact-static-web --test static_data_pages` (`general_app_ts_module_emits_browser_esm_and_refuses_impure_globals`) and `exact-static-web --lib app_data::tests`.
**Systems:** web/ (app_data), js/ts-build
**Author:** audit
**Date:** 2026-12-10
**Severity:** P2
**Related:** LLP 1208 (D1, D5), LLP 1241

Verification: verified by running.

At `7d3744c2`, `web/src/app_data.rs:34-66` only admits an `app.ts` file whose entire byte contents match one hardcoded `export function <name>(text: string): number` UTF-16 character-counting template (`Count::read`), and refuses all other `app.ts` modules with `app.ts is outside the checked pure function form` or `needs a carrier`.

### Reachable trigger
1. Author an app with `app.contract` referencing a resource implemented in a general ES module `app.ts` (for example, fetching JSON or transforming product/status records in TypeScript).
2. Run `exact --static-web build <app> --out dist`.

### Actual vs. expected
- **Actual:** Publication refuses any general `app.ts` module unless it matches `Count::read` or declares a build-time Rust WASM bake.
- **Expected:** Per the `Contract -> .ts -> Rust` authoring ladder (`LLP 1208`), `exact --static-web build` should bundle admitted `app.ts` data modules into plain browser ESM (keeping `0 B` carrier overhead for apps without `app.ts` under `P9`).
