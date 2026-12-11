# `android/hybrid` `PlatformHttpEngineBackend.execute` throws synchronously on `ExactOwner`, wedging `FlightState::InFlight`, and lacks request timeouts

**Status:** Closed
**Resolution:** Added URL validation (`isValidHttpRequestUrl`), synchronous `RuntimeException` handling returning async `HTTP_FAIL_REFUSED`, and `RequestTimeoutGuard` connect/read/total timeouts (8 s / 10 s / 30 s) in `PlatformHttpEngineBackend.kt`, plus defensive sync-throw and shutdown `RejectedExecutionException` guards in `OwnerHttpCoordinator.dispatch` and `PooledUrlConnectionBackend.execute`. Verified by `HttpTransportTest`.
**Systems:** android/hybrid (`PlatformHttpEngineBackend.kt`, `HttpTransport.kt`, `ExactActivity.kt`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (halfway failure and unwinding; unbounded wait; OS-version cliffs)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

On Android API 34+ (or API 31+ with S-ext >= 7), `drainOwner()` (`ExactActivity.kt:1009-1033`) takes a delta (putting Rust `Session` into `FlightState::InFlight`) and dispatches HTTP requests through `OwnerHttpCoordinator.dispatch` (`HttpTransport.kt:152-169`) into `PlatformHttpEngineBackend.execute` (`PlatformHttpEngineBackend.kt:47-52, 177-206`). Unlike `PooledUrlConnectionBackend` (`HttpTransport.kt:371-372, 566-581`), which validates schemes and runs `URL`/`openConnection`/`addRequestProperty` inside a worker `try/catch` returning `HTTP_FAIL_REFUSED`, `PlatformHttpEngineBackend.execute` invokes `newUrlRequestBuilder`, `builder.addHeader`, `builder.build()`, and `req.start()` synchronously on `ExactOwner` with no `try/catch`, and configures no connect, read, or total request timeout.

### Reachable trigger
1. On Android API 34+ (or API 31+ with S-ext >= 7), trigger an HTTP request with a malformed or non-HTTP URL, a header rejected by `HttpEngine` (`IllegalArgumentException`), or against a closed shared `HttpEngine` (`IllegalStateException`).
2. Alternatively, issue a request against a blackholed TCP peer on API 34+.

### Actual vs. expected
- **Actual:** A synchronous exception unwinds out of `drainOwner()` before `ExactActivity.kt:1121` delivers the delta or acknowledges `flightSeq`, leaking the request ID in `PendingHttpTracker`, never calling `failHttp`, and permanently wedging `FlightState::InFlight` so no future scene updates can render. A blackholed peer hangs `PendingHttpTracker` and `reportFullyDrawn()` indefinitely.
- **Expected:** Validate URLs and catch `RuntimeException` inside `PlatformHttpEngineBackend.execute` to report `HTTP_FAIL_REFUSED` asynchronously, and enforce connect/read/total timeouts matching `PooledUrlConnectionBackend` (8 s connect / 10 s read).
