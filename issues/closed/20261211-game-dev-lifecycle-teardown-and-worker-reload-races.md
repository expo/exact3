# `game/dev`: Unserialized teardown and reload races in `createLoopController` and `web-worker.mjs` cause `TypeError`, leaked child processes, and null WASM session pointers

**Status:** Closed
**Systems:** game (`game/dev/loop.mjs`, `game/dev/web-worker.mjs`, `game/dev/web-shell.mjs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Serialized `start`, `notifyChange`, `restart`, `back`, and `close` in `createLoopController` (`game/dev/loop.mjs`) with a `closed` fence and candidate cleanup; serialized `self.onmessage` and RAF ticks in `game/dev/web-worker.mjs` with liveness guards before WASM FFI calls; and added a `closed` guard and event-listener cleanup in `game/dev/web-shell.mjs:close()`.
**Severity:** P1
**Related:** LLP 1184 (mid-flight cancellation and teardown, cross-boundary lifetime and FFI handles)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

1. **`createLoopController` unserialized lifecycle (`game/dev/loop.mjs:371,428-429,446-593`, verified by running):** `inFlight` gates only `notifyChange()`, not `close()`, `restart()`, or `back()`. Calling `close()` while `notifyChange()` awaits `build`/`warm` sets `active = null`, causing `runOneReload` (`loop.mjs:371,429`) to throw unhandled `TypeError: null is not an object (evaluating 'old.instance')`. Calling `restart()` while `adopt` is in flight overwrites `active` without terminating the newly spawned instance, leaking a live child process.
2. **`web-worker.mjs` unserialized message/RAF FFI races (`game/dev/web-worker.mjs:44-48,90-127,259-278,358-389`, verified by reading):** `self.onmessage` (`line 378`) lacks a promise serialization chain (unlike `game/web/worker.mjs:108`), and async RAF `scheduleTick` (`line 120`) runs concurrently with incoming messages. If `end` arrives while `adopt` is suspended at `await attachSurface()` (`line 272`), `end` calls `wasm.session_free(ptr); ptr = 0`, and when `adopt` resumes it calls `putBytes(...)` -> `wasm.allocate(0, len)` (passing a null `&mut Session` across WASM FFI). Likewise, `resize`/`hold`/`carry` arriving during `await drawOnce` races `RingDevice` (`surface busy`). Sibling `game/dev/web-shell.mjs:423-426` `close()` also omits a `closed` flag and listener removal.

### Reachable trigger
1. Invoke `close()` or `restart()` on `createLoopController` while `notifyChange()` is suspended awaiting `build`/`warm`/`adopt`.
2. Post `end` (or `resize`/`hold`/`carry`) to `game/dev/web-worker.mjs` while `adopt` is suspended at `await attachSurface()` or `scheduleTick` is suspended at `await drawOnce`.

### Actual vs. expected
- **Actual:** `close()` during `notifyChange()` throws `TypeError` at `loop.mjs:429`; `restart()` leaks live child instance 3; concurrent `end` + `adopt` calls `wasm.allocate(0, len)` on a freed null session pointer.
- **Expected:** Serialize `notifyChange()`, `restart()`, `back()`, and `close()` through one queue/generation fence in `createLoopController`, serialize `self.onmessage` and RAF ticks with liveness guards in `web-worker.mjs`, and clean up listeners in `web-shell.mjs:close()`.
