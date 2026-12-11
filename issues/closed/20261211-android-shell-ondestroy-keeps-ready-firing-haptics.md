# `android/shell` `ExactWorldSurface.onDestroy()` leaves `ready = true` while `handle` is retained, firing haptics on destroyed Activity

**Status:** Closed
**Resolution:** Added a `volatile boolean destroyed` flag to `ExactWorldSurface.java`, cleared `ready = false` (both before and inside `synchronized (handleLock)`) in `onDestroy()` even when `nativeDestroy` retains the native handle for a late `surfaceDestroyed()`, and guarded `drainHaptics()`, `onNativeStatus()`, touch, key, and generic-motion callbacks with `destroyed || activity.isDestroyed() || activity.isFinishing()`. Verified by `android/shell/tests/boundary.rs::world_surface_ondestroy_clears_ready_and_guards_haptics_and_input`.
**Systems:** android/shell (`java/dev/exact/shell/ExactWorldSurface.java`, `src/android.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (mid-flight teardown; incomplete reset)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

When `ExactWorldSurface.onDestroy()` (`ExactWorldSurface.java:327-335`) executes before `surfaceDestroyed()`, `nativeDestroy(handle)` returns the retained non-zero `handle` (`android/shell/src/android.rs:190`), and `ExactWorldSurface.onDestroy()` never clears `ready = false`. Any already-queued `drainHaptics()` runnable (`ExactWorldSurface.java:210-221`) on the main executor still sees `handle != 0 && ready` and dispatches haptics against the destroyed `Activity` (whereas `onNativeStatus` explicitly guards `activity.isDestroyed() || activity.isFinishing()`).

### Reachable trigger
1. Destroy the host `Activity` hosting an `ExactWorldSurface` before `surfaceDestroyed()` fires while a `drainHaptics()` runnable is queued on the main executor.

### Actual vs. expected
- **Actual:** `ready` stays `true` while `handle` is retained, so `drainHaptics()` executes on a destroyed `Activity`.
- **Expected:** Clear `ready = false` in `onDestroy()` and check `activity.isDestroyed() || activity.isFinishing()` before dispatching haptics or input callbacks.
