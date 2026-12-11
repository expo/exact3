# iOS `WindowHost.swift` uses `withContiguousStorageIfAvailable`, silently dropping `webpage_origin` and `open` on bridged `NSString`s

**Status:** Closed
**Resolution:** Replaced `utf8.withContiguousStorageIfAvailable` in `apple/swift/WindowHost.swift` with mutable-copy `withUTF8` so bridged `NSString` values always pass contiguous UTF-8 bytes to `exact_session_set_webpage_origin` and `exact_session_open`.
**Systems:** apple/swift (`WindowHost.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (Swift/Foundation UTF-8 bridging pitfalls; silent no-op), LLP 1212.000 D1, D4, RULES.md P10, P13

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/swift/WindowHost.swift:33-35, 106-112` calls `string.utf8.withContiguousStorageIfAvailable { ... }` to pass `ExactWebpageOrigin` to `exact_session_set_webpage_origin` and single-window URLs to `exact_session_open`. When a Swift `String` is backed by a bridged UTF-16 `NSString` (such as values read from `Bundle.main.object(forInfoDictionaryKey:)` or `URL.absoluteString`), `withContiguousStorageIfAvailable` returns `nil` without executing its closure.

### Reachable trigger
1. Configure `ExactWebpageOrigin` in `Info.plist` (bridged as `NSString` from Foundation `Bundle`), or trigger single-scene iPhone `WindowIntent::Open` with a Foundation-bridged `String`.

### Actual vs. expected
- **Actual:** The closure never runs; `exact_session_set_webpage_origin` or `exact_session_open` is silently skipped with no error.
- **Expected:** Use `var copy = string; copy.withUTF8 { ... }` (or `Array(string.utf8).withUnsafeBufferPointer`), which always provides contiguous UTF-8 bytes even for bridged `NSString`s.
