# Android omits videos at scene depth 64 and beyond

**Open · P2 · Android video**

Reviewed at `c8fd61b7eb`. LLP 1184 covers incomplete walks and boundaries.

**Verification** Compiled a nested Contract and booted the Android host on Linux, then traced Kotlin traversal.

Nest a 120 × 60 video beneath 66 ordinary 250 × 150 columns. The Android session booted, produced one `EXVD` video row and laid the node out at 120 × 60 with 66 ancestors. The Kotlin paint-order walk starts at depth zero and returns at depth 64 before examining the node or any children. The valid video therefore never reaches binding creation.

The compiler accepts up to 256 nested view sites and the core layout depth is 128. Use the supported scene depth for both traversal and ancestor calculations. Check playback discovery, geometry and clipping just below and above 64 levels. [Compiler depth](../contract/syntax/src/parser.rs#L1092) · [Layout depth](../engine/core/src/layout_seam.rs#L41) · [Video walker](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L329) · [Ancestor walk](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L199)
