# iOS `RowRasterHost` freezes Dark Mode while idle, locks in blurry 1x drafts, swaps stale bitmaps, and mishandles clips and RTL alignment

**Status:** Closed
**Resolution:** Wired `SessionView.traitCollectionDidChange` to `RowRasterHost.refreshTraits` with legibility/contrast/layoutDirection/displayGamut in the trait signature, keyed 1x draft tiles with `draftKey` separately from full-scale cache keys, guarded async completions by cancellation token, `envEpoch`, and expected key, invalidated `pendingOffscreenRows` against `removedSet` subtrees, implemented `pushClip`/`popClip` painting and overflow-safe pixel bounds, preserved explicit `text-align: left` (ordinal 4) in RTL, and updated `!typography` `rowRasterTextStyle`.
**Systems:** apple/row-raster (`RowRasterHost.swift`, `RowRasterPainter.swift`), apple/swift (`Applier.swift`), apple/tool (`src/build/swift_hooks.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (mid-flight cancellation; incomplete dirty propagation; UI modality drift), LLP 1238.000 D1-D3, LLP 1250.002 D1-D3

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`RowRasterHost.swift`, `RowRasterPainter.swift`, and `swift_hooks.rs` contain five defects in off-main list-row rasterization:

1. **Dark Mode and Dynamic Type freeze while idle (`RowRasterHost.swift:270-303`, `Applier.swift:378-415`):** `SessionView.traitCollectionDidChange` never notifies `RowRasterHost`, and `syncTraitEnvironment` only runs during `prepareApply` (while also omitting `legibilityWeight`, `accessibilityContrast`, `layoutDirection`, and `displayGamut`), leaving visible rasterized rows stuck in the old appearance when Dark Mode or accessibility traits change while idle.
2. **Stale bitmap swap and blank frames (`RowRasterHost.swift:1314-1417`):** In `.refusedPinnedBudget` and `fastOffscreen`, an older job's main-thread completion ignores `token.isCancelled`, `envEpoch`, and key mismatch, calling `pendingOffscreenRows.removeValue(forKey: rowId)` (deleting a newer replacement job's pending entry) and installing a stale bitmap or causing `materializeApproaching` to miss the replacement job and show a blank frame.
3. **Blurry 1x draft tiles permanently locked in (`RowRasterHost.swift:292-303, 473-483, 741-757, 1355`):** Draft 1x renders pin and store under the full-scale key; `upgradeDraftTilesIfNeeded` then hits `.hitCached` in `shelf.reserve`, which `enqueueRaster` discards (`return false`), leaving the blurry 1x tile on screen indefinitely.
4. **Deleted descendant painted on pending row (`RowRasterHost.swift:565-581`):** Unlike `activeTiles`, `pendingOffscreenRows` does not check `subtree` against `removedSet`, letting `materializeApproaching` present a bitmap containing a deleted child.
5. **Painter fidelity and overflow trap (`RowRasterHost.swift:876-877, 942`, `RowRasterPainter.swift:439`, `swift_hooks.rs:1095, 1103-1110`):** `clipRectBit` is admitted without painting any clip; `Int32(ceil(rowW * scale))` (`876`) traps on overflow; the `!typography` `rowRasterTextStyle` strips italic/clamp/ellipsis/family instead of disqualifying; and RTL explicit `text-align: left` (`row.alignment == 1`) collapses to `0` (`swift_hooks.rs:1095`) and renders right-aligned (`RowRasterPainter.swift:439`).

### Reachable trigger
1. Toggle Dark Mode while a rasterized list is idle; scroll fast to trigger draft 1x tiles or overlapping offscreen jobs; delete a descendant of an approaching row; or render a clipped or RTL `text-align: left` rasterized row.

### Actual vs. expected
- **Actual:** Idle rows stay stuck in the prior appearance, 1x drafts never upgrade to full scale, stale completions overwrite newer jobs or produce blank rows, deleted children paint on approaching rows, clips are unapplied, and RTL left-aligned text right-aligns.
- **Expected:** Notify `RowRasterHost` from `traitCollectionDidChange` (including all relevant traits), key draft vs full-scale entries separately, guard main-thread completion against cancellation/epoch/key mismatch, invalidate `pendingOffscreenRows` against `removedSet`, and fix clip painting, overflow guards, `!typography` disqualification, and explicit `left` alignment in RTL.
