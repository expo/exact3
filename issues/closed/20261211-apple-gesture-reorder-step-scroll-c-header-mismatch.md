# iOS `exact_gesture_reorder_step_scroll` C header omits `uint64_t list_node` parameter, breaking gesture builds

**Status:** Closed
**Systems:** apple/tool (`src/build/gesture_hooks.rs`), apple (`src/gestures.rs`, `swift/GestureBridge.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `GESTURE_BRIDGE_C_HEADER` in `apple/tool/src/build/gesture_hooks.rs` to declare `bool exact_gesture_reorder_step_scroll(void *, uint64_t, double, double, double);` matching Rust (`apple/src/gestures.rs`) and Swift (`apple/swift/GestureBridge.swift`).
**Severity:** P0
**Related:** LLP 1184 (cross-boundary FFI; asymmetric pairs), LLP 1215.002 D2, LLP 1215.004, RULES.md P3

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/tool/src/build/gesture_hooks.rs:25` emits the 4-parameter C declaration `bool exact_gesture_reorder_step_scroll(void *, double, double, double);` into `Links.h`, whereas Rust exports 5 parameters (`apple/src/gestures.rs:786-792`: `(void *, uint64_t list_node, double, double, double)`) and Swift invokes it with 5 arguments (`apple/swift/GestureBridge.swift:319-320`).

### Reachable trigger
1. Build any iOS app that uses `gesture="..."` or drag-to-reorder (`reorderFor`, `reorderGroup`, or `reorderdrop`).

### Actual vs. expected
- **Actual:** `swiftc` fails to compile `GestureBridge.swift` due to argument count/type mismatch against `Links.h`.
- **Expected:** Declare `bool exact_gesture_reorder_step_scroll(void *, uint64_t, double, double, double);` in `apple/tool/src/build/gesture_hooks.rs:25` to match `apple/src/gestures.rs:786-792` and `GestureBridge.swift:319-320`.
