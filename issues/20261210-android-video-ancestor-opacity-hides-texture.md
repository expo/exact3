# A translucent Android ancestor can hide its video behind the canvas

**Open · P2 · Android video**

Reviewed at `c8fd61b7eb`. LLP 1184 covers cross-boundary rendering and incomplete propagation.

**Verification** Traced the Android layer operations and reproduced their compositing order on a software canvas.

Give the root an opaque red background. Put a video inside a transparent column with opacity 0.5. Android first paints the red root, then starts an isolated alpha layer for the column. The video clears a rectangle in that layer. Compositing a cleared transparent rectangle back over the red root leaves an opaque red pixel, which hides the `TextureView` underneath. Replaying those layer operations returned RGBA `[255, 0, 0, 255]` at the video center.

The canvas excludes the video itself from `saveLayerAlpha`, but an ancestor’s layer still encloses its clear operation. Apply the video cutout to the root canvas at the correct point in paint order, preserving ancestor opacity on the projected video and coverage by later siblings. Compare pixels for opacity on the video and opacity on its parent. [Ancestor alpha layer](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt#L521) · [Video clear](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt#L528) · [Layer restore](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt#L685)
