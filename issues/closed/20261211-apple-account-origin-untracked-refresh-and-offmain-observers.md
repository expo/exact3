# iOS `AccountOrigin` omits token refresh flights from cancellation tracking, registers off-main `NotificationCenter` observers, and force-unwraps empty strings

**Status:** Closed
**Resolution:** Tracked OAuth refresh requests in `AccountOrigin.in_flight` behind `ExchangeGate` so sign-out, account switch, and `Drop` cancel them immediately, registered `NotificationCenter` observers in `AccountOriginHost.swift` on `queue: .main`, and removed `baseAddress!` force-unwraps on empty strings in `apple/account-origin/swift/Hooks.swift`.
**Systems:** apple/account-origin (`src/host.rs`, `swift/AccountOriginHost.swift`, `swift/Hooks.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (mid-flight cancellation and teardown; thread affinity; boundary traps), LLP 1172.009 E5, E11, E15, RULES.md P12

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/account-origin` has three lifecycle, threading, and FFI boundary bugs:

1. **Untracked OAuth refresh flights (`apple/account-origin/src/host.rs:385-394, 468, 603-608`):** `door.take_refresh()` never inserts its request ID into `self.in_flight` (unlike `Exchange` and `take_work`). When the user signs out, switches accounts, or tears down the host, `self.cancel(|f| f.generation != generation)` and `Drop` do not cancel the in-flight refresh; it stays live up to 60 s (`TOKEN_WAIT`) and keeps `origin.settled() == false`.
2. **Off-main `NotificationCenter` callbacks (`AccountOriginHost.swift:335-343`):** `protectedData` and `becameActive` observers are registered with `queue: nil`. Any notification posted off the main thread calls `entries.protectedData` or `entries.pump` off-main, causing a Rust `&mut Product` data race / UB and off-main UIKit mutation.
3. **Empty-string force-unwrap crash (`Hooks.swift:49-51`):** `u.baseAddress!` and `c.baseAddress!` force-unwrap `nil` when either Swift `String` is empty, crashing immediately.

### Reachable trigger
1. Sign out or switch accounts while an OAuth token refresh HTTP request is stalled; post `protectedDataDidBecomeAvailable` or `didBecomeActive` off-main; or pass an empty string to `Hooks.swift:49-51`.

### Actual vs. expected
- **Actual:** Stalled token refreshes are never cancelled on sign-out/drop, off-main notifications race `&mut Product` and UIKit, and empty strings crash on force-unwrap.
- **Expected:** Track refresh requests in `self.in_flight` for generation/drop cancellation, register observers with `queue: .main`, and avoid force-unwrapping `baseAddress` on empty UTF-8 buffers.
