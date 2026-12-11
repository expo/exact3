# Cross-package native lifecycle gaps: ignored `sessionId` in `destroy`, missing Task/Coroutine cancellation, and teardown/order drift

**Status:** Closed
**Systems:** modules/packages (`auth-session`, `oauth`, `sign-in`, `clipboard`, `local-auth`, `local-server`, `device`, `keyboard`, `photos`, `background`, `webview`, `notifications`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Enforced `sessionId` checks in `destroy(sessionId)` and Android `ExactLocalServer` calls; wired `withTaskCancellationHandler` / `suspendCancellableCoroutine` and detach/destroy guards across auth-session, sign-in, device, and keyboard; tightened Android photo picker URI validation, Swift unsupported-item/staging-dir handling, `stagingExecutor.shutdownNow()`, and Rust `in_flight_requests` cleanup on IO error; fixed Android background cancel-before-record-removal, Swift `unmetered` constraint mapping, and Rust `u64` interval bounds; re-checked `destroyed` before Android `setPrimaryClip`, refused no-op Swift WebView commands explicitly, guarded main-thread Android WebView ephemeral `destroy`, fixed FIFO `drain_woken` order in notifications/background/webview, and added timeout/`cancel()`/unhandled-rejection guards to Web Apple sign-in.
**Severity:** P2
**Related:** LLP 1184 (mid-flight cancellation and teardown, cross-host drift), P12, LLP 1172.008 E7/E9

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Several native and web package hosts drift from the P12 / E9 session lifecycle contract:

1. **`destroy(sessionId)` ignores `sessionId`:** `ExactAuthSession.{swift:287,kt:250}`, `ExactOAuth.{swift:471,kt:337}`, `ExactSignIn.{swift:236,kt:176}`, `ExactSignInGoogle.swift:258`, `ExactClipboard.{swift:285,kt:190}`, and `ExactLocalAuth.{swift:197,kt:161}` tear down regardless of `sessionId` (unlike `ExactWebView`, `ExactLocalServer`, `ExactNotifications`, `ExactPhotos`, `ExactBackground`). `ExactLocalServer.kt:85-113` also omits `context.sessionId` checks in `bindLoopback`/`closeListener` (unlike `ExactLocalServer.swift:131,150`).
2. **Missing Swift Task / Kotlin Coroutine cancellation:** `ExactAuthSession.swift:188-271` (also allows `nil` `callbackScheme`), `ExactSignIn.swift:121-186` (also skips `ensureAlive()` after completion at `:188`), `ExactSignInGoogle.swift:222-245`, `ExactDevice.{kt:110-123,swift:104-129}` (Android also races `destroy()` between `ensureAlive()` and `waiters[id] = cont`, leaking a 500 ms timer), and `ExactKeyboard.kt:112-138` (runs `hide(ime())` after `destroy()` and hangs if `rootView` detaches).
3. **`@exact/photos`:** `ExactPhotos.swift:318-373,415-427` silently drops unsupported items (resolving `[]`) and can orphan `stagingDir` on concurrent `destroy()`; `ExactPhotos.kt:224-229,356,425` (and `photos/src/lib.rs:53-63`) skips middle-segment/user-id/`%2e%2e` validation on `content://media/picker/` URIs and calls `stagingExecutor.shutdown()` instead of `shutdownNow()`; `photos/src/native.rs:225-231` leaks `request_id` in `in_flight_requests` on IO error.
4. **`@exact/background`:** `ExactBackground.kt:349-353,370-377` deletes persisted owner records before `scheduler.cancel*` with no rollback on failure; `ExactBackground.swift:526-539` drops `constraints.unmetered`; `background/src/lib.rs:458` casts `u64 as i64`, wrapping `min_interval_ms > i64::MAX`.
5. **`@exact/clipboard` (Android) & `@exact/webview` (Swift/Android):** `ExactClipboard.kt:134-142` skips re-checking `destroyed` between `writeSpill` and `setPrimaryClip`; `ExactWebView.swift:185-187` `apply(command:)` silently no-ops on `"navigate"` and `"postMessage"` (violating E7); `ExactWebView.kt:159-162` returns from main-thread `destroy()` before async ephemeral profile erasure completes.
6. **LIFO wake order:** `notifications/src/native.rs:311` and `background/src/native.rs:321` drain with `Vec::pop()` (LIFO) instead of `VecDeque::pop_front()` (FIFO), contradicting their documented oldest-first wake contract.
7. **Web Apple Sign-In:** `sign-in/web/apple.mjs:139-149` omits `.catch(() => {})` on `providerBridge.authenticate(...)` inside `Promise.race` (unhandled rejection on `destroy()`) and lacks a timeout/`cancel()` (unlike `google.mjs`).

### Reachable trigger
Invoke `destroy(otherSessionId)` in a multi-session host; cancel an in-flight Swift Task or Kotlin coroutine on auth/device/keyboard; fail `scheduler.cancel*` during Android background unregistration; wake two notifications/background jobs and call `drain_woken`; call `ExactWebView.swift` `apply(command:)` with `"navigate"`/`"postMessage"`.

### Actual vs. expected
- **Actual:** Foreign `sessionId` calls destroy active sessions; cancelled tasks/coroutines hang or leak native work; failed background cancellations strand signed-out jobs; `drain_woken` returns LIFO order; unsupported Swift webview commands silently no-op.
- **Expected:** Verify `sessionId` on every `destroy`/session call; wire `withTaskCancellationHandler` / `suspendCancellableCoroutine` and `shutdownNow()`; roll back or cancel before removing owner records; drain wakes FIFO; refuse or execute every documented command explicitly.
