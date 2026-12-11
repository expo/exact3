# `android/hybrid` `ExactVideoHost` clears saved positions on `whole` deltas, recreates players on Z-reorder, leaks codecs on error, and logs raw URLs

**Status:** Closed
**Resolution:** Updated `ExactVideoHost.clear()` to preserve `savedPositions` across `whole` deltas while adding `ExactVideoHost.resetAll()` for decode-failure hard resets (`Scene.kt` / `ExactActivity.kt`), replaced `removeViewAt`/`addView` Z-reordering in `syncStackOrder` with strictly negative `View.z` ordering (`computeVideoStackZ`) so live `TextureView` surfaces never detach, called `releasePlayer(binding)` in `MediaPlayer.setOnErrorListener` and setup error cleanup to prevent `MediaCodec` leaks, and redacted URLs and raw exception messages from error logs (`formatVideoErrorLog` / `formatVideoSetupErrorLog`). Verified by `VideoCanvasTest` and `android/hybrid/tests/video.rs`.
**Systems:** android/hybrid (`video/ExactVideoHost.kt`, `Scene.kt`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (incomplete reset; platform lifecycle cliff; trust boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactVideoHost.kt` has four playback-lifecycle and privacy defects:

1. **Lost playback position on `whole` deltas (`ExactVideoHost.kt:91-98`, `Scene.kt:368`):** `ExactVideoHost.clear()` runs on every `whole` delta (such as a dark-mode toggle) and calls `savedPositions.clear()`, wiping playback positions of all scrolled-out live videos even though `sync()` already prunes dead entries via `savedPositions.retainWhere` (`ExactVideoHost.kt:267-275`).
2. **Player destruction on Z-order changes (`ExactVideoHost.kt:283-299`):** `syncStackOrder` reorders visible videos with `rootLayout.removeViewAt(currentIndex)` followed by `rootLayout.addView(...)`, detaching live `TextureView`s from the window, firing `onSurfaceTextureDestroyed`, and destroying and re-preparing the `MediaPlayer` over the network whenever another video enters above an existing one.
3. **Hardware `MediaCodec` leak on playback error (`ExactVideoHost.kt:639-645`):** `onErrorListener` sets `binding.prepared = false` without calling `releasePlayer(binding)`.
4. **Raw URL and exception message logging (`ExactVideoHost.kt:640, 649`):** Error logs print raw `src=${spec.src}` (which may contain signed or authenticated query tokens) and raw `${e.message}` to logcat.

### Reachable trigger
1. Scroll a playing `<video>` offscreen and toggle Dark Mode (`whole` delta); insert a second video ahead in Z-order; or trigger a `MediaPlayer` error on a signed video URL.

### Actual vs. expected
- **Actual:** Scrolled-out videos reset to `0:00`, Z-reordered videos teardown and rebuffer, errored players leak `MediaCodec` decoders, and signed URLs/exception strings leak to logcat.
- **Expected:** Preserve `savedPositions` across `whole` deltas until `sync()` prunes unmounted IDs, reorder views without detaching active `TextureView` surfaces (or use `bringToFront`/elevation), call `releasePlayer(binding)` on error, and redact URLs and raw exception messages from logcat.
