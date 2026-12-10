# Apple video enlarges clips with explicit object-fit none or scale-down

**Open · P2 · apple/video**

Reviewed at `c8fd61b7eb`. LLP 1184 covers closed vocabularies and copy-paste drift.

**Verification** Traced the scene row through both native hosts.

Show a 160 × 90 clip in a 320 × 180 box and set `object-fit` to `none` or `scale-down`. In either case the clip should retain its intrinsic dimensions. The Apple view uses aspect-fit gravity for both values, doubling the displayed size. The Android branch distinguishes both from `contain`.

The scene carries distinct values 4 and 5 all the way to `SceneVideoView.configure`. Its gravity switch handles only fill and cover explicitly. Account for the item’s presentation size when sizing and clipping the video, including after a source or bounds change. Verify with a clip smaller than its box and one larger. [Scene publication](../engine/core-engine/src/publication.rs#L1041) · [Apple gravity](../apple/video/VideoView.swift#L165) · [Android transform](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L694)
