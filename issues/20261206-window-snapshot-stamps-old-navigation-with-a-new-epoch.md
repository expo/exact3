# A window restoration snapshot can stamp old navigation with a newer reset epoch

**Status:** Open  
**Systems:** Core multi-window navigation and Apple restoration  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1184  
**Lenses:** Two sources of truth · Out of order · Mutation after handoff  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Reproduced with Core's public export API and two ordinary routes from the existing multi-window fixture.

When one window commits a reset that fences its siblings, the shared app advances its epoch and wakes those windows. A sibling may receive a restoration request before its next synchronization. Its router still describes the previous navigation. The exporter serializes that router with the shared app's new epoch, allowing old, otherwise valid visits to pass the restoration epoch check.

Open the sibling at `/` and export its epoch-0 snapshot. Broadcast a reset to `/login` and export the sibling again before it handles the wake. The second snapshot contained the identical router and epoch 1. After `sync_auth_fence`, the sibling was at `/login`, with a different router and the same epoch 1. The existing multi-window test exports before the broadcast. [Multi-window test](../engine/core-engine/tests/multi_window_1212.rs)

`export_nav_snapshot` reads the local router at lines 473–475 and the shared app epoch at lines 476–483. Core exposes the exporter directly. The Apple restoration helper also calls it through the C bridge. [Core exporter](../engine/core-engine/src/app.rs) · [C export](../apple/src/window.rs) · [Apple restoration helper](../apple/swift/WindowHost.swift)

Stamp the snapshot with the epoch actually applied to its router, or synchronize and capture a consistent pair. Exercise a restoration callback between the broadcast and the sibling's next turn using ordinary unguarded visits in a plan that supports fencing.
