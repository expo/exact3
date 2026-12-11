# `@exact/notifications` Web `validateTapUrl` dot-segment traversal check is dead code, and Rust/Swift/Android drift on `%2e%2e` and IPv6 authorities

**Status:** Closed
**Systems:** modules/packages (`modules/packages/notifications/web/notifications.mjs`, `modules/packages/notifications/src/native.rs`, `modules/packages/notifications/swift/ExactNotifications.swift`, `modules/packages/background/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Inspected raw and percent-decoded path segments for `.`/`..` traversal before URL normalization across Web `notifications.mjs`, Rust `notifications/src/native.rs`, Swift `ExactNotifications.swift`, and Android `ExactNotifications.kt`, and added strict bracketed IPv6 and numeric port parsing to `notifications/src/native.rs` and `background/src/lib.rs`.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, cross-host drift), P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

1. **Dead traversal check on Web (`modules/packages/notifications/web/notifications.mjs:39,68`, verified by running):** `new URL(trimmed)` normalizes `..` segments before line 68 checks `parsed.pathname.split("/").includes("..")`, rendering the traversal check completely dead.
2. **Encoded traversal and IPv6 authority bugs (`modules/packages/notifications/src/native.rs:88-113`, `ExactNotifications.swift:110-115`, verified by reading):** Rust checks only raw path segments, admitting `%2e%2e`, corrupts bracketed IPv6 literals via `authority.rsplit_once(':')`, and accepts non-numeric `:notaport` suffixes. Sibling `modules/packages/background/src/lib.rs:82-85` has the same IPv6 `rsplit_once(':')` bug.

### Reachable trigger
Call `validateTapUrl("https://notes.example/notes/../admin", ...)` in `modules/packages/notifications/web/notifications.mjs`, or pass `%2e%2e` / bracketed IPv6 / `:notaport` URLs to `notifications/src/native.rs` or `background/src/lib.rs`.

### Actual vs. expected
- **Actual:** Web `validateTapUrl` silently resolves and returns `"https://notes.example/admin"` instead of throwing; Rust accepts `%2e%2e` and misparses IPv6/non-numeric port authorities.
- **Expected:** Inspect raw and percent-decoded path segments for `.`/`..` before URL normalization on every host (matching `modules/packages/notifications/src/tests.rs:339-347` and P13), and parse bracketed IPv6 and numeric ports strictly.
