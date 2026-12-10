# Scrolling a video out of view loses its playback position on Android

**Open · P2 · Android video**

Reviewed at `c8fd61b7eb`. LLP 1184 covers incomplete reset and recycled reuse.

**Verification** Traced the Android viewport, teardown and player preparation paths.

Play a video past its opening seconds, scroll it fully outside a clipped viewport, then scroll it back without changing its node, generation or source. The first scroll excludes it from `live` and retires the binding. The returning node gets a fresh `MediaPlayer`. No position is saved during retirement or restored during preparation. A paused player explicitly seeks to zero.

LLP 1042.001 D1 assigns playback position to the media node so it survives a change of view or player. Keep the position for the same node, generation and source across viewport eviction. Exercise this with a distinctive timestamp and check both the timestamp and playing/paused state after scrolling back. [Visibility test](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L254) · [Retirement](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L307) · [Playback preparation](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L649)
