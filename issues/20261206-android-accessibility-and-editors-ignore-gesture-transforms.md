# Android accessibility bounds and native text fields stay behind when their container moves

**Status:** Open  
**Systems:** Android hybrid accessibility, editing and gesture geometry  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** UI modality disagreement · Units, clocks and coordinates  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by reading painting, pointer, accessibility and native field geometry.

Translate a gesture-enabled root horizontally with a pressable child and a native editable field. Drawing and pointer hit testing apply the root transform. The virtual accessibility node reports its old screen rectangle and the native editor stays at its original layout margins. A user following accessibility focus or tapping the visible editing position encounters a different target.

`hitNode` inverts the current transform at line 948. The accessibility walk at lines 1039–1075 adds layout offsets and scroll positions, then passes its rectangle to `setBoundsInScreen` at line 1096. The native field walk at lines 512–530 adds the same untransformed offsets and uses them as margins at lines 564–578. Neither walk composes the gesture transform. This occurs even with a transform on the uncaptured root itself. [Canvas and accessibility geometry](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt) · [Native field placement](../android/hybrid/app/src/main/java/exact/android/ExactActivity.kt)

Use the current scene-to-screen transform for accessibility bounds and native overlays, and refresh them as a gesture moves. Check one translated container with both control types, including its clipped bounds.
