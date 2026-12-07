# An Android native field stays visible through a deeply nested opaque overlay

**Status:** Open  
**Systems:** Android hybrid text fields and scene occlusion  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Incomplete walks and dirty propagation · Boundaries  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by reading the native field synchronization path.

Place a text field below a later full-size sibling containing five transparent layout wrappers and an opaque child covering the field. Moving that opaque child one wrapper closer can hide the native field. With the deeper nesting, the canvas still paints the opaque child but the `EditText` remains above the canvas and accepts input.

`subtreeCovers` tests each node's own paint at lines 475–490, then stops descending at depth four on line 491. Field synchronization interprets the resulting `false` as visible and mounts the editor into the root layout at line 560. The Android canvas draws the same children recursively without this four-level rendering cutoff. [Field occlusion and installation](../android/hybrid/app/src/main/java/exact/android/ExactActivity.kt) · [Canvas subtree drawing](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt)

Traverse the covered part of the actual painted subtree, retaining the existing intersection pruning. Cover an opaque descendant just above and just below the current cutoff and check visibility and input focus.
