# Apple `ibex-carrier` does not re-pump chained `app.ts` resources after async HTTP delivery

**Status:** Closed
**Systems:** apple/swift (`ApplierTake.swift`), apple/src (`ibex_carrier.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1208
**Resolution:** Added `pumpIbexCarrier(self)` inside `SessionView.take()` before `exact_session_take(session)` in `apple/swift/ApplierTake.swift`, covered by `chained_http_reply_triggers_dependent_ibex_carrier_resource_and_applier_pumps_in_take`.

Verification: verified by running.

When an iOS app bundling `app.ibc` declares an `app.ts` resource that depends on an HTTP `resource` (for example `resource ov = buildOverview(status, region, darkMode)` where `status` comes from an HTTP `source`), `Applier.swift` called `pumpIbexCarrier(self)` once at `open(...)` (on the initial `empty()` payload) and `ApplierTake.swift` called it inside `runPosted()`, but `TransportOwner`'s `changed` callback invoked `host?.take()` directly after `exact_carrier_deliver` without pumping `ibex-carrier`.

### Reachable trigger
1. Build an iOS app with `app.ibc` containing an HTTP `resource status = fetchStatus() ...` and a dependent `app.ts` `resource ov = buildOverview(status) ...`.
2. Launch on iOS Simulator; observe `fetchStatus` return HTTP 200.

### Actual vs. expected
- **Actual:** `exact_carrier_deliver` schedules the dependent `buildOverview` app call and calls `host?.take()`, but because `take()` never called `pumpIbexCarrier(self)`, `buildOverview` remained queued unanswered and the view stayed stuck on the initial empty output until a later user input turn.
- **Expected:** `SessionView.take()` calls `pumpIbexCarrier(self)` before `exact_session_take(session)` (zero cost when `ibex-carrier` is not linked via `@inline(__always)` empty stub under `P9`), answering chained `app.ts` calls immediately on HTTP, timer, or route updates.
