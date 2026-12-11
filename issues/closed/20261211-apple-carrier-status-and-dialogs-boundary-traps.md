# iOS boundary traps: `URLCarrier.finish` unchecked `UInt16(statusCode)`, `Dialogs.swift` force-unwrap on `UIAlertAction.Style`, and dropped `completed` callback on concurrent dismiss

**Status:** Closed
**Resolution:** Bounds-checked `response.statusCode` via `UInt16(exactly:)` in `apple/transport/Carrier.swift`, replaced `UIAlertAction.Style(rawValue:)!` with `?? .default` in `apple/swift/Dialogs.swift` (and updated its `seed_patches.json` anchor), and ensured `dismiss` invokes `completed` on early-return paths via `transitionCoordinator` or direct call.
**Systems:** apple/transport (`Carrier.swift`), apple/swift (`Dialogs.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (numeric narrowing; boundary traps; mid-flight teardown)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Three defensive boundary defects in iOS transport and dialog presentation:

1. **Unchecked `UInt16(response.statusCode)` (`apple/transport/Carrier.swift:612`):** Converts `Int` HTTP `statusCode` directly to `UInt16` without bounds checking, trapping if a malformed or synthetic `HTTPURLResponse` carries a negative or `> 65535` status code.
2. **Force-unwrap on `UIAlertAction.Style(rawValue:)!` (`apple/swift/Dialogs.swift:277`):** Unconditionally force-unwraps `UIAlertAction.Style(rawValue: Int(action.style))!`, trapping if an unrecognized or out-of-range style wire value is supplied.
3. **Dropped `completed` callback on concurrent dismiss (`apple/swift/Dialogs.swift:656-658, 684-699`):** When a dialog dismissal races with another dismiss transition, lines `656-658` return without invoking the `completed` continuation callback, stalling serialized dialog transition queues waiting on completion.

### Reachable trigger
1. Deliver an out-of-range `HTTPURLResponse.statusCode` to `URLCarrier.finish`, pass an unrecognized alert action style value to `Dialogs.swift:277`, or trigger concurrent dialog dismissal transitions in `Dialogs.swift:656-699`.

### Actual vs. expected
- **Actual:** `UInt16(response.statusCode)` and `UIAlertAction.Style(rawValue:)!` fatally trap the process, and concurrent dismiss drops `completed` leaving queued dialog transitions wedged.
- **Expected:** Use `UInt16(exactly: response.statusCode)` (failing closed on out-of-range codes), default or refuse invalid `UIAlertAction.Style` raw values without force-unwrapping, and always invoke `completed` on every exit path in `Dialogs.swift`.
