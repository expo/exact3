# The iOS split presenter discards each route's declared column width

**Status:** Open  
**Systems:** Apple split navigation and scene projection  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1212.000 D2  
**Reviewed revision:** `027b6d105` (general review)

A split declared with `width=260 minWidth=600` on a 1,000 pt surface should allocate 260 pt to the leading column. [`SplitHost.syncColumns`](../apple/swift/SplitHost.swift) at lines 30–36 computes `min(320, totalWidth / columnCount)` for every fixed column. For this case it assigns 320 pt. At 1,200 pt with two authored sidebar widths of 260 and 300 it assigns 320 pt to each.

Verified by tracing [the plan-to-route conversion](../engine/core-route/src/lib.rs) at line 147, [the scene entry](../scene/tables/scene.json) at line 1469, and the presenter. The plan preserves the declared widths. The entry supplies the column index, and the presenter never receives the width. The web emitter and a rendered two-pane web fixture both used the declared 260 px. The native geometry was verified in source.

Carry the resolved widths into the Apple presenter and test actual controller frames for two- and three-column layouts, including a resize that collapses the split.
