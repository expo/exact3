# `exact test` refuses `Type`/`ExpectRequest`/`ExpectNoRequests` steps and `expect request GET` can never hold in `exact verify`

**Status:** Closed
**Systems:** `session/src/test_driver.rs`, `session/src/request_json.rs`, `session/verify/src/authored.rs`, `contract/syntax/src/parser/steps.rs`
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Added `Step::Type`, `Step::ExpectRequest`, and `Step::ExpectNoRequests` execution to `session/src/test_driver.rs` sharing decimal-preserving JSON matching in `session/src/request_json.rs`, and made `expect request` body optional (also matching `null` against empty GET bodies) across `contract/syntax` and `session/verify`.
**Severity:** P1

### Summary
Discovered in Round 2 (`r2-02-network-tracker.md` and `r2-05-workout-log`):
1. `exact test` refuses `type`, `expect request`, and `expect no requests` steps (`the hostless test cannot run Type` / `ExpectRequest` / `ExpectNoRequests`), so even the reference `apps/notes/app.test.contract` fails 3/3 under `exact test`.
2. In `exact verify`, `expect request GET "<url>" <body-json>` can never hold because the step grammar requires a JSON body while GET releases carry an empty body (`Work.body`), which fails JSON parsing in `Expected::matches`.
3. Authored schedules cannot inject a synthetic HTTP reply, so mutation tests must pin placeholder values and cannot test `!pending(detail)` guards.

### Expected behavior
- `exact test` should execute `type` and request assertions (or clearly delegate/point to `exact verify`).
- `expect request GET "<url>"` should accept a bodiless form (or match empty body against `null`).
