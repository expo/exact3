# `android/shell` `ExactWorldSurface.ensureGlyphs()` deadlocks UI thread against `surfaceDestroyed` on `handleLock` and uses non-volatile DCL

**Status:** Closed
**Resolution:** Made `ExactWorldSurface.glyphs` `volatile` and synchronized `ensureGlyphs()` on a dedicated `glyphsLock` instead of `handleLock` so frame-thread text shaping/rasterization callbacks can never deadlock against `surfaceDestroyed`. Verified by `android/shell/tests/boundary.rs::world_surface_haptics_stay_zero_permission_and_ensure_glyphs_avoids_handle_lock`.
**Systems:** android/shell (`java/dev/exact/shell/ExactWorldSurface.java`, `src/crossing.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (thread affinity, locks, and mid-flight teardown)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactWorldSurface.surfaceDestroyed()` (`ExactWorldSurface.java:290-301`) runs on the UI thread, acquires `synchronized (handleLock)`, and calls `nativeSurfaceDestroyed(handle, token)`, which blocks up to `WINDOW_WAIT_BOUND` (1 s) waiting for the frame thread to drop its `Window<NativeWindow>` (`android/shell/src/crossing.rs:548-567`). Meanwhile, `ensureGlyphs()` (`ExactWorldSurface.java:188-208`), invoked synchronously from the frame thread via `onNativeShapeLine` or `onNativeRasterizeGlyph`, acquires `synchronized (handleLock)` when `glyphs == null`. Additionally, `private ExactWorldGlyphs glyphs` (`ExactWorldSurface.java:97`) is non-volatile, making the double-checked locking pattern a JMM publication race.

### Reachable trigger
1. Tear down or background an `ExactWorldSurface` while the frame thread is executing its first OS text shaping/rasterization callback (`onNativeShapeLine` or `onNativeRasterizeGlyph`).
2. Observe the UI thread holding `handleLock` inside `nativeSurfaceDestroyed` while the frame thread blocks on `handleLock` inside `ensureGlyphs()`.

### Actual vs. expected
- **Actual:** AB-BA deadlock between the UI thread and frame thread until the 1 s `WINDOW_WAIT_BOUND` expires, freezing the UI thread for 1 s and reporting a spurious `WaitOutcome::TimedOut`, plus an unsafe non-volatile DCL publication of `glyphs`.
- **Expected:** Initialize `ExactWorldGlyphs` eagerly (`private final`) or synchronize on a dedicated lock with a `volatile` field so the frame thread never acquires `handleLock` (matching `onNativeStatus`, `onNativeHapticsAvailable`, and `onNativeRecord`).
