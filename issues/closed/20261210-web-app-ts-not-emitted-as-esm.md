# Static web cannot run general `app.ts` modules on the `Contract -> .ts -> Rust` ladder (`web/src/app_data.rs` only specializes one constant-arg number-returning `Count` function)

**Status:** Closed
**Resolution:** Added `web/src/app_data_esm.rs` (wired through `web/src/app_data.rs`, `web/src/{plan,lib,admission,resource,tx_opt,mutation,web_keep,world,routes}.rs`) to parse general `app.ts` modules with `oxc_parser`, enforce static purity (rejecting forbidden host globals, top-level mutable state, and unsupported imports/re-exports) and export presence, strip TypeScript syntax into verified browser ESM emitted at `assets/app.<hash12>.mjs`, and dispatch reactive/transactional resource evaluation via `appEsmSync()` with fail-closed shape decoding (`sources::decode`) and 0 B overhead for non-`app.ts` apps (`P9`) while preserving zero-JS baking for `Count::read` (`apps/web-fixture/data`). Verified on `dogfood/round2/apps/r2-04-ts-scorer` (build + interactive Bun DOM execution) and `general_app_ts_module_emits_browser_esm_and_refuses_impure_globals` in `web/tests/static_data_pages.rs`.
**Systems:** Static web emitter (`web/src/app_data.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P1

### Summary
`AGENTS.md` states:
> "write ordinary app logic in TypeScript (`.ts`, compiled to `.ibc` on `ibex3` for mobile hot reload and OTA, and plain ESM on the web)"

However, when building `dogfood/round2/apps/r2-04-ts-scorer` (an ordinary `app.ts` exporting `scorePassword(pw: string): ScoreResult`, which passes `exact check --strict`), `exact --static-web build` refuses it with:
```
App source scorePassword cannot be specialised: app.ts is outside the checked pure function form
```
Inspecting `web/src/app_data.rs:150-179` shows that `exact-static-web` currently rejects any `app.ts` unless it exports a single `Count::read`-matched function taking one constant string argument and returning a `number` — it does not emit plain ESM for `app.ts` on the web yet.

### Expected behavior
`exact-static-web` should bundle/emit `app.ts` as plain ESM on the web for resources backed by `app.ts`, matching the documented `Contract -> .ts -> Rust` authoring ladder.
