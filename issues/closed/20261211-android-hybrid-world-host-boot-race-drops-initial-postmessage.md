# `android/hybrid` boot-order race drops initial `postMessage(..., "world")` before `worldHost.attach()`

**Status:** Closed
**Resolution:** Tracked explicit `STATE_UNATTACHED` / `STATE_ATTACHED` / `STATE_CLOSED` lifecycle states in `ExactWorldHost` under `stateLock` so `postMessage("world", ...)` returns `POST_FULL` before `attach()` completes (queueing boot messages in `ExactActivity.pendingWorldPosts`) and `POST_CLOSED` only after permanent close or missing `world.name`, published `surface` before `host.attachTo(rootLayout)` with an immediate `onWake()`, and guarded `ExactActivity`'s retry callback against uninitialized `canvasView` or destroyed state. Verified by `AndroidHybridRegressionTest::testWorldHostDistinguishesUnattachedFromClosed`.
**Systems:** android/hybrid (`world/ExactWorldHost.kt`, `ExactActivity.kt`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (out of order; sentinel confusion)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactActivity.onCreate()` (`ExactActivity.kt:249-360`) schedules session boot and `drainOwner()` on the higher-priority `ExactOwner` thread at line `249`, before `worldHost.attach(...)` runs on the UI thread at line `386-412`. In `ExactWorldHost.kt:66-69`, `postMessage` returns `POST_CLOSED` whenever `surface == null`, conflating "not yet attached" with "permanently closed". A similar window exists inside `ExactWorldHost.attach` (`ExactWorldHost.kt:40-61`), where `ExactWorldSurface`'s constructor can fire native callbacks before `surface = host` is assigned.

### Reachable trigger
1. Launch an embedded-world Android hybrid app whose initial mount emits `postMessage(..., "world")`.
2. Let `ExactOwner` execute `drainOwner()` (`ExactActivity.kt:1080-1097`) before the UI thread finishes `worldHost.attach(...)`.

### Actual vs. expected
- **Actual:** `worldHost.postMessage` returns `POST_CLOSED` while `surface == null`, and `ExactActivity` permanently discards the initial message instead of queueing it in `pendingWorldPosts` for delivery on `onReady()`/`onWake()`.
- **Expected:** Distinguish unattached (`POST_BUSY` / pending queue) from permanently closed (`POST_CLOSED` only after `close()`), and assign `surface` before starting native callbacks or queue messages until ready.
