# `android/shell` `ExactWorldSurface.dispatchHaptic` throws uncaught `SecurityException` without `VIBRATE` permission

**Status:** Closed
**Resolution:** Removed the `Vibrator.vibrate` fallback in `android/shell/java/dev/exact/shell/ExactWorldSurface.java` so world haptics use zero-permission `View.performHapticFeedback` only, matching `GestureController.kt` and `ExactGestureBridge.java`. Verified by `android/shell/tests/boundary.rs::world_surface_haptics_stay_zero_permission_and_ensure_glyphs_avoids_handle_lock`.
**Systems:** android/shell (`java/dev/exact/shell/ExactWorldSurface.java`), android/hybrid (`AndroidManifest.xml`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (OS-version and platform cliffs; trust boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactWorldSurface.java:250-261` implements a fallback in `dispatchHaptic()` that calls `vibrator.vibrate(VibrationEffect.createOneShot(ms, amp))` (`ExactWorldSurface.java:259`) whenever `target.performHapticFeedback(constant)` returns `false`. Embedded-world hybrid apps (`apps/plant-life`, `apps/vector-swarm`, `apps/chronobounce`) ship with `android/hybrid/app/src/main/AndroidManifest.xml:1-27`, which declares only `INTERNET` and `ACCESS_NETWORK_STATE` and does not request `android.permission.VIBRATE`.

### Reachable trigger
1. Disable touch/haptic feedback in Android Settings (or run on a device where `View.performHapticFeedback` returns `false`).
2. Launch an embedded-world app such as `apps/plant-life`, `apps/vector-swarm`, or `apps/chronobounce` and trigger any `WorldHaptic` cue.

### Actual vs. expected
- **Actual:** `VibratorManagerService` throws an uncaught `SecurityException: Requires VIBRATE permission` on the main executor, crashing the app.
- **Expected:** Use zero-permission `View.performHapticFeedback` only, or guard `Vibrator.vibrate` against missing `VIBRATE` permission and `SecurityException` (matching siblings `GestureController.kt:937-954` and `ExactGestureBridge.java:159-170`).
