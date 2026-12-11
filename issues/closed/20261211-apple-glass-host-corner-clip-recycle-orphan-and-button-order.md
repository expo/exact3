# iOS `GlassHost` loses rounded corners under `solidDirect`, orphans recycled children, and clears `button.configuration` too late

**Status:** Closed
**Resolution:** Forwarded `view.layer` to `clipMaterialCornersHook` on `solidDirect` rounded boxes in `Style.swift` and `GlassHost.sync`, added `resetRecycledMaterialView` (`removingNode: false`) so row recycling reparents children out of discarded `GlassEffectView`s, and added `prepareButtonMaterialHook` before `controlFace` so `button.configuration` clears before `buttonFace` runs.
**Systems:** apple/swift (`Style.swift`, `RowRecycle.swift`, `ApplierApply.swift`), apple/glass (`GlassHost.swift`), apple/tool (`src/build/swift_hooks.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (incomplete reset; ordering seams), LLP 1053.000, LLP 1069.011, LLP 1251.000

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`GlassHost.swift` and its `Applier` integration have three visual and view-hierarchy defects:

1. **`solidDirect` strips corner radii from glass cards (`Style.swift:326-350`, `GlassHost.swift:447-449`):** Any `SceneBox` with `backgroundMaterial="glass"`, uniform `border-radius`, and a solid `background-color` hits the `solidDirect` fast path (`Style.swift:326`), removes `layers[id]`, and invokes `clipMaterialCornersHook(self, id, nil)`, leaving the `UIVisualEffectView` with unclipped square corners.
2. **Row recycle orphans child views (`RowRecycle.swift:39`, `swift_hooks.rs:1035`, `GlassHost.swift:195-239`):** `resetRecycledMaterial` calls `GlassHost.retire(..., removingNode: true)`. Because `removingNode == true`, `GlassHost.retire:232` skips `reparentChildren` and removes `effectView`, detaching all recycled child views left inside the discarded `GlassEffectView.contentView`.
3. **Late `button.configuration = nil` (`ApplierApply.swift:858, 866`, `GlassHost.swift:86-99, 364-371`):** When `buttonStyle="glass"` is removed from a `UIButton`, `buttonFace` runs before `materialFace` clears `button.configuration = nil`, leaving legacy button title and color styling unapplied.

### Reachable trigger
1. Render a rounded glass `SceneBox` with solid background color; recycle a virtualized list row containing a glass container with child views; or dynamically remove `buttonStyle="glass"` from a `UIButton`.

### Actual vs. expected
- **Actual:** Rounded glass cards render sharp square corners, recycled row children disappear when `effectView` is discarded, and un-glassed buttons lose legacy title/color styling.
- **Expected:** Pass corner radius clipping to `GlassHost` even on the `solidDirect` path, reparent children back to the host box before removing `effectView` during recycle (`removingNode: false`), and clear `button.configuration = nil` before `buttonFace` runs.
