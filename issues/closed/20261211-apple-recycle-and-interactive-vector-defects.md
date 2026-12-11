# iOS `GlyphTextView` loses VoiceOver label on recycle, `SceneVectorView` blocks chart scrubbing, and `RowRecycle` leaks view/layer state

**Status:** Closed
**Resolution:** Cleared `wireString`/`sourceText`/`decodedLines` in `GlyphTextView.resetRecycledGlyphText`, enabled `interactiveScrub` on `SceneVectorView` with full `Data` + `RuntimeOverlayKey` comparison and single `UIPanGestureRecognizer` reuse in `VectorView`, and reset `UILabel` defaults, `maskedCorners`, `ScopedPaintLayer`, and `button.slop` on recycle.
**Systems:** apple/swift (`GlyphTextView.swift`, `RowRecycle.swift`, `Button.swift`, `ApplierApply.swift`), apple/vectors (`Host.swift`, `swift/VectorView.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (incomplete reset; UI modality disagreement; under-keyed cache), LLP 1186.003 D4, LLP 1172.012 E5, LLP 1251.000

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Three view-recycling and interactive vector defects in iOS UIKit presentation:

1. **`GlyphTextView` permanently loses `accessibilityLabel` on recycle (`GlyphTextView.swift:79-105`):** `resetRecycledGlyphText()` does not clear `wireString` or `sourceText`. `resetRecycledCommon` sets `accessibilityLabel = nil`, and when the recycled view receives the same text/ink, `apply()` hits `wire == wireString && ink == inkColor` and returns early without restoring `accessibilityLabel`, leaving the view permanently unlabeled for VoiceOver.
2. **`SceneVectorView` disables all chart scrubbing and over-caches (`apple/vectors/Host.swift:43-47, 144-171`, `VectorView.swift:301-310`):** `SceneVectorView` hardcodes `isUserInteractionEnabled = false`, making `VectorView`'s chart-scrubbing `UIPanGestureRecognizer` unreachable by touch. `runtimeVectorFace` also keys caching solely on `wire.hashValue` (ignoring gradient/target/title updates and hash collisions) and stacks duplicate pan recognizers.
3. **Incomplete `RowRecycle` resets (`RowRecycle.swift:41-64`, `Button.swift:11-21`, `ApplierApply.swift:817-852`):** `takePooledView` skips `ApplierApply.swift:848` (`numberOfLines = 0, textColor = .label`), leaking stale `textColor`, `numberOfLines`, and `lineBreakMode` across recycled `UILabel`s; `poolRemovedLayer` does not reset `maskedCorners` or `ScopedPaintLayer.paintedScheme`; `resetRecycledButton` does not reset `button.slop`.

### Reachable trigger
1. Recycle a `GlyphTextView` with identical text and inspect VoiceOver `accessibilityLabel`; touch-scrub an interactive chart rendered via `SceneVectorView`; or recycle list rows containing `UILabel`s, rounded/themed `ScopedPaintLayer`s, or slopped buttons.

### Actual vs. expected
- **Actual:** Recycled `GlyphTextView`s become invisible to VoiceOver, interactive charts cannot be scrubbed and drop non-wire updates, and recycled labels/layers/buttons inherit stale state from prior rows.
- **Expected:** Clear `wireString`/`sourceText` (or always restore `accessibilityLabel`) on recycle, enable user interaction on interactive `SceneVectorView`s without duplicating gesture recognizers or hashing only `wire.hashValue`, and reset `UILabel`, `ScopedPaintLayer`, `maskedCorners`, and `button.slop` in `RowRecycle`.
