# Authored inert content disappears from the Android canvas

**Open · P2 · Android canvas**

Reviewed at `c8fd61b7eb`. LLP 1184 covers UI modality disagreement and dropped plumbing.

**Verification** Booted an authored inert subtree in the Android host on Linux and traced Kotlin paint.

Put visible text inside an otherwise ordinary `column inert=true` on the current route. It should remain painted while interaction and accessibility navigation skip it. For a 200-wide column the Android host produced a 200 × 20 text node with `inert = true`. Android sends that value for the node, and the canvas returns before drawing either its content or its children. The video host uses the same paint exclusion.

The Android wire uses one flag for covered route entries and authored inertness, even though hiding a covered route and disabling interaction on visible content have different paint effects. Carry the covered-route paint decision separately. A device regression should check both pixels and input for an authored inert subtree and include a covered route as a control. [Scene semantics](../scene/src/read.rs#L178) · [Wire flag](../android/hybrid/src/lib.rs#L1134) · [Canvas paint](../android/hybrid/app/src/main/java/exact/android/ExactCanvasView.kt#L413) · [Video traversal](../android/hybrid/app/src/main/java/exact/android/video/ExactVideoHost.kt#L330)
