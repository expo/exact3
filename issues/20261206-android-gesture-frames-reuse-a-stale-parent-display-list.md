# Android can freeze a dragged child inside a cached parent display list

**Status:** Open  
**Systems:** Android hybrid gestures and rendering  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Two sources of truth · Incomplete walks and dirty propagation  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by reading the gesture frame and hardware drawing paths.

Put a draggable child under a non-scrolling, hardware-cacheable root with one child. Draw it once and drag the child without changing any Contract scene property. On gesture frames the child translation changes and pointer hit testing uses the new translation. The parent replays its original display list, which recorded the child at its old position.

Gesture updates change the transform and invalidate the host view at lines 86–94 and 430–437. The cached parent records its descendants only when dirty, resized or missing its display list at lines 311–344. The single-child case records the child directly into its parent. The child's new transform is therefore never read on the next paint. [Gesture frame](../android/hybrid/app/src/main/java/exact/android/GestureController.kt) · [Canvas recording and hit testing](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt)

Invalidate the recorded ancestors of a node whose gesture transform changes, or apply that transform outside their recordings. Check consecutive frames of a nested drag on a hardware canvas with a clean, unchanged parent.
