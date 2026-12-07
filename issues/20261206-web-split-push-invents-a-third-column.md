# Pushing a sibling detail in a two-pane web route creates column 2

**Status:** Open  
**Systems:** Static web split navigation  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1212.000 D2  
**Reviewed revision:** `027b6d105` (general review)

Declare a `notes` split of width 260 with one `note /notes/:id` child and a 600 px breakpoint. On a 1,000 px viewport, open note 1 and push note 2 from its detail button. Chrome reported `data-route-col` values `[0, 1]` before the push and `[0, 1, 2]` afterwards. The two details belong in column 1. The difference also matters on a two-segment display, where `maxCol >= 2` marks the master pane to be hidden for a three-pane layout.

[`routeSplitDeclCommit`](../web/src/route-split.js) at lines 102–111 remembers the last split owner across both detail visits. Each child of that owner advances the column again. [The Rust projection](../route/src/project.rs) at lines 224–239 considers the immediately preceding base visit and advances only when that visit owns an open split.

Match the shared column rule in the emitter. In the emitted page, exercise sibling push and Back on a two-pane route, then open a genuinely nested split. Check the column numbers, which panes remain interactive, and whether the master remains visible on two segments.
