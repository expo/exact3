# Static web cannot run general `app.ts` modules on the `Contract -> .ts -> Rust` ladder (`web/src/app_data.rs` only specializes one constant-arg number-returning `Count` function)

**Status:** Open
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
