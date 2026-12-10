# Android scales an off-center video around the wrong point during a parent gesture

**Open · P2 · Android video**

Reviewed at `c8fd61b7eb`. LLP 1184 covers units, coordinates and cross-boundary rendering.

**Verification** Traced the two Android transforms and checked their numerical results with a 2D transform.

Place a 20 dp wide video at x = 120 inside a 200 dp wide parent at x = 0. Apply a gesture scale of 2 to the parent. The canvas scales about the parent center at x = 100, moving the video center from 130 to 160 and its bounds to 140–180. The video host leaves the view’s center at 130 and scales it about its own center, yielding bounds 110–150. The texture and the canvas hole overlap only partly.

The video host adds parent translations to its origin but applies accumulated scale and rotation to the final view. Compose the ancestor matrices around their actual pivots to project the video and its clips. Exercise an off-center child under both a scale and a rotation. [Canvas pivot](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt#L481) · [Accumulated origin and scale](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L227) · [View placement](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L462) · [View transform](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L515)
