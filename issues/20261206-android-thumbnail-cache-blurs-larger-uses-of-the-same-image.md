# Android reuses a thumbnail when the same image is later shown at full size

**Status:** Open  
**Systems:** Android hybrid image decoding and canvas  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Under-keyed caches and unstable identity · The second call  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by reading the decode, cache and draw paths.

Display a 1024 × 1024 image at 32 × 32 physical pixels, then display the same URL at 512 × 512 in the same session. The first request selects a sampling factor of 32 and caches a 32 × 32 bitmap. The second request returns that bitmap immediately and the canvas stretches it to 512 × 512. Requesting the larger size first selects a different decode.

`getOrFetch` receives the destination size from the canvas. Both its cache and its in-flight deduplication use only the URL at lines 594–598, while lines 618–634 use the requested dimensions to choose the bitmap stored under that URL. A larger request arriving during the first fetch also loses its size requirement. [Image store](../android/hybrid/app/src/main/java/exact/android/Scene.kt) · [Canvas image draw](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt)

Track the decoded resolution for each URL and upgrade when the cached image cannot serve a larger draw, including when a smaller decode is in flight. Check both request orders and overlapping requests for one asset.
