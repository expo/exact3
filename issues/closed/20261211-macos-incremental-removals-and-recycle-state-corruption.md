# macOS drops non-raising side-table removals, leaks styles/recycled state, and corrupts reused `CAShapeLayer`

**Status:** Closed
**Systems:** host/macos (`swift/Applier.swift`, `swift/Controls.swift`, `swift/RowRecycle.swift`, `swift/Text.swift`, `swift/Images.swift`, `src/links.rs`, `src/links_optional.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Verified non-Node/non-Entry side-table removal dirtying in `Applier.swift`; reset `textColor`/`placeholder` on fields, removed stale `MacMaterialView` subviews via `removeAppMaterialFromBox`, cleared scroll `applyRoundedClip`, and cleared removed `ColourScope` `view.appearance` via `installedColourScopes` tracking; replaced reused `CAShapeLayer` fill layers with a fresh `CALayer` when transitioning to uniform radius in `SceneBoxView.updateLayer`; and cleared `accessibilityIdentifier`, `appearance`, `MacMaterialView`, `scrollReports`, and `hoveredNode`/`pendingFocusOutNode` on row recycle and node removal, with regression assertions in `host/macos/tests/hostless.rs`.
**Severity:** P1
**Related:** LLP 1184 (incomplete walks; incomplete reset; stale layer reuse), LLP 1252 D3, Slice 1b

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/macos` leaves stale presentation state across incremental revisions and row recycling in four places:

1. **Side-table removals ignored (`Applier.swift:58-68`, contrast `apple/swift/ApplierApply.swift:301-304`):** `Applier.swift:62-67` omits `revision.removals` for non-Node/non-Entry side tables. Removing `ClipRect`, `TextColour`, `TextStyle`, `Slop`, `FieldHints`, `Material`, or `ColourScope` from an existing node leaves the old visual/behavioral property permanently stuck.
2. **Incomplete property resets even when touched (`Applier.swift:344`, `Text.swift:279-286`, `Images.swift:420-433`, `links.rs:689-699`, `links_optional.rs:94-101, 378-390`):** `SceneTextField` never resets `textColor` or `placeholder`; `applyAppMaterialOnBox` never removes `MacMaterialView`; `configureMacScrollView` never clears `applyRoundedClip`; `applyAppColourScopes` never resets `view.appearance = nil`.
3. **`CAShapeLayer` reuse corruption (`Controls.swift:207-217`):** When `SceneBoxView.updateLayer` transitions from per-corner radii (`fillLayer = CAShapeLayer` with `path`/`fillColor`) to uniform radius (`fill = fillLayer ?? CALayer()`), it reuses the `CAShapeLayer` without clearing `path` and `fillColor`, painting both shapes simultaneously.
4. **Incomplete recycle resets (`RowRecycle.swift:68-105`, `Controls.swift:60-87, 240`):** Recycled `SceneTextView`, `MacGlyphTextView`, `SceneImageView`, `SceneVectorView`, `SceneVideoView`, and `SceneScrollView` never clear `accessibilityIdentifier`; `SceneScrollView` never removes `old` from `scrollReports.*`; `SceneBoxView` never clears `MacMaterialView` or `appearance`; and `SessionView.hoveredNode` retains stale `old`.

### Reachable trigger
1. Dynamically remove a side-table style (`ClipRect`, `TextColour`, `Material`, `ColourScope`, etc.) on a mounted macOS node; transition a box from per-corner `border-radius` to uniform `border-radius`; or recycle list rows containing boxes, scrollers, or hovered/identified views.

### Actual vs. expected
- **Actual:** Removed side tables persist visually, uniform-radius boxes paint stale per-corner `CAShapeLayer` paths underneath, and recycled rows retain stale `accessibilityIdentifier`, `scrollReports`, `MacMaterialView`, `appearance`, and `hoveredNode`.
- **Expected:** Include all side-table removals in `Applier`'s touched set (matching iOS `ApplierApply.swift:301-304`), reset cleared properties cleanly, replace or clear `path`/`fillColor` when leaving per-corner `CAShapeLayer` mode, and reset all listed per-node state in `RowRecycle`.
